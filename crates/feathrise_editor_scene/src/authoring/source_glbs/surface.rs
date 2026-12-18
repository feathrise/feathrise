//! 场景网格文档。内置参数只在首次有效写入时移除，外链沿用场景联合保存。
//! 与几何操作共用冻结来源、历史、显示版本及联合保存，不创建独立文件。

use super::*;
use crate::{
    authoring::{EditorAuthoringSession, scene_motion::SceneMotionDocument},
    ui::{gltf_browser::main_file::MainFile, scene_context_menu::{SceneObjectKey, SceneObjectTarget}},
};
use feathrise_scene_content::{ScenePlacementRecord, read_scene_placements, replace_scene_author_placements};

pub(crate) struct MountedSurface {
    pub bytes: Arc<Vec<u8>>,
    pub hash: String,
}

pub(crate) struct SurfaceState {
    pub index: usize,
    pub before: ScenePlacementRecord,
    pub after: ScenePlacementRecord,
    pub before_file: Option<Arc<MainFile>>,
    pub after_file: Arc<MainFile>,
    pub nodes: BTreeMap<String, usize>,
    pub(super) bytes: Arc<Vec<u8>>,
    pub(super) content_hash: String,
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
    original_hash: String,
    external: GlbExternalSnapshot,
    original: OriginalGlb,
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
            return Ok(SurfaceDraft { input: self, source, node, document, hash: frozen.content_hash,
                original_hash: frozen.original_hash, external: frozen.external, original: frozen.original });
        }
        let frozen = freeze_source_with_original(root, &self.before, &self.path).await?;
        // 原生节点只需核对既有场景身份。内置配方转换才需要把最新几何交给 SDK 合并。
        let builtin = self.record.asset_target.is_builtin_mesh();
        let base = if builtin { frozen.encoded_bytes().await? } else { frozen.data.base_bytes().clone() };
        let FrozenSource { data, content_hash: current_hash, external, original, .. } = frozen;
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
            let hash = source_content_hash(&bytes_hash(&bytes), &external);
            (external.open_document(bytes)?, directory, hash)
        } else {
            let document = match data.as_ref() {
                SourceData::Geometry { document, .. } if !builtin => document.as_ref().clone(),
                _ => external.open_document(Arc::unwrap_or_clone(base))?,
            };
            (document, self.motion.clone(), current_hash)
        };
        let address = directory.main_file().and_then(|file| file.scene_node(&self.record.id)).ok_or("找不到网格所属场景节点")?;
        let node = address.index;
        let source = SourceGlbTarget { path: self.path.clone(), world, node: Some(SourceNodeAddress {
            scene: address.scene, index: node, path: address.path.clone(), mesh: address.mesh,
        }) };
        let original_hash = self.before.scene(&self.path).ok_or("主场景尚未完成来源核验")?.hash.clone();
        check_edit_cancel(Some(cancel))?;
        Ok(SurfaceDraft { input: self, source, node, document: Arc::new(document), hash, original_hash, external, original })
    }
}

impl SurfaceDraft {
    #[cfg(test)]
    pub async fn edit(&self, root: &Path, cancel: &AtomicBool,
        edit: impl FnOnce(&mut GlbStructure) -> Result<bool, String>) -> Result<Option<SurfaceCommit>, String> {
        check_edit_cancel(Some(cancel))?;
        let Some(next) = self.document.edit_surface_if_changed(self.node, edit)?
            else { return Ok(None); };
        self.commit_document(root, cancel, &next).await.map(Some)
    }

    /// 直接采用已通过可见性校验的候选。确认不会再执行一次拓扑操作或重新读取文件。
    pub(crate) async fn commit_document(&self, root: &Path, cancel: &AtomicBool, next: &AnimationDocument)
        -> Result<SurfaceCommit, String> {
        check_edit_cancel(Some(cancel))?;
        let input = &self.input;
        let path = &input.path;
        let structure = next.structure_snapshot()?;
        let preview_requires_rewrite = structure.requires_self_contained_preview();
        let bytes = Arc::new(structure.encode()?);
        check_edit_cancel(Some(cancel))?;
        if input.before.scene(path).is_none() {
            let previous = input.before.version(path);
            let hash = source_content_hash(&bytes_hash(&bytes), &self.external);
            let mounted_surface = MountedSurface { bytes: bytes.clone(), hash: hash.clone() };
            let file = MountedFile::from_structure(&root.join(path), &structure, cancel)?;
            if file.source_node_mesh(self.node).is_none() { return Err("表面修改后源节点丢失".into()); }
            let original_scene_meshes = SourceGlbVersion::original_meshes_after(previous, self.source.node.as_ref(), &file);
            let mut result = input.before.clone();
            let version = SourceGlbVersion {
                cleanup: None, material_changes: Default::default(), surface: None, mounted_surface: Some(Arc::new(mounted_surface)),
                original_hash: self.original_hash.clone(), original: self.original.clone(), external: self.external.clone(),
                content_hash: hash, data: SourceData::file(bytes.clone()), file, preview_requires_rewrite,
                original_node_poses: previous.map(|v| v.original_node_poses.clone()).unwrap_or_default(),
                original_scene_meshes, geometry_projection: Default::default(),
            };
            Arc::make_mut(&mut result.0).insert(path.clone(), version);
            check_edit_cancel(Some(cancel))?;
            freeze_source_async(root, &result, path).await?;
            return Ok(SurfaceCommit { before: input.before.clone(), after: result, revision: input.object.revision, bytes: bytes.capacity() });
        }
        if self.document.has_deferred_geometry() {
            // 确认表面事务也是一次文件交接。前序几何未单独编码时，仍须核对上一版完整配方。
            feathrise_scene_content::verify_scene_author_geometry_preserved(self.document.disk_bytes(), &bytes)?;
        }
        let staged = read_scene_placements(&bytes, path)?;
        let changed = staged.placements.iter().find(|r| r.id == input.record.id).ok_or("修改后场景对象丢失")?;
        if changed.asset_path != *path || !matches!(changed.asset_target,
            ScenePlacementAssetTarget::Primitive { .. } | ScenePlacementAssetTarget::Mesh { .. }) {
            return Err("修改后未能取得内嵌网格".into());
        }
        let mut after = input.record.clone();
        after.asset_path = changed.asset_path.clone();
        after.asset_target = changed.asset_target.clone();
        // 主场景中的碰撞开关可能仍是未保存的摆放属性，表面事务只替换网格与材质绑定。
        if let (ScenePlacementAssetTarget::Primitive { collision: previous, .. } | ScenePlacementAssetTarget::Mesh { collision: previous, .. },
                ScenePlacementAssetTarget::Primitive { collision, .. } | ScenePlacementAssetTarget::Mesh { collision, .. })
            = (&input.record.asset_target, &mut after.asset_target) {
            *collision = *previous;
        }
        let directory = input.motion.refresh_file(&root.join(path), &bytes, &staged)?;
        let after_file = directory.main_file().cloned().ok_or("修改后场景文件无效")?;
        if after_file.scene_node(&after.id).is_none_or(|n| n.index != self.node) {
            return Err("场景节点身份已变化".into());
        }
        let previous = input.before.version(path);
        let mut nodes = previous.and_then(|v| v.surface.as_ref()).map(|s| s.nodes.clone()).unwrap_or_default();
        nodes.insert(after.id.clone(), self.node);
        let content_hash = source_content_hash(&bytes_hash(&bytes), &self.external);
        let surface = SurfaceState { content_hash: content_hash.clone(), before: input.record.clone(), after, index: input.index, nodes,
            before_file: input.motion.main_file().cloned(), after_file, bytes: bytes.clone() };
        check_edit_cancel(Some(cancel))?;
        let file = surface.after_file.file.clone();
        // 新图片都内嵌在 BIN，冻结的外链集合不变。
        let mut result = input.before.clone();
        // 该对象的表面修改已采用当前材质号，保存时不再重放之前的清理映射。
        let mut material_changes = previous.map(|v| v.material_changes.clone()).unwrap_or_default();
        if material_changes.contains_key(&input.record.id) {
            Arc::make_mut(&mut material_changes).remove(&input.record.id);
        }
        let version = SourceGlbVersion {
            cleanup: None, material_changes, mounted_surface: None,
            original_hash: self.original_hash.clone(), original: self.original.clone(), external: self.external.clone(),
            original_scene_meshes: SourceGlbVersion::original_meshes_after(previous, self.source.node.as_ref(), &file),
            content_hash, data: SourceData::file(bytes.clone()), file,
            original_node_poses: previous.map(|v| v.original_node_poses.clone()).unwrap_or_default(),
            geometry_projection: previous.map(|v| v.geometry_projection.clone()).unwrap_or_default().after_edit(Some(self.node)),
            preview_requires_rewrite, surface: Some(Arc::new(surface)),
        };
        Arc::make_mut(&mut result.0).insert(path.clone(), version);
        check_edit_cancel(Some(cancel))?;
        freeze_source_async(root, &result, path).await?;
        Ok(SurfaceCommit { before: input.before.clone(), after: result, revision: input.object.revision, bytes: bytes.capacity() })
    }
}
