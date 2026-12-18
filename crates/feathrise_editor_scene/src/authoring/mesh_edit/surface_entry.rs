//! 场景内嵌网格和资产标签的来源适配。选面、面板和所有表面操作都复用同一套工具。

use super::*;
use super::super::selection::{AssignedFaces, SelectionTransfer};
use crate::authoring::source_glbs::{self, surface::{SurfaceDraft, SurfaceInput}};
use feathrise_editor_animation_model::data::GlbStructure;

impl MeshEditState {
    pub(in crate::authoring::mesh_edit) fn inline_surface(&self) -> bool {
        self.scene_document.is_some()
    }

    /// 进入内置模型与撤销首次修改使用同一读取路径。后台只物化选中节点，不修改作者文档。
    pub(in crate::authoring::mesh_edit) fn load_scene_mesh(&mut self, session: &EditorAuthoringSession,
        previous: Option<SelectionTransfer>) -> Result<(), String> {
        let target = self.target.as_ref().and_then(EditTarget::scene).ok_or("场景网格已变化")?;
        let record = &target.record;
        let world = Mat4::from_scale_rotation_translation(Vec3::from_array(record.scale),
            record.rotation(), Vec3::from_array(record.translation));
        let input = SurfaceInput::new(session, target.index)?;
        let root = feathrise_editor_core::workspace_asset_root();
        self.jobs.submit_async_cancellable(JobKind::Enter, move |cancel| async move {
            let scene = Arc::new(input.open(&root, world, &cancel).await?);
            let origin = NativeOrigin::Scene { object: scene.input.object.clone(), source: scene.source.clone(),
                edits: scene.input.edits().clone(), hash: scene.hash.clone() };
            let (source, mesh) = NativeSource::from_document(&scene.document, origin, scene.node, world, &cancel, true)?;
            let selected = previous.map_or_else(MeshSelection::default, |transfer| transfer.restore(&mesh));
            Ok(Prepared::NativeSource { source: Arc::new(source), mesh, selected, scene: Some(scene), convert_recipe: true })
        });
        Ok(())
    }

    /// 首次改形和表面操作都在隔离副本里完成。空操作、取消或版本变化时不发布参数转换。
    pub(in crate::authoring::mesh_edit) fn queue_scene_edit(&mut self, session: &EditorAuthoringSession,
        documents: &DocumentState, transfer: SelectionTransfer,
        edit: impl FnOnce(&SurfaceDraft, &AtomicBool) -> Result<Option<Arc<AnimationDocument>>, String> + Send + Sync + 'static)
        -> Result<(), String> {
        let scene = self.scene_document.clone().ok_or("场景网格尚未就绪")?;
        let root = documents.asset_root().to_owned();
        if !scene.input.current(session) || root != feathrise_editor_core::workspace_asset_root() {
            return Err("网格所属场景已变化".into());
        }
        if let Some(reason) = documents.file_writes.write_blocker(&root.join(&scene.source.path)) { return Err(reason.into()); }
        self.jobs.submit_async_cancellable(JobKind::Texture, move |cancel| async move {
            let change = match edit(&scene, &cancel)? {
                Some(next) => Some(scene.commit_document(&root, &cancel, &next).await?),
                None => None,
            };
            Ok(Prepared::SurfaceChanged(change.map(Box::new), transfer))
        });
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
        if self.inline_surface() {
            self.queue_scene_edit(session, documents, transfer, move |scene, cancel|
                scene.document.edit_surface_if_changed(scene.node, |draft| edit(draft, cancel, &assigned)).map(|v| v.map(Arc::new)))?;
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
