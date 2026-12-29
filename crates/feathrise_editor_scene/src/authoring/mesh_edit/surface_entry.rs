//! 场景内嵌网格和资产标签的来源适配。选面、面板和所有表面操作都复用同一套工具。

use crate::authoring::source_glbs::surface::{SurfaceSession, MainMeshChange};
use super::*;
use std::sync::atomic::Ordering;
use super::super::{jobs::DocumentCommit, selection::{AssignedFaces, SelectionTransfer}};
use feathrise_editor_animation_model::resources::MeshCommitKind;
use feathrise_editor_scene_model::mesh_session::input::SurfaceEdit;

impl MeshEditState {
    /// 所有权交给各自历史之前，共用有界任务和取消票据。空操作不会发布配方转换或选区。
    pub(in crate::authoring::mesh_edit) fn queue_document_edit(&mut self, session: &EditorAuthoringSession,
        documents: &DocumentState, kind: MeshCommitKind, transfer: SelectionTransfer,
        edit: impl FnOnce(&AnimationDocument, usize, &AtomicBool) -> Result<Option<(Arc<AnimationDocument>, Option<MainMeshChange>)>, String> + Send + Sync + 'static)
        -> Result<(), String> {
        let source = self.surface_source().ok_or("网格来源已变化")?;
        let node = source.node;
        let document = self.surface_document().cloned().ok_or("网格文档尚未就绪")?;
        let scene = self.scene_document.clone();
        let root = documents.asset_root().to_owned();
        if let Some(scene) = &scene {
            let path = root.join(&scene.source.path);
            if !scene.input.current(session) || scene.document.source_path() != path {
                return Err("网格所属工程或场景已变化".into());
            }
            if let Some(reason) = documents.file_writes.write_blocker(&path) { return Err(reason.into()); }
        } else {
            let NativeOrigin::Asset { binding, .. } = &source.origin else { return Err("网格来源已变化".into()); };
            structure_edits::checked_source(binding, session, documents)?;
        }
        self.jobs.submit_async_cancellable(JobKind::Commit, move |cancel| async move {
            let Some((next, change)) = edit(&document, node, &cancel)? else { return Ok(Prepared::Commit(None)); };
            if cancel.load(Ordering::Acquire) { return Err("已取消网格修改".into()); }
            let commit = if let Some(scene) = scene {
                DocumentCommit::Scene(Box::new(feathrise_editor_scene_glb::surface::commit_mesh_edit(&scene, &root, &cancel, next, kind, change).await?))
            } else {
                DocumentCommit::File { after: next, kind }
            };
            Ok(Prepared::Commit(Some((commit, transfer))))
        });
        Ok(())
    }

    /// 修改器、UV、贴图、分配和节点烘焙都生成整份文档候选。
    pub(in crate::authoring::mesh_edit) fn queue_surface_edit(&mut self, session: &EditorAuthoringSession,
        documents: Option<&DocumentState>,
        edit: SurfaceEdit) -> Result<(), String> {
        let documents = documents.ok_or("工程文件尚未就绪")?;
        let mesh = self.surface_mesh().cloned().ok_or("网格选区尚未就绪")?;
        let assigned = Arc::new(AssignedFaces::new());
        // 修改器会更换几何拓扑，不能把原编号当成纹理编辑前后的同一个面。
        let transfer = if self.surface_active() {
            SelectionTransfer::Surface(mesh.faces().len(), self.selected.clone(), assigned.clone())
        } else {
            SelectionTransfer::Reload(mesh, self.kind, self.selected.clone())
        };
        self.queue_document_edit(session, documents, MeshCommitKind::Surface, transfer,
            move |document, node, cancel|
                document.edit_surface_if_changed(node, |draft| edit(draft, cancel, &assigned)).map(|v| v.map(|doc| (Arc::new(doc), None))))
    }
}
