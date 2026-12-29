//! 源节点编辑在 I/O 池冻结文件，在计算池修改文档，返回前再核对两个文件的外链与原件。
use bevy::{prelude::{Transform, Vec3}, tasks::{AsyncComputeTaskPool, IoTaskPool, TaskPool}};
use feathrise_editor_animation_model::data::GlbStructure;
use feathrise_editor_scene_glb::{append_primitive, load_mesh_baseline, mesh_properties, publication, verify_whole_mesh_source};
use feathrise_editor_scene_files::{SourceCheck, freeze_source_with_original, verify_mesh_version};
use feathrise_editor_scene_model::source_glbs::*;
use std::{collections::BTreeMap, path::Path, sync::Arc};

pub(super) async fn edit_async(
    root: &Path,
    before: &SourceGlbEdits,
    source: SourceGlbTarget,
    operation: SourceGlbOperation,
) -> Result<Option<(SourceGlbEdits, usize)>, String> {
    if let SourceGlbOperation::PreparedMesh(prepared) = operation {
        before.verify_current(&prepared.before)?;
        if !source.same_confirmed_address(&prepared.source) { return Err("场景网格候选的来源节点已变化".into()); }
        verify_mesh_version(&prepared.after, root, &source.path).await?;
        return Ok(Some((prepared.after, prepared.bytes)));
    }
    let loaded = freeze_source_with_original(root, before, &source.path).await?;
    let destination = match &operation {
        SourceGlbOperation::Move(target) if target.path != source.path => Some(target.path.clone()),
        _ => None,
    };
    let needs_baseline = destination.is_some() || matches!(operation,
        SourceGlbOperation::AddPrimitive { .. } | SourceGlbOperation::ApplyTransform { .. });
    let baseline = if needs_baseline { load_mesh_baseline(root, &source.path, before).await? } else { None };
    let (target, target_baseline) = if let Some(path) = &destination {
        (Some(freeze_source_with_original(root, before, path).await?), load_mesh_baseline(root, path, before).await?)
    } else { (None, None) };
    let mut checks = vec![(source.path.clone(), SourceCheck::capture(&loaded))];
    if let (Some(path), Some(target)) = (destination, &target) {
        checks.push((path, SourceCheck::capture(target)));
    }
    let compute_root = root.to_owned();
    let compute_before = before.clone();
    // 已冻结全部来源后，文档编辑、候选核对和目录解析都只在计算池执行。
    let result = AsyncComputeTaskPool::get_or_init(TaskPool::new).spawn(async move {
        edit_frozen(&compute_root, &compute_before, source, operation, loaded, target, baseline, target_baseline)
    }).await?;
    if result.is_some() {
        let root = root.to_owned();
        let before = before.clone();
        // 计算期间磁盘可能换代；发布草稿前再次核对主文件和全部外链。
        IoTaskPool::get_or_init(TaskPool::new).spawn(async move {
            for (relative, proof) in checks {
                proof.verify(&root, &relative, &before)?;
            }
            Ok::<_, String>(())
        }).await?;
    }
    Ok(result)
}

fn edit_frozen(
    root: &Path, before: &SourceGlbEdits, source: SourceGlbTarget, operation: SourceGlbOperation,
    loaded: FrozenSource, target: Option<FrozenSource>,
    baseline: Option<Arc<GlbStructure>>, target_baseline: Option<Arc<GlbStructure>>,
) -> Result<Option<(SourceGlbEdits, usize)>, String> {
    let mut document = Arc::unwrap_or_clone(loaded.structure()?);
    let content_hash = loaded.hash();
    let original_target = source;
    let source = original_target.for_version(&document, before)?;
    let mut source_poses = before.original_poses(&source.path);
    let mut next = before.clone();
    let mut changed_bytes = 0usize;
    let materials = matches!(operation, SourceGlbOperation::CleanUnusedMaterials(_));
    let cleanup = if let SourceGlbOperation::CleanUnusedMaterials(main) = &operation {
        // 只整理已冻结的文件。压缩材质表不改变几何，保留当前网格预览和其他摆放的编辑。
        if source.node.is_some() || before.scene_content_hash(&source.path).is_some() != main.is_some()
            || main.as_ref().is_some_and(|file| file.path() != root.join(&source.path))
        {
            return Err("材质所属的 GLB 已变化".into());
        }
        let count = document.clean_unused_materials()?;
        if count == 0 { return Ok(None); }
        main.as_ref().map(|file| (file.clone(), count))
    } else if let SourceGlbOperation::CleanLoosePlacements(main) = &operation {
        if before.scene_content_hash(&source.path).is_none() || source.node.is_some() || main.path() != root.join(&source.path) {
            return Err("只能清理当前主场景的未挂接摆放".into());
        }
        let count = document.clean_loose_placements()?;
        if count == 0 {
            return Err("没有可清理的摆放节点。动画、骨架引用和其他作者数据均已保留".into());
        }
        Some((main.clone(), count))
    } else { None };
    let mut store = |path: String,
                     document: GlbStructure,
                     loaded: FrozenSource,
                     original_node_poses: Arc<BTreeMap<usize, Option<Transform>>>|
     -> Result<(), String> {
        changed_bytes = changed_bytes.saturating_add(publication::stage_file(&mut next, root, path, document, loaded,
            original_node_poses, &original_target, materials, &cleanup)?);
        Ok(())
    };
    match operation {
        SourceGlbOperation::CleanLoosePlacements(_) | SourceGlbOperation::CleanUnusedMaterials(_) => {} // 目录与几何投影在发布时一起采用。
        SourceGlbOperation::PreparedMesh(_) => return Err("场景网格候选必须异步复核后提交".into()),
        SourceGlbOperation::Rename { name, expected_hash } => {
            if expected_hash.is_some_and(|hash| hash != content_hash) {
                return Err("源 GLB 已改变，请使用更新后的属性修改名称".into());
            }
            let node = source.node(&document)?;
            if document.node(node)?.name == name {
                return Ok(None);
            }
            document.rename_node(node, &name)?;
        }
        SourceGlbOperation::Folder(name) => {
            document.create_folder(source.parent(&document)?, &name)?;
        }
        SourceGlbOperation::DeleteFolder => {
            document.remove_empty_folder(source.node(&document)?)?;
        }
        SourceGlbOperation::AddPrimitive { shape, world_center } => {
            verify_whole_mesh_source(&document, baseline.as_deref())?;
            // 有世界坐标的平面按本次引用换算，立方体直接以所有引用共享的本地原点创建。
            let local = world_center.map_or(Vec3::ZERO, |center| source.world.inverse().transform_point3(center));
            if !local.is_finite() || source.node.is_some() {
                return Err("请在有有效场景变换的完整 GLB 行新建网格".into());
            }
            let parent = source.parent(&document)?;
            append_primitive(&mut document, parent, shape, local)?;
        }
        SourceGlbOperation::ApplyTransform { expected_hash, remaining } => {
            if expected_hash != content_hash { return Err("源 GLB 已改变，请重新选择要应用的变换".into()); }
            verify_whole_mesh_source(&document, baseline.as_deref())?;
            let node = source.node(&document)?;
            if document.node_transform(node)?.translation != remaining.translation
                && matches!(mesh_properties::read(&document, node)?.height,
                    Some(SourceMeshHeight::FollowTerrain { .. } | SourceMeshHeight::SnapToGround))
            {
                return Err("请先将此网格设为固定高度，再应用位置".into());
            }
            let children = document.node(node)?.children;
            if !document.bake_mesh_transform(node, remaining)? { return Ok(None); }
            // 变换归零后的数据必须与新几何一并采用，不能用旧顶点预览归零后的姿态。
            let poses = Arc::make_mut(&mut source_poses);
            for index in std::iter::once(node).chain(children) { poses.insert(index, None); }
        }
        SourceGlbOperation::NodeEdit { expected_hash, pose, properties } => {
            // 数值与模式来自完整节点快照。版本冲突时保留外部或较新的草稿，等面板重读后重试。
            if expected_hash != content_hash {
                return Err("源 GLB 在读取属性后已变化，请使用更新后的属性重新编辑".into());
            }
            let node = source.node(&document)?;
            let mut changed = false;
            if let Some(pose) = pose && let previous = document.node_transform(node)? && previous != pose {
                document.set_node_transform(node, pose)?;
                // 只为真正写过 TRS 的节点保留源姿势，视口用这个差量叠加已经算出的贴地姿态。
                let poses = Arc::make_mut(&mut source_poses);
                if *poses.entry(node).or_insert(Some(previous)) == Some(pose) {
                    poses.remove(&node);
                }
                changed = true;
            }
            if let Some(properties) = properties {
                if document.node(node)?.mesh.is_none() {
                    return Err("请选择源 GLB 内的网格".into());
                }
                if mesh_properties::read(&document, node)? != properties {
                    mesh_properties::write(properties, &mut document, node)?;
                    changed = true;
                }
            }
            if !changed {
                return Ok(None);
            }
        }
        SourceGlbOperation::Move(destination) => {
            let node = source.node(&document)?;
            if source.path == destination.path {
                let parent = destination.for_version(&document, before)?.parent(&document)?;
                if document
                    .children(parent)?
                    .iter()
                    .any(|child| child.index == node)
                {
                    return Ok(None);
                }
                document.move_node(node, parent)?;
            } else {
                let target_source = target.ok_or("目标 GLB 的冻结快照缺失")?;
                let mut target = Arc::unwrap_or_clone(target_source.structure()?);
                // 跨文件迁移会重建两边的网格和二进制，须同时保护两份场景作者配方。
                verify_whole_mesh_source(&document, baseline.as_deref())?;
                verify_whole_mesh_source(&target, target_baseline.as_deref())?;
                let parent = destination.for_version(&target, before)?.parent(&target)?;
                let basis = destination.world.inverse() * source.world;
                if !basis.is_finite() {
                    return Err("目标 GLB 的场景变换不可逆".into());
                }
                document.transfer_node_in_project(node, &mut target, parent, basis, Some(root))?;
                let target_poses = before.original_poses(&destination.path);
                store(destination.path, target, target_source, target_poses)?;
            }
        }
    }
    store(source.path, document, loaded, source_poses)?;
    Ok((changed_bytes > 0).then(|| (next, changed_bytes)))
}
