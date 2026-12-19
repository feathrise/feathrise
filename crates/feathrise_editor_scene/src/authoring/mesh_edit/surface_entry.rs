//! 场景内嵌网格和资产标签的来源适配。选面、面板和所有表面操作都复用同一套工具。

use super::*;
use super::super::{jobs::DocumentCommit, selection::{AssignedFaces, SelectionTransfer}};
use crate::authoring::source_glbs::{PreparedSceneMeshEdit, surface::SurfaceInput};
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
            let (source, mesh) = NativeSource::from_document(&scene.document, origin, scene.node, world, &cancel)?;
            Ok(Prepared::native_source(source, mesh, Some(scene), previous))
        });
        Ok(())
    }

    /// 所有权交给各自历史之前，共用有界任务和取消票据。空操作不会发布配方转换或选区。
    pub(in crate::authoring::mesh_edit) fn queue_document_edit(&mut self, session: &EditorAuthoringSession,
        documents: &DocumentState, transfer: SelectionTransfer,
        edit: impl FnOnce(&AnimationDocument, usize, &AtomicBool) -> Result<Option<Arc<AnimationDocument>>, String> + Send + Sync + 'static)
        -> Result<(), String> {
        let source = self.surface_source().ok_or("网格来源已变化")?;
        let node = source.node;
        let document = self.surface_document().cloned().ok_or("网格文档尚未就绪")?;
        let scene = self.scene_document.clone();
        let root = documents.asset_root().to_owned();
        let main = if let Some(scene) = &scene {
            if !scene.input.current(session) || root != feathrise_editor_core::workspace_asset_root() {
                return Err("网格所属场景已变化".into());
            }
            if let Some(reason) = documents.file_writes.write_blocker(&root.join(&scene.source.path)) { return Err(reason.into()); }
            session.draft.as_ref().is_some_and(|draft| draft.placements_path() == scene.source.path)
        } else {
            let NativeOrigin::Asset { binding, .. } = &source.origin else { return Err("网格来源已变化".into()); };
            structure_edits::checked_source(binding, session, documents)?;
            false
        };
        self.jobs.submit_async_cancellable(JobKind::Commit, move |cancel| async move {
            let Some(next) = edit(&document, node, &cancel)? else { return Ok(Prepared::Commit(None)); };
            if cancel.load(Ordering::Acquire) { return Err("已取消网格修改".into()); }
            let commit = if let Some(scene) = scene {
                let change = scene.commit_document(&root, &cancel, next).await?;
                if main {
                    DocumentCommit::Main(Box::new(change))
                } else {
                    DocumentCommit::Source(Box::new(PreparedSceneMeshEdit {
                        source: scene.source.clone(), before: change.before, after: change.after, bytes: change.bytes,
                    }))
                }
            } else {
                DocumentCommit::File { after: next, projection: None }
            };
            Ok(Prepared::Commit(Some((commit, transfer))))
        });
        Ok(())
    }

    /// 修改器、UV、贴图、分配和节点烘焙都生成整份文档候选。
    pub(in crate::authoring::mesh_edit) fn queue_surface_edit(&mut self, session: &EditorAuthoringSession,
        documents: Option<&DocumentState>,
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
        self.queue_document_edit(session, documents, transfer, move |document, node, cancel|
            document.edit_surface_if_changed(node, |draft| edit(draft, cancel, &assigned)).map(|v| v.map(Arc::new)))
    }
}
