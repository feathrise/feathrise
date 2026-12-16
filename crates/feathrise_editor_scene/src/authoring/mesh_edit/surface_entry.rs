//! 场景内嵌网格和资产标签的来源适配。选面、面板和所有表面操作都复用同一套工具。

use super::*;
use super::super::selection::{AssignedFaces, SelectionTransfer};
use crate::authoring::source_glbs::{self, surface::{SurfaceDraft, SurfaceInput}};
use crate::ui::scene_context_menu::SceneObjectKey;
use feathrise_editor_animation_model::data::GlbStructure;

pub(in crate::authoring::mesh_edit) struct SurfaceEntry {
    pub(super) source: Arc<NativeSource>,
    pub(super) mesh: Arc<WorldMesh>,
    pub(super) owner: Arc<WorldMesh>,
    pub(super) scene: Option<Arc<SurfaceDraft>>,
}

impl MeshEditState {
    pub(in crate::authoring::mesh_edit) fn inline_surface(&self) -> bool {
        self.surface.entry.as_ref().is_some_and(|entry| entry.scene.is_some())
    }

    /// 普通文件已有原生来源。内置对象先只读物化角映射，首次有效操作才发布标准网格。
    pub(in crate::authoring::mesh_edit) fn start_surface_entry(&mut self, session: &EditorAuthoringSession,
        resume: Option<super::super::MeshEditAction>) -> Result<bool, String> {
        let (index, asset, world) = match self.target.as_ref().ok_or("当前没有网格")? {
            EditTarget::Scene(target) if target.boundary.is_none() => {
                let record = &target.record;
                (Some(target.index), None, Mat4::from_scale_rotation_translation(
                    Vec3::from_array(record.scale), record.rotation(), Vec3::from_array(record.translation)))
            }
            EditTarget::Native(target) => match &target.origin {
                NativeOrigin::Scene { object, source, .. } if session.draft.as_ref().is_some_and(|d| d.placements_path() == source.path) => {
                    let SceneObjectKey::Placement { index, .. } = &object.key else { return Ok(false); };
                    (Some(*index), None, target.world)
                }
                NativeOrigin::Asset { .. } if target.author.is_some() => (None, Some((target.origin.clone(), target.node)), target.world),
                _ => return Ok(false),
            },
            _ => return Ok(false),
        };
        let input = index.map(|index| SurfaceInput::new(session, index)).transpose()?;
        let owner = self.world_mesh.clone().ok_or("网格尚未就绪")?;
        let native = match &self.target {
            Some(EditTarget::Native(target)) => target.source.clone(),
            _ => None,
        };
        let root = feathrise_editor_core::workspace_asset_root();
        self.jobs.submit_async_cancellable(JobKind::Texture, move |cancel| async move {
            let scene = match input { Some(input) => Some(Arc::new(input.open(&root, world, &cancel).await?)), None => None };
            // 原生来源已有完整空间索引，打开面板时直接复用。
            if let (Some(source), Some(draft)) = (native, scene.as_ref()) {
                if source.node != draft.node || source.world != world
                    || !matches!(&source.origin, NativeOrigin::Scene { hash, .. } if hash == &draft.hash) {
                    return Err("场景网格版本已变化".into());
                }
                return Ok(Prepared::SurfaceLoaded(Box::new(SurfaceEntry { source, mesh: owner.clone(), owner, scene }), resume));
            }
            let (origin, node, document) = if let Some(scene) = &scene {
                (NativeOrigin::Scene { object: scene.input.object.clone(), source: scene.source.clone(),
                    edits: scene.input.edits().clone(), hash: scene.hash.clone() }, scene.node, scene.document.clone())
            } else {
                let (origin, node) = asset.ok_or("没有可用的模型文档")?;
                let NativeOrigin::Asset { document, .. } = &origin else { return Err("模型来源已变化".into()); };
                (origin.clone(), node, document.clone())
            };
            let parts = document.inspect_structure(|structure| {
                let mut prepared = structure.clone();
                prepared.prepare_surface(node)?;
                source_glbs::read_editable_geometry(&prepared, node, &cancel)
            })?;
            let (source, mesh) = NativeSource::from_parts(origin, node, world, parts)?;
            if owner.faces().len() != mesh.faces().len() { return Err("网格面映射已变化，请重新选择".into()); }
            Ok(Prepared::SurfaceLoaded(Box::new(SurfaceEntry { source: Arc::new(source), mesh, owner, scene }), resume))
        });
        Ok(true)
    }

    pub(in crate::authoring::mesh_edit) fn accept_surface_entry(&mut self, session: &EditorAuthoringSession,
        entry: Box<SurfaceEntry>) -> Result<(), String> {
        if self.world_mesh.as_ref().is_none_or(|mesh| !Arc::ptr_eq(mesh, &entry.owner))
            || entry.scene.as_ref().is_some_and(|scene| !scene.input.current(session)) {
            return Err("场景或工作网格已变化".into());
        }
        self.surface.entry = Some(entry);
        Ok(())
    }

    /// 修改器、UV、贴图、分配和节点烘焙共用完整文档事务。来源只决定提交到哪个文档的历史。
    pub(in crate::authoring::mesh_edit) fn queue_surface_edit(&mut self, source: &Arc<NativeSource>, session: &EditorAuthoringSession,
        documents: Option<&DocumentState>, animation: Option<&mut AnimationEditorState>,
        edit: impl FnOnce(&mut GlbStructure, &AtomicBool, &AssignedFaces) -> Result<bool, String> + Send + Sync + 'static) -> Result<(), String> {
        let documents = documents.ok_or("工程文件尚未就绪")?;
        let mesh = self.surface_mesh().cloned().ok_or("网格选区尚未就绪")?;
        let assigned = Arc::new(AssignedFaces::new());
        // 修改器会更换几何拓扑，不能把原编号当成纹理编辑前后的同一个面。
        let transfer = if self.surface_active() {
            SelectionTransfer::Surface(mesh.faces().len(), self.selected.clone(), assigned.clone())
        } else {
            SelectionTransfer::Reload(mesh, self.kind, self.selected.clone())
        };
        if let Some(scene) = self.surface.entry.as_ref().and_then(|e| e.scene.clone()) {
            let root = documents.asset_root().to_owned();
            if !scene.input.current(session) || root != feathrise_editor_core::workspace_asset_root() {
                return Err("表面所属场景已变化".into());
            }
            if let Some(reason) = documents.file_writes.write_blocker(&root.join(&scene.source.path)) { return Err(reason.into()); }
            self.jobs.submit_async_cancellable(JobKind::Texture, move |cancel| async move {
                let change = scene.edit(&root, &cancel, |draft| edit(draft, &cancel, &assigned)).await?;
                Ok(Prepared::SurfaceChanged(change.map(Box::new), transfer))
            });
        } else {
            let NativeOrigin::Asset { binding, document, .. } = &source.origin else { return Err("来源已变化".into()); };
            let file = structure_edits::checked_source(binding, session, documents)?;
            let root = binding.asset_root.clone();
            let path = binding.path.clone();
            let cancel = Arc::new(AtomicBool::new(false));
            self.surface.file_cancel = Arc::downgrade(&cancel);
            animation.ok_or("GLB 文件工作区不可用")?.queue_surface_edit(&file, document, source.node, move |draft| {
                source_glbs::source_path(&root, &path)?;
                let changed = edit(draft, &cancel, &assigned)?;
                if cancel.load(Ordering::Relaxed) { return Err("已取消表面编辑".into()); }
                Ok(changed)
            })?;
            if let Some(EditTarget::Native(target)) = &mut self.target {
                target.pending_commit = Some(0);
                target.pending_selection = Some(transfer);
            }
        }
        Ok(())
    }
}
