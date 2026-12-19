//! 网格候选只提交一次。历史归属和实例投影由来源决定，等待、回执与选区迁移共用一套流程。

use super::*;
use super::super::{jobs::DocumentCommit, native_source::scene_surface_candidate};
use crate::ui::{asset_preview::structure_edits, scene_source_glb::{SourceGlbReceipt, SourceGlbRequest}};
use feathrise_editor_animation_model::resources::MeshGeometryTarget;

impl NativeContext<'_, '_> {
    pub(super) fn collect_results(&mut self, state: &mut MeshEditState) -> Result<(), String> {
        if let Some(textures) = &mut self.textures {
            for picked in textures.read() { state.surface.collect_texture(picked); }
        }
        // 失焦、布局拖动、菜单和保存都可暂停输入，但不能让属于本次操作的回执过期。
        if let Some(id) = state.pending_scene_commit()
            && let Some(receipts) = self.receipts.as_mut()
            && let Some(receipt) = receipts.read().find(|receipt| receipt.id == id)
            && let Some(EditTarget::Native(target)) = state.target.as_mut()
        {
            if !matches!(receipt.result, Ok(true)) {
                target.pending_commit = None;
                return receipt.result.clone().map(drop);
            }
            if let Some(PendingCommit { receipt: CommitReceipt::Scene { request, .. }, .. }) = &mut target.pending_commit {
                *request = None;
            }
        }
        Ok(())
    }

    /// 回执只说明历史已经接管，画布可能稍后换代。换成其他文档时撤销本笔选区迁移。
    pub(super) fn awaiting_commit(&mut self, target: &mut NativeTarget, frame: &NativeFrame) -> bool {
        let Some(pending) = &target.pending_commit else { return false; };
        let adopted = match (&pending.receipt, &frame.origin) {
            (CommitReceipt::Scene { request: Some(_), .. }, _) => return true,
            (CommitReceipt::Scene { expected, .. }, NativeOrigin::Scene { edits, .. }) =>
                edits.verify_current(expected).is_ok(),
            (CommitReceipt::File(after), NativeOrigin::Asset { document, .. }) => {
                if frame.busy { return true; }
                self.tree.p1().as_deref().and_then(|animation| animation.sessions.get(document.source_path()))
                    .is_some_and(|session| Arc::ptr_eq(&session.document, document) && session.adopted_mesh_edit(after))
            }
            _ => false,
        };
        if !adopted { target.pending_commit = None; }
        false
    }

    /// 已确认的点边面变换和表面修改都交给同一历史入口，禁止按文件名或忙碌状态猜测成功。
    pub(super) fn publish_commit(&mut self, state: &mut MeshEditState, world: &mut EditWorld,
        session: &mut EditorAuthoringSession, editor: &mut SceneEditorState,
        commit: DocumentCommit, selection: SelectionTransfer) -> Result<(), String> {
        if state.scene_document.as_ref().is_some_and(|scene| !scene.input.current(session)) {
            return Err("场景或工作网格已变化".into());
        }
        if let DocumentCommit::Main(change) = commit {
            let index = world.commit_surface(session, editor, *change)?;
            if !state.bind_main_scene(session, index, Some(selection)) { exit(state, world); }
            return Ok(());
        }
        let Some(EditTarget::Native(target)) = state.target.as_mut() else { return Err("网格来源已变化".into()); };
        let receipt = match (&target.origin, commit) {
            (NativeOrigin::Asset { binding, document, .. }, DocumentCommit::File { after, projection }) => {
                let documents = self.documents.as_deref().ok_or("文件工作区不可用，未提交网格")?;
                let projection = projection.map(|owner| self.animation_host.as_deref()
                    .and_then(|host| host.project_identity.as_ref())
                    .filter(|project| project.asset_root.as_path() == documents.asset_root())
                    .map(|project| (owner, project)).ok_or("工程身份尚未就绪，未提交网格")).transpose()?;
                let mut tree = self.tree.p1();
                let animation = tree.as_deref_mut().ok_or("GLB 文件工作区不可用")?;
                structure_edits::queue_prepared_mesh(animation, binding, session, documents, document,
                    target.node, projection, after.clone())?;
                CommitReceipt::File(after)
            }
            (NativeOrigin::Scene { object, source, edits, .. }, DocumentCommit::Source(edit)) => {
                if session.source_glb_busy || !source.same_confirmed_address(&edit.source)
                    || edits.verify_current(&edit.before).is_err()
                    || session.draft.as_ref().is_none_or(|draft| draft.source_glb_edits.verify_current(edits).is_err())
                { return Err("场景源 GLB 草稿已变化，请等待同步".into()); }
                let requests = self.requests.as_deref_mut().ok_or("场景源 GLB 事务不可用")?;
                let receipt = SourceGlbReceipt::next_id();
                let expected = edit.after.clone();
                requests.write(SourceGlbRequest::MeshPrepared { target: object.clone(), edit: *edit, receipt });
                CommitReceipt::Scene { request: Some(receipt), expected }
            }
            _ => return Err("网格来源与候选不一致".into()),
        };
        target.pending_commit = Some(PendingCommit { receipt, selection });
        Ok(())
    }

    pub(super) fn confirm_movement(&mut self, state: &mut MeshEditState, world: &mut EditWorld,
        session: &mut EditorAuthoringSession, editor: &mut SceneEditorState,
        movement: &mut ElementMove, mesh: &Arc<WorldMesh>) -> Result<bool, String> {
        if movement.preview.change.is_none() { return Ok(false); }
        // 空气墙保存在边界文档，不经过 GLB 的实例换代。
        if let Some(EditTarget::Scene(target)) = &mut state.target && state.scene_document.is_none() {
            let record = movement.preview.scene()?;
            if !world.commit(target, record, session, editor)? { return Ok(false); }
            target.record = record.clone();
            target.source = movement.preview.boundary.take();
            if target.boundary.is_some() {
                target.boundary = session.draft.as_ref().and_then(|draft| draft.boundaries.as_ref())
                    .and_then(|doc| doc.paths.get(target.index)).cloned().map(Arc::new);
            }
            target.author_revision = session.revision;
            if let Some((kind, selected)) = movement.result_selection.take() {
                state.kind = kind;
                state.selected = selected;
            }
            if let Some(mesh) = movement.visual_mesh.take() {
                state.world_mesh = Some(mesh);
                state.pivot = None;
            }
            return Ok(true);
        }
        let transfer = movement.result_selection.take()
            .map(|(kind, selected)| SelectionTransfer::Elements(kind, selected))
            .unwrap_or_else(|| SelectionTransfer::Reload(mesh.clone(), state.kind, state.selected.clone()));
        let commit = match state.target.as_ref().ok_or("网格来源已变化")? {
            EditTarget::Scene(_) => {
                let after = state.surface_candidate_for(movement).and_then(|candidate| {
                    self.file_projection.as_deref()?.prepared_placement(&candidate.document, candidate.node,
                        candidate.entity, candidate.world, candidate.ticket)
                }).ok_or("当前显示的网格候选已失效")?;
                // 首次转换需要将摆放配方和文档一起交给场景历史，等待期间保留同一预览。
                state.queue_document_edit(session, self.documents.as_deref().ok_or("文件工作区不可用")?,
                    transfer, move |_, _, _| Ok(Some(after)))?;
                return Ok(true);
            }
            EditTarget::Native(target) => match &target.origin {
                NativeOrigin::Boundary(_) => unreachable!("边界由场景事务确认"),
                NativeOrigin::Asset { binding, document, .. } => {
                    let owner = MeshGeometryTarget {
                        tab: binding.tab, entity: target.entity, root: target.root, generation: binding.generation };
                    let after = self.file_projection.as_deref().and_then(|projection| projection.prepared_gesture(
                        document, target.node, target.entity, target.world, movement.surface_ticket, &owner))
                        .ok_or("当前显示的网格候选已失效")?;
                    DocumentCommit::File { after, projection: Some(owner) }
                }
                NativeOrigin::Scene { .. } => {
                    let edit = scene_surface_candidate(target, movement).and_then(|candidate|
                        self.scene_projection.as_deref()?.prepared_gesture(&candidate.entry(), candidate.ticket))
                        .ok_or("当前显示的场景网格候选已失效")?;
                    DocumentCommit::Source(Box::new(edit))
                }
            },
        };
        self.publish_commit(state, world, session, editor, commit, transfer)?;
        Ok(true)
    }
}
