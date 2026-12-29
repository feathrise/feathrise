//! 场景表面与对象操作。物化、核验及跨文件确认共用冻结原件，失败不返回可发布的历史。
use super::*;
use crate::motion::SceneMotionGlb;
use feathrise_editor_animation_model::data::AnimationDocument;
use feathrise_editor_scene_model::{source_glbs::surface::*, tree::mounted::MountedFile};
use feathrise_scene_content::{ScenePlacementAssetTarget, ScenePlacementRecord, ScenePlacementsAsset, authoring_io::bytes_hash};
use feathrise_scene_glb::{read_scene_placements, replace_scene_author_placements};
use feathrise_editor_scene_files::verify_mesh_version;
#[cfg(any(test, feature = "test-support"))]
use feathrise_editor_scene_model::tree::SceneObjectTarget;

/// 仅物化目标的未保存几何，保留其他摆放的原始节点图及历史编辑。
pub async fn open(input: SurfaceInput, root: &Path, world: Mat4, cancel: &AtomicBool) -> Result<SurfaceDraft, String> {
    if let Some(source) = input.target.clone() {
        let (frozen, document, node) = open_mesh_document(root, &source, &input.before, cancel).await?;
        return Ok(SurfaceDraft { input, source, node, document, hash: frozen.hash().to_owned(), frozen });
    }
    let frozen = freeze_source_with_original(root, &input.before, &input.path).await?;
    // 原生节点只需核对既有场景身份。内置配方转换才需要把最新几何交给 SDK 合并。
    let builtin = input.record.asset_target.is_builtin_mesh();
    input.before.scene_baseline(&input.path).ok_or("主场景尚未完成来源核验")?;
    let base = if builtin { frozen.encoded_bytes().await? } else { frozen.original().bytes.clone() };
    check_edit_cancel(cancel)?;
    let mut staged = read_scene_placements(&base, &input.path)?;
    if staged.scene_id != input.object.scene_id { return Err("主场景已变化".into()); }
    let mut bytes = None;
    if builtin {
        bytes = materialize_builtin(&base, &input.path, &mut staged, &input.record)?;
    }
    // 已加载的场景目录和摘要绑定同一份来源。仅物化了未保存对象时才重建。
    let (document, directory, hash) = if let Some(bytes) = bytes {
        let directory = input.motion.refresh_file(&root.join(&input.path), &bytes, &staged)?;
        let hash = source_content_hash(&bytes_hash(&bytes), frozen.external());
        (Arc::new(frozen.external().open_document(bytes)?), directory, hash)
    } else {
        (frozen.document()?, input.motion.clone(), frozen.hash().to_owned())
    };
    let address = directory.main_file().and_then(|file| file.scene_node(&input.record.id)).ok_or("找不到网格所属场景节点")?;
    let node = address.index;
    let source = SourceGlbTarget { path: input.path.clone(), world, node: Some(SourceNodeAddress {
        scene: address.scene, index: node, path: address.path.clone(), mesh: address.mesh,
    }) };
    check_edit_cancel(cancel)?;
    Ok(SurfaceDraft { input, source, node, document, hash, frozen })
}

/// 主场景表面修改需要同步摆放与目录，普通引用的文档不需要此文件边界。
fn scene_surface(input: &SurfaceInput, root: &Path, node: usize, displayed: MountedSurface, bytes: &[u8],
    structure: &GlbStructure, change: Option<MainMeshChange>) -> Result<SurfaceState, String> {
    let path = &input.path;
    let staged = read_scene_placements(bytes, path)?;
    let changed = staged.placements.iter().find(|r| r.id == input.record.id).ok_or("修改后场景对象丢失")?;
    if changed.asset_path != *path || !matches!(changed.asset_target,
        ScenePlacementAssetTarget::Primitive { .. } | ScenePlacementAssetTarget::Mesh { .. }) {
        return Err("修改后未能取得内嵌网格".into());
    }
    let mut after = with_native_mesh(&input.record, changed);
    let directory = input.motion.refresh_file(&root.join(path), bytes, &staged)?;
    let after_file = directory.main_file().cloned().ok_or("修改后场景文件无效")?;
    if after_file.scene_node(&after.id).is_none_or(|n| n.index != node) {
        return Err("场景节点身份已变化".into());
    }
    let previous = input.before.version(path);
    let mut nodes = previous.and_then(|v| v.surface.as_ref()).map(|s| s.nodes.clone()).unwrap_or_default();
    nodes.insert(after.id.clone(), node);
    let companion = if let Some(change) = change {
        if matches!(change, MainMeshChange::Origin(_)) && input.motion.has_placement_track(&after.id) {
            return Err("摆放带有场景动画，修改原点会改变动作".into());
        }
        change.resolve(structure, &staged, &mut after, input.index, node)?
    } else { None };
    if let Some(other) = &companion {
        let address = after_file.scene_node(&other.record.id).ok_or("建模对象缺少主场景节点")?;
        nodes.insert(other.record.id.clone(), address.index);
    }
    Ok(SurfaceState { companion, displayed, before: input.record.clone(), after, index: input.index, nodes,
        before_file: input.motion.main_file().cloned(), after_file })
}

/// 【功能设计】手势和表面共用唯一的文档发布事务。只接收冻结会话生成的候选，
/// 确认前复核原文件和外链，不重复计算手势。首次转换还须同步主场景的摆放与目录。
#[cfg(any(test, feature = "test-support"))]
pub async fn commit_document(scene: &SurfaceDraft, root: &Path, cancel: &AtomicBool,
    document: Arc<AnimationDocument>, kind: MeshCommitKind) -> Result<PreparedSceneMeshEdit, String> {
    commit_mesh_edit(scene, root, cancel, document, kind, None).await
}

pub async fn commit_mesh_edit(scene: &SurfaceDraft, root: &Path, cancel: &AtomicBool, document: Arc<AnimationDocument>,
    kind: MeshCommitKind, change: Option<MainMeshChange>) -> Result<PreparedSceneMeshEdit, String> {
    check_edit_cancel(cancel)?;
    if !Arc::ptr_eq(document.disk_bytes(), scene.document.disk_bytes()) {
        return Err("网格候选来自其他文档，请重新操作".into());
    }
    let input = &scene.input;
    let before = &input.before;
    let frozen = &scene.frozen;
    let source = &scene.source;
    let path = &source.path;
    let node = scene.node;
    let previous = before.version(path);
    let structure = document.structure_snapshot()?;
    let baseline = if document.has_deferred_geometry() {
        match previous.and_then(SourceGlbVersion::baseline) {
            Some(baseline) => baseline,
            None => scene.document.structure_snapshot()?,
        }
    } else {
        // 参数转换已核验目标节点和其他配方。此前若有尚未交接的几何，先独立复核它，
        // 再以转换后的可信结构作为后续手势基线，不能让原有配方覆盖已确认的修改。
        if frozen.has_deferred_geometry() { frozen.file_bytes()?; }
        structure.clone()
    };
    let displayed = MountedSurface::new(document, baseline);
    let replace_surface = kind == MeshCommitKind::Surface || input.record.asset_target.is_builtin_mesh();
    let mut bytes = structure.draft_heap_bytes();
    let (file, state) = if replace_surface && before.scene_baseline(path).is_some() {
        let encoded = displayed.encoded_bytes(frozen)?;
        bytes = bytes.saturating_add(encoded.capacity());
        let state = scene_surface(input, root, node, displayed.clone(), &encoded, &structure, change)?;
        (state.after_file.file.clone(), Some(state))
    } else {
        (MountedFile::from_structure(&root.join(path), &structure, cancel)?, None)
    };
    if file.source_node_mesh(node).is_none() { return Err("修改后源网格节点丢失".into()); }
    check_edit_cancel(cancel)?;
    let prepared = scene.record_mesh(displayed, file, state, replace_surface,
        structure.requires_self_contained_preview(), bytes);
    verify_mesh_version(&prepared.after, root, path).await?;
    check_edit_cancel(cancel)?;
    Ok(prepared)
}

/// 打开 A 和补入 B 走相同的 SDK 物化逻辑，不假定两个未保存对象各自打开时的节点号不同。
fn materialize_builtin(base: &[u8], path: &str, staged: &mut ScenePlacementsAsset,
    record: &ScenePlacementRecord) -> Result<Option<Vec<u8>>, String> {
    if let Some(target) = staged.placements.iter_mut().find(|r| r.id == record.id) {
        if !target.asset_target.is_builtin_mesh() { return Err("内置网格配方已变化".into()); }
        target.asset_target = record.asset_target.clone();
    } else {
        staged.placements.push(record.clone());
    }
    replace_scene_author_placements(base, path, staged)
}

pub fn with_operand(scene: &SurfaceDraft, record: &ScenePlacementRecord, cancel: &AtomicBool)
    -> Result<(Arc<AnimationDocument>, usize), String> {
    check_edit_cancel(cancel)?;
    let input = &scene.input;
    if record.id == input.record.id || !record.editor.selectable() { return Err("请选择另一可编辑的网格作为 B".into()); }
    if !record.editor.components.is_empty() || record.courtyard.is_some() || record.building_preset_id.is_some()
        || record.terrain_patch.is_some() || input.motion.has_placement_track(&record.id) {
        return Err("B 含组件、场景动画或专用对象绑定，不能随合并删除".into());
    }
    let base = scene.document.encode()?;
    let mut staged = read_scene_placements(&base, &input.path)?;
    if staged.scene_id != input.object.scene_id { return Err("网格来源场景已变化".into()); }
    let bytes = if record.asset_target.is_builtin_mesh() {
        materialize_builtin(&base, &input.path, &mut staged, record)?
    } else { None };
    check_edit_cancel(cancel)?;
    let directory = input.motion.refresh_file(scene.document.source_path(), bytes.as_deref().unwrap_or(&base), &staged)?;
    let file = directory.main_file().ok_or("主场景目录不可用")?;
    if file.scene_node(&input.record.id).is_none_or(|n| n.index != scene.node) { return Err("活动网格身份已变化".into()); }
    let node = file.scene_node(&record.id).ok_or("主场景找不到 B")?.index;
    let document = if let Some(bytes) = bytes {
        let mut document = scene.frozen.external().open_document(bytes)?;
        document.follow_structure_disk(&scene.document);
        Arc::new(document)
    } else { scene.document.clone() };
    Ok((document, node))
}

/// 仅构造没有 UI 会话的节点夹具。读取、生成候选和确认均走实际编辑路径。
#[cfg(any(test, feature = "test-support"))]
pub fn open_node_fixture(root: &Path, before: &SourceGlbEdits, source: &SourceGlbTarget)
    -> Result<SurfaceDraft, String> {
    let object = SceneObjectTarget {
        scene_id: feathrise_scene_content::SceneId::parse("MAP-gesture").unwrap(), revision: 1,
        key: feathrise_editor_scene_model::tree::SceneObjectKey::Placement { index: 0, id: "mesh".into(), mesh: None },
        name: "网格".into(), hidden: false, locked: false, copyable: true,
    };
    let record = serde_json::from_value(serde_json::json!({
        "id": "mesh", "asset_path": source.path, "translation": [0., 0., 0.],
        "yaw_degrees": 0., "scale": [1., 1., 1.]
    })).unwrap();
    let input = SurfaceInput { before: before.clone(), target: Some(source.clone()), path: source.path.clone(),
        motion: Default::default(), record, object, index: 0 };
    bevy::tasks::block_on(open(input, root, source.world, &AtomicBool::new(false)))
}
