//! 场景网格文档。内置参数只在首次有效写入时移除，外链沿用场景联合保存。
//! 与几何操作共用冻结来源、历史、显示版本及联合保存，不创建独立文件。

use super::*;
use crate::{
    authoring::{EditorAuthoringSession, scene_motion::SceneMotionDocument},
    ui::{gltf_browser::main_file::MainFile, scene_context_menu::{SceneObjectKey, SceneObjectTarget}},
};
use feathrise_scene_content::{ScenePlacementRecord, read_scene_placements, replace_scene_author_placements};

pub(crate) struct MountedSurface {
    pub(super) data: Arc<SourceData>,
    pub(super) hash: String,
}

pub(crate) struct SurfaceState {
    pub index: usize,
    pub before: ScenePlacementRecord,
    pub after: ScenePlacementRecord,
    pub before_file: Option<Arc<MainFile>>,
    pub after_file: Arc<MainFile>,
    pub nodes: BTreeMap<String, usize>,
    pub(super) displayed: MountedSurface,
}

impl SourceGlbEdits {
    /// 几何手势会沿用上个表面快照，撤销该手势时不回退材质或对象类型。
    pub(crate) fn surface_change_since(&self, previous: &Self) -> Option<&SurfaceState> {
        let path = &self.1.as_ref()?.path;
        let surface = self.version(path)?.surface.as_ref()?;
        if previous.version(path).and_then(|v| v.surface.as_ref()).is_some_and(|old| Arc::ptr_eq(old, surface)) {
            return None;
        }
        Some(surface)
    }
}

pub(crate) struct SurfaceInput {
    before: SourceGlbEdits,
    target: Option<SourceGlbTarget>,
    path: String,
    motion: SceneMotionDocument,
    record: ScenePlacementRecord,
    pub object: SceneObjectTarget,
    index: usize,
}

pub(crate) struct SurfaceDraft {
    pub input: SurfaceInput,
    pub document: Arc<AnimationDocument>,
    pub source: SourceGlbTarget,
    pub hash: String,
    pub node: usize,
    frozen: FrozenSource,
}

pub(crate) struct SurfaceCommit {
    pub before: SourceGlbEdits,
    pub after: SourceGlbEdits,
    pub revision: u64,
    pub bytes: usize,
}

impl SurfaceInput {
    pub fn new(session: &EditorAuthoringSession, index: usize) -> Result<Self, String> {
        let draft = session.draft.as_ref().ok_or("场景已关闭")?;
        let record = draft.placements.placements.get(index).ok_or("场景对象已变化")?.clone();
        if draft.placement_glb_hash.is_none() {
            return Err("当前场景没有 scene.glb，无法保存内嵌网格的 UV 和材质".into());
        }
        let path = draft.placements_path();
        if !record.asset_target.is_builtin_mesh() && record.asset_path != path {
            return Err("该网格不是场景内嵌对象".into());
        }
        let object = SceneObjectTarget {
            scene_id: draft.scene_id.clone(), revision: session.revision,
            key: SceneObjectKey::Placement { index, id: record.id.clone(), mesh: None },
            name: record.editor.name.clone(), hidden: record.editor.hidden, locked: record.editor.locked, copyable: false,
        };
        Ok(Self { before: draft.source_glb_edits.clone(), target: None, path, motion: draft.motion.clone(), record, object, index })
    }

    pub fn for_node(session: &EditorAuthoringSession, object: &SceneObjectTarget, source: &SourceGlbTarget)
        -> Result<Self, String> {
        let draft = session.draft.as_ref().ok_or("场景已关闭")?;
        let SceneObjectKey::Placement { index, id, .. } = &object.key else { return Err("未选择场景网格".into()); };
        let record = draft.placements.placements.get(*index).filter(|record| &record.id == id && record.asset_path == source.path)
            .ok_or("场景节点所属对象已变化")?;
        Ok(Self { before: draft.source_glb_edits.clone(), target: Some(source.clone()), path: source.path.clone(),
            motion: draft.motion.clone(), record: record.clone(), object: object.clone(), index: *index })
    }

    pub fn current(&self, session: &EditorAuthoringSession) -> bool {
        !session.saving && session.revision == self.object.revision
            && session.draft.as_ref().is_some_and(|draft| draft.scene_id == self.object.scene_id
                && self.before.same_working_copy(&draft.source_glb_edits)
                && draft.placements.placements.get(self.index) == Some(&self.record))
    }

    pub fn edits(&self) -> &SourceGlbEdits { &self.before }

    /// 仅物化目标的未保存几何，保留其他摆放的原始节点图及历史编辑。
    pub async fn open(self, root: &Path, world: Mat4, cancel: &AtomicBool) -> Result<SurfaceDraft, String> {
        if let Some(source) = self.target.clone() {
            let (frozen, document, node) = open_mesh_document(root, &source, &self.before, cancel).await?;
            return Ok(SurfaceDraft { input: self, source, node, document, hash: frozen.content_hash.clone(), frozen });
        }
        let frozen = freeze_source_with_original(root, &self.before, &self.path).await?;
        // 原生节点只需核对既有场景身份。内置配方转换才需要把最新几何交给 SDK 合并。
        let builtin = self.record.asset_target.is_builtin_mesh();
        self.before.scene(&self.path).ok_or("主场景尚未完成来源核验")?;
        let base = if builtin { frozen.encoded_bytes().await? } else { frozen.original.bytes.clone() };
        check_edit_cancel(Some(cancel))?;
        let mut staged = read_scene_placements(&base, &self.path)?;
        if staged.scene_id != self.object.scene_id { return Err("主场景已变化".into()); }
        let mut bytes = None;
        if builtin {
            if let Some(target) = staged.placements.iter_mut().find(|r| r.id == self.record.id) {
                if !target.asset_target.is_builtin_mesh() { return Err("内置网格配方已变化".into()); }
                target.asset_target = self.record.asset_target.clone();
            } else {
                staged.placements.push(self.record.clone());
            }
            bytes = replace_scene_author_placements(&base, &self.path, &staged)?;
        }
        // 已加载的场景目录和摘要绑定同一份来源。仅物化了未保存对象时才重建。
        let (document, directory, hash) = if let Some(bytes) = bytes {
            let directory = self.motion.refresh_file(&root.join(&self.path), &bytes, &staged)?;
            let hash = source_content_hash(&bytes_hash(&bytes), &frozen.external);
            (Arc::new(frozen.external.open_document(bytes)?), directory, hash)
        } else {
            (frozen.document()?, self.motion.clone(), frozen.content_hash.clone())
        };
        let address = directory.main_file().and_then(|file| file.scene_node(&self.record.id)).ok_or("找不到网格所属场景节点")?;
        let node = address.index;
        let source = SourceGlbTarget { path: self.path.clone(), world, node: Some(SourceNodeAddress {
            scene: address.scene, index: node, path: address.path.clone(), mesh: address.mesh,
        }) };
        check_edit_cancel(Some(cancel))?;
        Ok(SurfaceDraft { input: self, source, node, document, hash, frozen })
    }

    /// 主场景表面修改需要同步摆放与目录，普通引用的文档不需要此文件边界。
    fn scene_surface(&self, root: &Path, node: usize, displayed: MountedSurface, bytes: &[u8]) -> Result<SurfaceState, String> {
        let path = &self.path;
        let staged = read_scene_placements(bytes, path)?;
        let changed = staged.placements.iter().find(|r| r.id == self.record.id).ok_or("修改后场景对象丢失")?;
        if changed.asset_path != *path || !matches!(changed.asset_target,
            ScenePlacementAssetTarget::Primitive { .. } | ScenePlacementAssetTarget::Mesh { .. }) {
            return Err("修改后未能取得内嵌网格".into());
        }
        let mut after = self.record.clone();
        after.asset_path = changed.asset_path.clone();
        after.asset_target = changed.asset_target.clone();
        // 主场景中的碰撞开关可能仍是未保存的摆放属性，表面事务只替换网格与材质绑定。
        if let (ScenePlacementAssetTarget::Primitive { collision: previous, .. } | ScenePlacementAssetTarget::Mesh { collision: previous, .. },
                ScenePlacementAssetTarget::Primitive { collision, .. } | ScenePlacementAssetTarget::Mesh { collision, .. })
            = (&self.record.asset_target, &mut after.asset_target) {
            *collision = *previous;
        }
        let directory = self.motion.refresh_file(&root.join(path), bytes, &staged)?;
        let after_file = directory.main_file().cloned().ok_or("修改后场景文件无效")?;
        if after_file.scene_node(&after.id).is_none_or(|n| n.index != node) {
            return Err("场景节点身份已变化".into());
        }
        let previous = self.before.version(path);
        let mut nodes = previous.and_then(|v| v.surface.as_ref()).map(|s| s.nodes.clone()).unwrap_or_default();
        nodes.insert(after.id.clone(), node);
        Ok(SurfaceState { displayed, before: self.record.clone(), after, index: self.index, nodes,
            before_file: self.motion.main_file().cloned(), after_file })
    }
}

impl SurfaceDraft {
    #[cfg(test)]
    pub async fn edit(&self, root: &Path, cancel: &AtomicBool,
        edit: impl FnOnce(&mut GlbStructure) -> Result<bool, String>) -> Result<Option<SurfaceCommit>, String> {
        check_edit_cancel(Some(cancel))?;
        let Some(next) = self.document.edit_surface_if_changed(self.node, edit)?
            else { return Ok(None); };
        self.commit_document(root, cancel, Arc::new(next)).await.map(Some)
    }

    /// 直接采用已通过可见性校验的候选。确认不会再执行一次拓扑操作或重新读取文件。
    pub(crate) async fn commit_document(&self, root: &Path, cancel: &AtomicBool, next: Arc<AnimationDocument>)
        -> Result<SurfaceCommit, String> {
        let input = &self.input;
        let before = &input.before;
        let baseline = match self.frozen.data.as_ref().and_then(|v| v.baseline.clone()) {
            Some(baseline) => baseline,
            None => self.document.structure_snapshot()?,
        };
        let (after, bytes) = self.frozen.with_mesh_document(root, before, &self.source, self.node,
            next, baseline, Some(input), cancel)?;
        after.verify_mesh_version(root, &input.path).await?;
        check_edit_cancel(Some(cancel))?;
        Ok(SurfaceCommit { before: before.clone(), after, revision: input.object.revision, bytes })
    }
}

impl FrozenSource {
    /// 【功能设计】所有场景网格操作都直接采用已确认的文档和同一版本票据。
    /// 只有表面操作需要重新装载完整图元，后续几何从这次装载的版本继续增量显示。
    pub(super) fn with_mesh_document(&self, root: &Path, before: &SourceGlbEdits, source: &SourceGlbTarget,
        node: usize, document: Arc<AnimationDocument>, baseline: Arc<GlbStructure>,
        surface_edit: Option<&SurfaceInput>, cancel: &AtomicBool) -> Result<(SourceGlbEdits, usize), String> {
        check_edit_cancel(Some(cancel))?;
        let path = &source.path;
        let previous = before.version(path);
        let structure = document.structure_snapshot()?;
        let baseline = if document.has_deferred_geometry() { baseline } else {
            // 参数转换已核验目标节点和其他配方。此前若有尚未交接的几何，先独立复核它，
            // 再以转换后的可信结构作为后续手势基线，不能让原有配方覆盖已确认的修改。
            if self.data.as_ref().is_some_and(|v| v.document.has_deferred_geometry()) { self.file_bytes()?; }
            structure.clone()
        };
        let data = Arc::new(SourceData { document, baseline: Some(baseline), encoded: OnceLock::new() });
        static NEXT_VERSION: AtomicU64 = AtomicU64::new(1);
        let content_hash = format!("mesh:{}", NEXT_VERSION.fetch_add(1, Ordering::Relaxed));
        let mut material_changes = previous.map(|v| v.material_changes.clone()).unwrap_or_default();
        let mut surface = previous.and_then(|v| v.surface.clone());
        let mut mounted_surface = previous.and_then(|v| v.mounted_surface.clone());
        let mut geometry_projection = previous.map(|v| v.geometry_projection.clone()).unwrap_or_default().after_edit(Some(node));
        let mut bytes = structure.draft_heap_bytes();
        let mut file = None;
        if let Some(input) = surface_edit {
            let displayed = MountedSurface { data: data.clone(), hash: content_hash.clone() };
            if before.scene(path).is_some() {
                let encoded = data.encoded_bytes(&self.external)?;
                bytes = bytes.saturating_add(encoded.capacity());
                let state = input.scene_surface(root, node, displayed, &encoded)?;
                file = Some(state.after_file.file.clone());
                surface = Some(Arc::new(state));
                // 该对象已采用当前材质号，保存时不再重放此前的清理映射。
                if material_changes.contains_key(&input.record.id) {
                    Arc::make_mut(&mut material_changes).remove(&input.record.id);
                }
            } else {
                mounted_surface = Some(Arc::new(displayed));
                geometry_projection = Default::default();
            }
        }
        let file = match file {
            Some(file) => file,
            None => MountedFile::from_structure(&root.join(path), &structure, cancel)?,
        };
        if file.source_node_mesh(node).is_none() { return Err("修改后源网格节点丢失".into()); }
        check_edit_cancel(Some(cancel))?;
        let version = SourceGlbVersion {
            cleanup: None, material_changes, surface, mounted_surface, geometry_projection,
            original_hash: self.original_hash.clone(), original: self.original.clone(), external: self.external.clone(),
            original_scene_meshes: SourceGlbVersion::original_meshes_after(previous, source.node.as_ref(), &file),
            original_node_poses: previous.map(|v| v.original_node_poses.clone()).unwrap_or_default(),
            content_hash, data, file, preview_requires_rewrite: structure.requires_self_contained_preview(),
        };
        let mut after = before.clone();
        Arc::make_mut(&mut after.0).insert(path.clone(), version);
        Ok((after, bytes))
    }
}
