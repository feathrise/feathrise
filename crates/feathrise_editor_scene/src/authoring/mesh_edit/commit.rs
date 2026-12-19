//! 网格候选只提交一次。历史归属和实例投影由来源决定，等待、回执与选区迁移共用一套流程。

use super::*;
use super::session::NativeFrame;
use super::super::{jobs::DocumentCommit, native_source::scene_surface_candidate};
use crate::ui::{asset_preview::structure_edits, scene_source_glb::{SourceGlbReceipt, SourceGlbRequest}};
use crate::types::EditorAction;
use crate::ui::{asset_preview::surface_projection::{Gesture, SurfaceProjection}, scene_source_glb::SceneProjection};
use feathrise_editor_animation_model::{
    data::AnimationDocument,
    resources::{MeshCommitKind, MeshGeometryTarget, PendingAction},
};

impl MeshEditState {
    /// 渲染和确认读取同一份手势回执，只有已显示且仍属于本次手势的文档能提交。
    pub(crate) fn gesture(&self, file: Option<&SurfaceProjection>, scene: Option<&SceneProjection>) -> Option<Gesture> {
        self.gesture_for(self.movement.as_ref()?, file, scene)
    }

    pub(super) fn gesture_for(&self, movement: &ElementMove,
        file: Option<&SurfaceProjection>, scene: Option<&SceneProjection>) -> Option<Gesture> {
        if let Some(candidate) = self.surface_candidate_for(movement) {
            let owner = match self.target.as_ref()? {
                EditTarget::Scene(_) => None,
                EditTarget::Native(target) => Some(target.geometry_owner()?),
            };
            return Some(file.map_or(Gesture::Pending, |view| view.gesture(&candidate, owner.as_ref())));
        }
        let EditTarget::Native(target) = self.target.as_ref()? else { return None; };
        let candidate = scene_surface_candidate(target, movement, self.scene_document.as_deref()?)?;
        Some(scene.map_or(Gesture::Pending, |view| view.gesture(&candidate.entry, candidate.input.ticket)))
    }

    /// 保存意图属于原文档，只有本笔实际入栈的结果能替代它。重开同路径不继承保存。
    fn commit_document_matches(&self, document: &Arc<AnimationDocument>) -> bool {
        let Some(EditTarget::Native(target)) = &self.target else { return false; };
        let NativeOrigin::Asset { document: original, .. } = &target.origin else { return false; };
        let expected = match target.pending_commit.as_ref().map(|pending| &pending.receipt) {
            Some(CommitReceipt::File(adopted)) => adopted,
            _ => original,
        };
        Arc::ptr_eq(expected, document)
    }

    /// 首笔修改确认时历史仍可能是干净的。只延后本文件的保存，不能让撤销抢先回退上一笔。
    pub(crate) fn defer_file_command(&mut self, document: &Arc<AnimationDocument>, action: EditorAction) -> bool {
        if !self.confirming() || !self.commit_document_matches(document) { return false; }
        self.after_confirmation.get_or_insert_default().save |= action == EditorAction::Save;
        true
    }
}

impl NativeTarget {
    fn geometry_owner(&self) -> Option<MeshGeometryTarget> {
        let NativeOrigin::Asset { binding, .. } = &self.origin else { return None; };
        Some(MeshGeometryTarget { tab: binding.tab, entity: self.entity, root: self.root, generation: binding.generation })
    }
}

impl PendingCommit {
    /// 历史已经接管，画布可能稍后换代。选区只交给本笔历史实际采用的文档。
    pub(super) fn matches_frame(&self, frame: &NativeFrame) -> bool {
        match (&self.receipt, &frame.origin) {
            (CommitReceipt::Scene { request: None, expected }, NativeOrigin::Scene { edits, .. }) =>
                edits.verify_current(expected).is_ok(),
            (CommitReceipt::File(expected), NativeOrigin::Asset { document, .. }) => Arc::ptr_eq(document, expected),
            _ => false,
        }
    }
}

impl NativeContext<'_, '_> {
    /// 先处理已确认的修改，再决定是否退出工具。不能靠当前视口、焦点或鼠标捕获来推进历史。
    pub(super) fn advance_commit(&mut self, state: &mut MeshEditState, world: &mut EditWorld,
        session: &mut EditorAuthoringSession, editor: &mut SceneEditorState) {
        match self.poll_commit(state, world, session, editor) {
            Ok(None) => return,
            Ok(Some(message)) => {
                if let Some(editing) = &mut self.editing { editing.finish_mesh_commit(None); }
                editor.status = message.into();
                self.finish_confirmation(state, world, editor);
            }
            Err(reason) => {
                if let Some(editing) = &mut self.editing { editing.finish_mesh_commit(Some(&reason)); }
                if let Some(EditTarget::Native(target)) = &mut state.target { target.pending_commit = None; }
                world.restore(state);
                if state.scene_document.is_some() { editor.save_requested = false; }
                crate::ui::scene_source_glb::preserve_confirmed_failure(editor, &reason);
            }
        }
        state.after_confirmation = default();
    }

    /// 无变化、边界直接采用、文件或场景历史异步采用，都只在成功后交还原命令一次。
    pub(super) fn finish_confirmation(&mut self, state: &mut MeshEditState, world: &mut EditWorld,
        editor: &mut SceneEditorState) {
        let next = state.after_confirmation.take().unwrap_or_default();
        if next.save && state.scene_document.is_none() && matches!(state.target, Some(EditTarget::Native(_))) {
            // 由原文件的标准保存工作流核验外部变化。切换工作台后不向别的文件转发保存。
            if let Some(animation) = self.animation.as_deref_mut()
                && animation.current().is_some_and(|session|
                    !session.source_changed && state.commit_document_matches(&session.document))
                && animation.pending.is_none() && animation.pending_model.is_none()
            {
                animation.pending = Some(PendingAction::Save);
            } else {
                editor.status = "原 GLB 修改已保留，文件或工作台状态已变化，未执行保存".into();
            }
        } else if next.save {
            editor.save_requested = true;
        }
        if next.close && !editor.close_requested { editor.toggle_close_request(); }
        if next.leave || editor.close_requested { exit(state, world); }
    }

    fn poll_commit(&mut self, state: &mut MeshEditState, world: &mut EditWorld,
        session: &mut EditorAuthoringSession, editor: &mut SceneEditorState) -> Result<Option<&'static str>, String> {
        if state.jobs.waiting() == Some(JobKind::Commit) {
            // 切换标签可能触发另一文档读取，上一任务归还文件工作槽后再移交同一份候选。
            if state.scene_document.is_none() && self.animation.as_deref()
                .is_some_and(|animation| animation.busy() || animation.mesh_geometry_transition.is_some())
            { return Ok(None); }
            let Some((_, result)) = state.jobs.poll() else { return Ok(None); };
            let Prepared::Commit(change) = result? else { return Err("网格确认任务已变化".into()); };
            let Some((commit, selection)) = change else { return Ok(Some("网格未变化")); };
            self.publish_commit(state, world, session, editor, commit, selection)?;
        }
        if let Some(EditTarget::Native(target)) = state.target.as_mut()
            && let Some(pending) = target.pending_commit.as_mut() {
            match &mut pending.receipt {
                CommitReceipt::Scene { request, expected } => {
                    if let Some(id) = *request {
                        let receipts = self.receipts.as_mut().ok_or("场景网格回执不可用")?;
                        let Some(receipt) = receipts.read().find(|receipt| receipt.id == id) else { return Ok(None); };
                        if !receipt.result.clone()? {
                            target.pending_commit = None;
                            return Ok(Some("网格未变化"));
                        }
                        *request = None;
                        let draft = session.draft.as_ref().ok_or("原场景已关闭")?;
                        draft.source_glb_edits.verify_current(expected)?;
                    }
                }
                CommitReceipt::PendingFile(after) => {
                    let animation = self.animation.as_deref().ok_or("GLB 文件工作区不可用")?;
                    if animation.mesh_geometry_work.as_ref().is_some_and(|work| work.source == after.source_path()) {
                        return Ok(None);
                    }
                    let adopted = animation.sessions.get(after.source_path()).filter(|s| s.adopted_mesh_edit(after))
                        .ok_or_else(|| animation.structure_feedback.clone().unwrap_or_else(||
                            "原 GLB 文档或文件版本已变化，未采用网格修改".into()))?;
                    pending.receipt = CommitReceipt::File(adopted.document.clone());
                }
                CommitReceipt::File(_) => {}
            }
        }
        Ok(Some("已提交网格修改，正在同步画面"))
    }

    /// 已确认的点边面变换和表面修改都交给同一历史入口，禁止按文件名或忙碌状态猜测成功。
    fn publish_commit(&mut self, state: &mut MeshEditState, world: &mut EditWorld,
        session: &mut EditorAuthoringSession, editor: &mut SceneEditorState,
        commit: DocumentCommit, selection: SelectionTransfer) -> Result<(), String> {
        let documents = self.documents.as_deref().ok_or("文件工作区不可用，未提交网格")?;
        if let DocumentCommit::Scene(edit) = &commit {
            let scene = state.scene_document.as_ref().ok_or("场景网格文档已变化")?;
            let path = documents.asset_root().join(&edit.source.path);
            if !scene.input.current(session) || scene.document.source_path() != path
                || !scene.source.same_confirmed_address(&edit.source) {
                return Err("网格所属工程、场景或节点已变化".into());
            }
            if let Some(reason) = documents.file_writes.write_blocker(&path) { return Err(reason.into()); }
        }
        let (target, receipt) = match commit {
            DocumentCommit::File { after, kind } => {
                let Some(EditTarget::Native(target)) = &mut state.target else { return Err("文件网格来源已变化".into()); };
                let NativeOrigin::Asset { binding, document, .. } = &target.origin else { return Err("文件来源已变化".into()); };
                let owner = target.geometry_owner().ok_or("文件来源已变化")?;
                let project = self.animation_host.as_deref().and_then(|host| host.project_identity.as_ref())
                    .filter(|project| project.asset_root.as_path() == documents.asset_root())
                    .ok_or("工程身份尚未就绪，未提交网格")?;
                let animation = self.animation.as_deref_mut().ok_or("GLB 文件工作区不可用")?;
                structure_edits::queue_prepared_mesh(animation, binding, session, documents, document,
                    target.node, kind, owner, project, after.clone())?;
                animation.structure_feedback = None;
                (target, CommitReceipt::PendingFile(after))
            }
            DocumentCommit::Scene(edit) => {
                // 只有同时更换了真实摆放的结果才需要就地接管目录和实例，其余都走场景源历史。
                if edit.after.surface_change_since(&edit.before).is_some() {
                    let index = world.commit_surface(session, editor, *edit)?;
                    if !state.bind_main_scene(session, index, Some(selection)) { exit(state, world); }
                    return Ok(());
                }
                let Some(EditTarget::Native(target)) = &mut state.target else { return Err("场景网格缺少摆放事务".into()); };
                let NativeOrigin::Scene { object, source, edits, .. } = &target.origin else { return Err("场景来源已变化".into()); };
                if session.source_glb_busy || !source.same_confirmed_address(&edit.source)
                    || edits.verify_current(&edit.before).is_err()
                    || session.draft.as_ref().is_none_or(|draft| draft.source_glb_edits.verify_current(edits).is_err())
                { return Err("场景源 GLB 草稿已变化，请等待同步".into()); }
                let requests = self.requests.as_deref_mut().ok_or("场景源 GLB 事务不可用")?;
                let receipt = SourceGlbReceipt::next_id();
                let expected = edit.after.clone();
                requests.write(SourceGlbRequest::MeshPrepared { target: object.clone(), edit: *edit, receipt });
                (target, CommitReceipt::Scene { request: Some(receipt), expected })
            }
        };
        target.pending_commit = Some(PendingCommit { receipt, selection });
        Ok(())
    }

    pub(super) fn confirm_movement(&mut self, state: &mut MeshEditState, world: &mut EditWorld,
        session: &mut EditorAuthoringSession, editor: &mut SceneEditorState,
        movement: &mut ElementMove, mesh: &Arc<WorldMesh>, after: Option<Arc<AnimationDocument>>) -> Result<bool, String> {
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
        let after = after.ok_or("当前显示的网格候选已失效")?;
        let documents = self.documents.as_deref().ok_or("文件工作区不可用")?;
        state.queue_document_edit(session, documents, MeshCommitKind::Geometry, transfer, move |_, _, _| Ok(Some(after)))?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        authoring::{EditorCommand, mesh_edit::tests as mesh},
        viewport::placement_move::interaction_tests as fixture,
    };
    use std::time::{Duration, Instant};

    fn confirm_translation(app: &mut App, node: Entity) -> Vec2 {
        let cursor = Vec2::new(0.025, 0.);
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
        for (key, point) in [(KeyCode::KeyG, Vec2::ZERO), (KeyCode::KeyX, cursor), (KeyCode::Enter, cursor)] {
            app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(key);
            fixture::step(app, node, point);
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while !app.world().resource::<MeshEditState>().committing() {
            assert!(Instant::now() < deadline, "{}", app.world().resource::<SceneEditorState>().status);
            fixture::step(app, node, cursor);
            std::thread::yield_now();
        }
        cursor
    }

    #[test]
    fn scene_history_stays_guarded_between_commit_job_and_source_receipt() {
        use crate::authoring::mesh_edit::MeshEditInput;
        #[derive(Resource, Default)]
        struct Witness(bool);

        let (mut app, _, node) = mesh::app();
        // 首次修改已入栈。捕捉第二次确认离开计算槽、源事务尚未读取消息的同一帧。
        app.init_resource::<Witness>().add_systems(Update, (|mut requests: MessageReader<SourceGlbRequest>,
            state: Res<MeshEditState>, session: Res<EditorAuthoringSession>, mut witness: ResMut<Witness>| {
            if !requests.read().any(|request| matches!(request, SourceGlbRequest::MeshPrepared { .. })) { return; }
            assert!(!session.source_glb_busy);
            assert_eq!(session.undo.len(), 1);
            assert!(!state.moving() && state.committing_scene());
            witness.0 = true;
        }).after(MeshEditInput).before(crate::SceneEditorSystemSet::Tasks));
        mesh::enter(&mut app, node);
        for round in 0..2 {
            if round == 1 { mesh::run_mesh_action(&mut app, node, MeshEditAction::SelectAll); }
            let cursor = confirm_translation(&mut app, node);
            mesh::step_until_ready(&mut app, node, cursor);
        }
        assert!(app.world().resource::<Witness>().0);
        assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 2);
        assert!(!app.world().resource::<MeshEditState>().committing_scene());
    }

    #[test]
    fn first_commit_survives_immediate_tab_and_close_but_rejects_a_stale_revision() {
        use MeshSurfaceAction::NewMaterial;
        let material = MeshEditAction::Surface(NewMaterial);
        for (action, key, conflict) in [
            (MeshEditAction::Move, KeyCode::Tab, false),
            (material, KeyCode::Tab, false),
            (material, KeyCode::F12, false),
            (material, KeyCode::F12, true),
        ] {
            let (mut app, _, node) = mesh::app();
            mesh::enter(&mut app, node);
            let before = mesh::current(&app).clone();
            if action == MeshEditAction::Move {
                confirm_translation(&mut app, node);
            } else {
                for action in [MeshEditAction::Surface(MeshSurfaceAction::Toggle), MeshEditAction::SelectAll, action] {
                    app.world_mut().resource_mut::<MeshEditState>().request = Some(action);
                    fixture::step(&mut app, node, Vec2::ZERO);
                }
            }
            assert!(app.world().resource::<MeshEditState>().committing_scene(),
                "{}", app.world().resource::<SceneEditorState>().status);
            assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
            if conflict {
                app.world_mut().resource_mut::<EditorAuthoringSession>().revision += 1;
            }
            // 不先等后台完成，直接在确认后的下一帧退出。不能让关闭抢在第一笔历史之前。
            let mut keyboard = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            keyboard.reset(key);
            keyboard.press(key);
            mesh::step_until_ready(&mut app, node, Vec2::ZERO);
            let session = app.world().resource::<EditorAuthoringSession>();
            let editor = app.world().resource::<SceneEditorState>();
            if conflict {
                assert_eq!(mesh::current(&app), &before);
                assert!(session.undo.is_empty() && !editor.close_requested);
                assert!(editor.status.contains("未采用网格修改"), "{}", editor.status);
            } else {
                assert_eq!(session.undo.len(), 1, "{}", editor.status);
                assert!(matches!(&session.undo[0], EditorCommand::SourceGlbsChanged { .. }));
                assert_eq!(mesh::current(&app).id, before.id);
                assert!(!is_builtin_mesh(&mesh::current(&app).asset_target));
                assert!(!app.world().resource::<MeshEditState>().active());
                assert_eq!(editor.close_requested, key == KeyCode::F12);
            }
        }
    }
}
