//! 网格候选只提交一次。历史归属和实例投影由来源决定，等待、回执与选区迁移共用一套流程。

use super::*;
use super::session::NativeFrame;
use super::super::{jobs::DocumentCommit, native_source::scene_surface_candidate, selection_geometry::SelectionGeometry};
use crate::authoring::source_glbs::SourceGlbEdits;
use crate::ui::{asset_preview::structure_edits, scene_source_glb::{SourceGlbReceipt, SourceGlbRequest}};
use crate::ui::asset_preview::documents::RequestDocumentCommand;
use crate::ui::{mesh_display::MeshDisplayRef, mesh_projection::Gesture};
use feathrise_editor_animation_model::{
    data::AnimationDocument,
    resources::{MeshCommitKind, MeshGeometryTarget},
};

impl MeshEditState {
    /// 渲染和确认读取同一份手势回执，只有已显示且仍属于本次手势的文档能提交。
    pub(crate) fn gesture(&self, display: MeshDisplayRef) -> Option<Gesture> {
        self.gesture_for(self.movement.as_ref()?, display)
    }

    pub(super) fn gesture_for(&self, movement: &ElementMove, display: MeshDisplayRef) -> Option<Gesture> {
        let EditTarget::Native(target) = self.target.as_ref()? else { return None; };
        if let Some(candidate) = self.surface_candidate_for(movement) {
            // 配方展开也复用此投影槽，只有文件工作台需要独立标签的几何所有者。
            return Some(display.surface(&candidate, target.geometry_owner().as_ref()));
        }
        let candidate = scene_surface_candidate(target, movement, self.scene_document.as_deref()?)?;
        Some(display.scene(&candidate.entry, candidate.input.ticket))
    }

    /// 保存意图属于原文档，只有本笔实际入栈的结果能替代它。重开同路径不继承保存。
    pub(crate) fn owns_file_document(&self, session: &feathrise_editor_animation_model::resources::Session) -> bool {
        let Some(EditTarget::Native(target)) = &self.target else { return false; };
        let NativeOrigin::Asset { document, .. } = &target.origin else { return false; };
        let expected = match target.pending_commit.as_ref().map(|pending| &pending.receipt) {
            Some(CommitReceipt::File(adopted)) => adopted,
            // 历史已落在新游标、网格输入尚未收取回执的间隙也属于本次确认。
            Some(CommitReceipt::PendingFile(after)) if session.adopted_mesh_edit(after) => return true,
            _ => document,
        };
        Arc::ptr_eq(expected, &session.document)
    }

    /// 顶栏和快捷键都只登记本次确认的一次保存，后续重复请求合并，失败统一丢弃。
    pub(crate) fn defer_save(&mut self) {
        self.after_confirmation.get_or_insert_default().save = true;
    }

    /// 保存请求移交文档前仍属显式提交，宿主不能在这段时间用旧磁盘内容启动试玩。
    pub(crate) fn save_deferred(&self) -> bool {
        self.after_confirmation.as_ref().is_some_and(|next| next.save)
    }

    pub(crate) fn deferred_file_save(&self) -> Option<&std::path::Path> {
        let EditTarget::Native(target) = self.target.as_ref()? else { return None; };
        let NativeOrigin::Asset { document, .. } = &target.origin else { return None; };
        self.save_deferred().then(|| document.source_path())
    }

    pub(crate) fn awaiting_file_history(&self) -> bool {
        matches!(&self.target, Some(EditTarget::Native(target)) if matches!(
            target.pending_commit.as_ref().map(|pending| &pending.receipt), Some(CommitReceipt::PendingFile(_))))
    }

    /// 松手后立即保存可能先于新实例就绪。仅把已入栈且确实落盘的那笔回执移到新基线，
    /// 选区和画面仍须经过原有的对象、节点、姿态和实例核验。
    pub(in crate::authoring) fn rebase_scene_commit(&mut self, saved: &SourceGlbEdits, current: &SourceGlbEdits) {
        let Some(EditTarget::Native(target)) = &mut self.target else { return; };
        if let Some(PendingCommit { receipt: CommitReceipt::Scene { request: None, expected }, .. }) = &mut target.pending_commit
            && expected.same_working_copy(saved)
        {
            expected.clone_from(current);
        }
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
                editor.status = message.into();
                self.finish_confirmation(state, world, editor);
            }
            Err(reason) => {
                // 场景事务的拒收在发回执时已经登记，宿主可能已读走。再次轮询不能让同一次失败复活。
                let mut reported = false;
                if let Some(EditTarget::Native(target)) = &mut state.target
                    && let Some(pending) = target.pending_commit.take() {
                    reported = matches!(&pending.receipt, CommitReceipt::Scene { request: Some(_), .. });
                    world.retire(pending);
                }
                world.restore(state);
                // 原场景的保存已在输入阶段收进本次确认，失败时随队列丢弃。迟到失败不能取消新场景的操作。
                if state.file_binding().is_some() || state.owns_scene_command(editor) {
                    if let Some(tabs) = self.scene_tabs.as_mut() { tabs.cancel_mesh_tab(); }
                    if !reported && let Some(editing) = &mut self.editing { editing.record_mesh_failure(&reason); }
                    crate::ui::scene_source_glb::preserve_confirmed_failure(editor, &reason);
                }
            }
        }
        // 拒收或空操作立即恢复原件。成功时显示持续到同一历史回执的网格接手。
        if !matches!(&state.target, Some(EditTarget::Native(target)) if target.pending_commit.is_some()) {
            state.retire_overlay(world);
        }
        state.after_confirmation = default();
    }

    /// 无变化、边界直接采用、文件或场景历史异步采用，都只在成功后交还原命令一次。
    pub(super) fn finish_confirmation(&mut self, state: &mut MeshEditState, world: &mut EditWorld,
        editor: &mut SceneEditorState) {
        let next = state.after_confirmation.take().unwrap_or_default();
        if next.save && let Some(binding) = state.file_binding() {
            // 在退出网格前冻结已采用的文档。由原文档接收方复核标签和文件状态，统一执行命令。
            if let (Some(commands), Some(animation)) = (&mut self.commands, self.animation.as_deref())
                && let Some(session) = animation.current().filter(|session| state.owns_file_document(session)) {
                commands.write(RequestDocumentCommand::after_mesh(binding, animation.source_revision(), session));
            } else {
                editor.status = "原 GLB 修改已保留，文件会话已变化，未执行保存".into();
            }
        } else if next.save && state.owns_scene_command(editor) {
            editor.save_requested = true;
        }
        if next.close && !editor.close_requested { editor.toggle_close_request(); }
        if next.leave || editor.close_requested { exit(state, world); }
    }

    fn poll_commit(&mut self, state: &mut MeshEditState, world: &mut EditWorld,
        session: &mut EditorAuthoringSession, editor: &mut SceneEditorState) -> Result<Option<&'static str>, String> {
        if state.jobs.waiting() == Some(JobKind::Commit) {
            // 切换标签可能触发另一文档读取，上一任务归还文件工作槽后再移交同一份候选。
            if state.file_binding().is_some() && self.animation.as_deref()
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
                            if let Some(pending) = target.pending_commit.take() { world.retire(pending); }
                            return Ok(Some("网格未变化"));
                        }
                        *request = None;
                        let draft = session.draft.as_ref().ok_or("原场景已关闭")?;
                        draft.source_glb_edits.verify_current(expected)?;
                    }
                }
                CommitReceipt::PendingFile(after) => {
                    let animation = self.animation.as_deref().ok_or("GLB 文件工作区不可用")?;
                    // 历史采用后原工作槽还会异步释放旧文档。等它归还再把保存交给同一槽。
                    if animation.work.as_ref().is_some_and(|work| work.path == after.source_path()) {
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
        // 交给历史之后 Esc 不能再撤回，及时替换修改器的可取消提示。
        editor.status = "正在提交网格修改，等待原文档确认".into();
        Ok(())
    }

    pub(super) fn confirm_movement(&mut self, state: &mut MeshEditState, world: &mut EditWorld,
        session: &mut EditorAuthoringSession, editor: &mut SceneEditorState,
        movement: &mut ElementMove, mesh: &Arc<WorldMesh>, after: Option<Arc<AnimationDocument>>) -> Result<bool, String> {
        if movement.preview.change.is_none() { return Ok(false); }
        // 空气墙保存在边界文档，不经过 GLB 的实例换代。
        if let Some(EditTarget::Scene(target)) = &mut state.target && target.boundary().is_some() {
            let record = movement.preview.scene()?;
            if !world.commit(target, record, session, editor)? { return Ok(false); }
            target.record = record.clone();
            target.source = movement.preview.boundary.take();
            if let Some(path) = session.draft.as_ref().and_then(|draft| draft.boundaries.as_ref())
                .and_then(|doc| doc.paths.get(target.index)) {
                target.binding = SceneBinding::Boundary(Arc::new(path.clone()));
            }
            target.author_revision = session.revision;
            if let Some((kind, selected)) = movement.result_selection.take() {
                state.kind = kind;
                state.selected = selected;
            }
            if let Some(mesh) = movement.visual_mesh.take() {
                state.pivot = SelectionGeometry::from_transform(&mesh, state.kind, &movement.gesture, movement.visual_origin);
                if let Some(previous) = state.world_mesh.replace(mesh) { world.retire(previous); }
            }
            return Ok(true);
        }
        let transfer = movement.result_selection.clone()
            .map(|(kind, selected)| SelectionTransfer::Elements(kind, selected))
            .unwrap_or_else(|| SelectionTransfer::Reload(mesh.clone(), state.kind, state.selected.clone()));
        let after = after.ok_or("当前显示的网格候选已失效")?;
        let documents = self.documents.as_deref().ok_or("文件工作区不可用")?;
        state.queue_document_edit(session, documents, MeshCommitKind::Geometry, transfer, move |_, _, _| Ok(Some(after)))?;
        // 候选已经显示，松手会释放整个拖动事务。沿用相同 Arc，让标记缓存也沿用这次落点。
        state.confirmed_overlay = movement.visual_mesh.take().map(|mesh| ConfirmedOverlay {
            mesh, selection: movement.result_selection.take(),
            origin: movement.display_origin(),
        });
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        authoring::{EditorCommand, mesh_edit::tests as mesh},
        standalone::{RunSavedProject, StandaloneEditorMode, publish_saved_play, saved_play_blocker},
        ui::asset_preview::{AnimationEditorState, AssetPreviewState, AssetPreviewWorkspace, DocumentState},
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

    fn install_standalone(app: &mut App, preview: bool) {
        app.init_resource::<feathrise_editor_ui::ActiveNumericInput>()
            .init_resource::<crate::authoring::WaterNetworkEditState>()
            .init_resource::<feathrise_scene_core::input::InputGateState>()
            .init_resource::<StandaloneEditorMode>()
            .insert_resource(feathrise_editor_core::ProjectLaunchSettings { preview, ..default() })
            .add_message::<RunSavedProject>();
    }

    #[test]
    fn standalone_f12_keeps_the_same_route_in_object_and_mesh_mode() {
        for editing in [false, true] {
            for preview in [false, true] {
                let (mut app, _, node) = mesh::app();
                install_standalone(&mut app, preview);
                app.add_systems(Update, (crate::ui::systems::toggle_scene_editor, publish_saved_play)
                    .chain().after(crate::viewport::placement_move::handle_placement_move));
                if editing { mesh::enter(&mut app, node); }
                fixture::step(&mut app, node, Vec2::ZERO);
                assert_eq!(app.world().resource::<MeshEditState>().active(), editing);
                app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::F12);
                fixture::step(&mut app, node, Vec2::ZERO);
                let editor = app.world().resource::<SceneEditorState>();
                assert!(editor.open && !editor.close_requested && !editor.save_requested);
                assert_eq!(app.world().resource::<MeshEditState>().active(), editing);
                assert_eq!(app.world().resource::<Messages<RunSavedProject>>().len(), usize::from(!preview));
            }
        }
    }

    #[test]
    fn project_preview_carries_confirmed_mesh_bytes_and_waits_for_source_history() {
        use crate::standalone::embedded_snapshot::*;
        use feathrise_scene_content::{SCENE_SCHEMA_VERSION, embedded_snapshot::SceneSnapshot};
        let (mut app, _, node) = mesh::app();
        {
            // 保留真实的内置网格及原始 GLB，仅为内存快照补上夹具场景的有效地形配置。
            let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
            let draft = session.draft.as_mut().unwrap();
            let height = crate::authoring::test_heightfield_draft(Arc::new(vec![2; 121]));
            assert_eq!(draft.scene_id, height.scene_id);
            draft.manifest = height.manifest;
            draft.portals.schema_version = SCENE_SCHEMA_VERSION;
        }
        app.add_plugins(SnapshotCapturePlugin);
        app.world_mut().resource_mut::<EmbeddedSnapshotState>().enabled = true;
        mesh::enter(&mut app, node);
        let path = app.world().resource::<EditorAuthoringSession>().draft.as_ref().unwrap().placements_path();
        let disk = app.world().resource::<DocumentState>().asset_root().join(&path);
        let original = std::fs::read(&disk).unwrap();
        let mut previous = None;
        for round in 1..=2 {
            if round == 2 { mesh::run_mesh_action(&mut app, node, MeshEditAction::SelectAll); }
            let cursor = confirm_translation(&mut app, node);
            let deadline = Instant::now() + Duration::from_secs(5);
            if round == 2 {
                while !app.world().resource::<EditorAuthoringSession>().source_glb_busy {
                    fixture::step(&mut app, node, cursor);
                    assert!(Instant::now() < deadline, "未进入来源事务");
                }
                assert!(!app.world().resource::<MeshEditState>().moving());
                assert!(!ready_is_current(app.world()) && waiting_reason(app.world()).is_some());
            }
            mesh::step_until_ready(&mut app, node, cursor);
            while !ready_is_current(app.world()) {
                let state = app.world().resource::<EmbeddedSnapshotState>();
                assert!(Instant::now() < deadline && state.error.is_none(), "{:?} {:?}", state.error, waiting_reason(app.world()));
                fixture::step(&mut app, node, cursor);
                std::thread::yield_now();
            }
            let session = app.world().resource::<EditorAuthoringSession>();
            assert_eq!(session.undo.len(), round);
            let draft = session.draft.as_ref().unwrap();
            let version = draft.source_glb_edits.version(&path).unwrap();
            let ready = app.world().resource::<EmbeddedSnapshotState>().ready.as_ref().unwrap();
            let snapshot: SceneSnapshot = serde_json::from_slice(&ready.bytes).unwrap();
            assert_eq!(snapshot.placements.placements[0].asset_path, path);
            let bytes = &snapshot.asset_overrides[&path];
            assert_eq!(*bytes, version.encoded_bytes().unwrap());
            assert_ne!(previous.as_ref(), Some(bytes));
            previous = Some(bytes.clone());
            assert_eq!(std::fs::read(&disk).unwrap(), original);
        }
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

    fn start_first_change(app: &mut App, node: Entity, action: MeshEditAction) {
        if action == MeshEditAction::Move {
            confirm_translation(app, node);
        } else {
            for action in [MeshEditAction::Surface(MeshSurfaceAction::Toggle), MeshEditAction::SelectAll, action] {
                app.world_mut().resource_mut::<MeshEditState>().request = Some(action);
                fixture::step(app, node, Vec2::ZERO);
            }
        }
        assert!(app.world().resource::<MeshEditState>().committing_scene(),
            "{}", app.world().resource::<SceneEditorState>().status);
        assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
    }

    fn wait_for_confirmation(app: &mut App, node: Entity) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.world().resource::<MeshEditState>().confirming() {
            assert!(Instant::now() < deadline, "{}", app.world().resource::<SceneEditorState>().status);
            fixture::step(app, node, Vec2::ZERO);
            std::thread::yield_now();
        }
    }

    #[test]
    fn only_the_saved_working_copy_can_rebase_the_pending_mesh_receipt() {
        let (mut app, _, node) = mesh::app();
        mesh::enter(&mut app, node);
        start_first_change(&mut app, node, MeshEditAction::Move);
        wait_for_confirmation(&mut app, node);
        let session = app.world().resource::<EditorAuthoringSession>();
        let Some(EditorCommand::SourceGlbsChanged { before, after, .. }) = session.undo.last() else { panic!() };
        let (before, after) = (before.clone(), after.clone());
        let path = session.draft.as_ref().unwrap().placements_path();
        let next = after.rebase_scene(&path, "saved", None);
        let surface = Arc::downgrade(after.scene_version(&path).unwrap().surface.as_ref().unwrap());
        assert!(after.matches_preview_surface(&path, &surface));
        assert!(next.matches_preview_surface(&path, &surface), "先保存不能打断已开始构建的同一份手势");
        assert!(!before.rebase_scene(&path, "saved", None).matches_preview_surface(&path, &surface),
            "路径和保存摘要相同也不能授权另一份画面");
        let mut state = app.world_mut().resource_mut::<MeshEditState>();
        let expects = |state: &MeshEditState, edits: &SourceGlbEdits| {
            let Some(EditTarget::Native(target)) = &state.target else { panic!() };
            matches!(&target.pending_commit, Some(PendingCommit {
                receipt: CommitReceipt::Scene { request: None, expected }, ..
            }) if expected.same_working_copy(edits))
        };
        state.rebase_scene_commit(&before, &next);
        assert!(expects(&state, &after), "过期保存不能接管下一笔确认");
        state.rebase_scene_commit(&after, &next);
        assert!(expects(&state, &next));
    }

    #[test]
    fn failed_confirmation_does_not_cancel_the_next_scenes_save_or_close() {
        let (mut app, _, node) = mesh::app();
        mesh::enter(&mut app, node);
        start_first_change(&mut app, node, MeshEditAction::Move);
        app.world_mut().resource_mut::<EditorAuthoringSession>().revision += 1;
        let mut editor = app.world_mut().resource_mut::<SceneEditorState>();
        editor.selected_scene_id = Some(feathrise_scene_content::SceneId::parse("OTHER").unwrap());
        editor.toggle_close_request();
        editor.save_requested = true;
        wait_for_confirmation(&mut app, node);
        let editor = app.world().resource::<SceneEditorState>();
        assert!(editor.save_requested && editor.close_requested, "{}", editor.status);
        assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
    }

    fn click_action(world: &mut World, action: crate::types::EditorAction, disabled: bool) {
        use bevy::ecs::system::RunSystemOnce;
        use crate::{components::SceneEditorActionButton,
            ui::actions::{handle_editor_action_buttons, sync_editor_action_button_styles}};
        use feathrise_editor_ui::{EditorButtonClick, UiInteraction};
        let button = world.spawn((SceneEditorActionButton(action), UiInteraction::Pressed,
            BackgroundColor::default(), EditorButtonClick::triggered(), bevy::ui::InteractionDisabled)).id();
        world.run_system_once(sync_editor_action_button_styles).unwrap();
        assert_eq!(world.get::<bevy::ui::InteractionDisabled>(button).is_some(), disabled);
        world.run_system_once(handle_editor_action_buttons).unwrap();
        world.entity_mut(button).insert(EditorButtonClick::default());
    }

    fn request_play_during_save(app: &mut App, shortcut: bool) {
        use bevy::ecs::system::RunSystemOnce;
        install_standalone(app, false);
        let world = app.world_mut();
        assert!(world.resource::<MeshEditState>().save_deferred());
        if shortcut {
            world.run_system_once(crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard).unwrap();
            assert!(world.resource::<crate::resources::SceneEditorNumericScrubMouseGuard>().blocked());
            world.resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::F12);
            world.run_system_once(crate::ui::systems::toggle_scene_editor).unwrap();
            world.resource_mut::<ButtonInput<KeyCode>>().reset_all();
        } else {
            click_action(world, crate::types::EditorAction::Close, false);
        }
        assert!(world.resource::<StandaloneEditorMode>().pending_launch_revision().is_some(),
            "未登记启动请求：{}", world.resource::<SceneEditorState>().status);
    }

    fn assert_play_waits_for_save(world: &mut World) {
        use bevy::ecs::system::RunSystemOnce;
        world.run_system_once(publish_saved_play).unwrap();
        assert!(world.resource::<StandaloneEditorMode>().pending_launch_revision().is_some(),
            "未等待保存：{}", world.resource::<SceneEditorState>().status);
        assert!(world.resource::<Messages<RunSavedProject>>().is_empty());
        assert!(saved_play_blocker(world).is_some());
    }

    fn request_standalone_play(world: &mut World) {
        use bevy::ecs::system::RunSystemOnce;
        world.run_system_once(|mut request: crate::standalone::StandalonePlayRequest, mut editor: ResMut<SceneEditorState>| {
            assert!(request.request(&mut editor));
        }).unwrap();
    }

    #[test]
    fn mesh_failure_cancels_pending_preview_without_blocking_retry_or_consuming_close() {
        use bevy::ecs::system::RunSystemOnce;
        use crate::standalone::{embedded_play_blocker, project_close_snapshot, take_scene_source_close_failure};
        use crate::ui::scene_source_glb::confirmed_failure;

        let (mut app, _, node) = mesh::app();
        install_standalone(&mut app, true);
        mesh::enter(&mut app, node);
        start_first_change(&mut app, node, MeshEditAction::Move);
        request_standalone_play(app.world_mut());
        app.world_mut().resource_mut::<EditorAuthoringSession>().revision += 1;
        wait_for_confirmation(&mut app, node);
        let reason = confirmed_failure(app.world()).expect("真实旧修订应拒收").to_owned();
        app.world_mut().run_system_once(publish_saved_play).unwrap();
        assert!(app.world().resource::<Messages<RunSavedProject>>().is_empty());
        assert!(app.world().resource::<StandaloneEditorMode>().pending_launch_revision().is_none());

        fixture::step(&mut app, node, Vec2::ZERO);
        if app.world().resource::<MeshEditState>().active() {
            mesh::run_mesh_action(&mut app, node, MeshEditAction::Toggle);
        }
        assert!(!app.world().resource::<MeshEditState>().active());
        for _ in 0..2 {
            assert!(!embedded_play_blocker(app.world()).is_some_and(|message| message.contains(&reason)));
        }
        request_standalone_play(app.world_mut());
        app.world_mut().run_system_once(publish_saved_play).unwrap();
        assert_eq!(app.world().resource::<Messages<RunSavedProject>>().len(), 1);

        // 再发一笔真实成功的表面修改，也不能替之前等待的工程关闭签收失败。
        fixture::step(&mut app, node, Vec2::ZERO); // 归还退出网格时捕获的释放帧，再按 Tab。
        mesh::enter(&mut app, node);
        start_first_change(&mut app, node, MeshEditAction::Surface(MeshSurfaceAction::NewMaterial));
        wait_for_confirmation(&mut app, node);
        assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 1);
        assert!(project_close_snapshot(app.world()).blocked.is_some_and(|message| message.contains(&reason)));
        assert_eq!(take_scene_source_close_failure(app.world_mut()), Some(reason));
        assert!(take_scene_source_close_failure(app.world_mut()).is_none());
    }

    #[test]
    fn launch_waits_across_deferred_scene_save_and_cancels_on_rejected_confirmation() {
        use bevy::ecs::system::RunSystemOnce;
        for stale in [false, true] {
            let (mut app, _, node) = mesh::app();
            mesh::enter(&mut app, node);
            start_first_change(&mut app, node, MeshEditAction::Move);
            crate::ui::action_availability::install_test_commands(&mut app);
            app.insert_resource(feathrise_editor_core::EditorHostOverlay { active: false });
            click_action(app.world_mut(), crate::types::EditorAction::Save, false);
            request_play_during_save(&mut app, stale);
            assert_play_waits_for_save(app.world_mut());
            if stale { app.world_mut().resource_mut::<EditorAuthoringSession>().revision += 1; }
            wait_for_confirmation(&mut app, node);
            let world = app.world_mut();
            world.run_system_once(publish_saved_play).unwrap();
            assert_eq!(world.resource::<SceneEditorState>().save_requested, !stale);
            assert_eq!(world.resource::<StandaloneEditorMode>().pending_launch_revision().is_some(), !stale);
            assert!(world.resource::<Messages<RunSavedProject>>().is_empty());
        }
    }

    #[test]
    fn first_geometry_and_material_save_wait_for_conversion_from_button_or_shortcut() {
        use crate::types::EditorAction;
        for action in [MeshEditAction::Move, MeshEditAction::Surface(MeshSurfaceAction::NewMaterial)] {
            for (button, overlay) in [(false, false), (true, false), (false, true), (true, true)] {
                let (mut app, _, node) = mesh::app();
                mesh::enter(&mut app, node);
                start_first_change(&mut app, node, action);
                crate::ui::action_availability::install_test_commands(&mut app);
                app.insert_resource(feathrise_editor_core::EditorHostOverlay { active: overlay });
                if button {
                    // 首笔尚无脏位，按生产顺序核对按钮样式和分派，不能先把保存传给旧版场景。
                    let world = app.world_mut();
                    click_action(world, EditorAction::Save, overlay);
                    assert_eq!(world.resource::<MeshEditState>().after_confirmation.as_ref().is_some_and(|next| next.save), !overlay);
                    assert!(!world.resource::<SceneEditorState>().save_requested);
                } else {
                    let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
                    keys.reset_all();
                    keys.press(KeyCode::ControlLeft);
                    keys.press(KeyCode::KeyS);
                }
                wait_for_confirmation(&mut app, node);
                let editor = app.world().resource::<SceneEditorState>();
                assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 1, "{}", editor.status);
                assert_eq!(editor.save_requested, !overlay, "按钮 {button}，宿主模态 {overlay}，{}", editor.status);
                assert!(app.world().resource::<MeshEditState>().after_confirmation.is_none());
            }
        }
    }

    #[test]
    fn scene_tab_close_awaits_second_source_receipt_and_uses_new_revision() {
        use bevy::ecs::system::RunSystemOnce;
        use crate::ui::scene_documents::{
            SceneDocumentButton, SceneDocuments, finish_scene_document_close, handle_scene_document_buttons,
        };
        use feathrise_editor_ui::EditorButtonClick;

        for stale in [false, true] {
            let (mut app, _, node) = mesh::app();
            mesh::enter(&mut app, node);
            // 首笔转换生成场景 GLB。第二笔离开网格计算槽后，还要等来源事务入栈。
            let cursor = confirm_translation(&mut app, node);
            mesh::step_until_ready(&mut app, node, cursor);
            mesh::run_mesh_action(&mut app, node, MeshEditAction::SelectAll);
            let cursor = confirm_translation(&mut app, node);
            let deadline = Instant::now() + Duration::from_secs(5);
            while !app.world().resource::<EditorAuthoringSession>().source_glb_busy {
                fixture::step(&mut app, node, cursor);
                assert!(Instant::now() < deadline, "未进入来源事务");
            }
            let state = app.world().resource::<MeshEditState>();
            assert!(state.committing_scene() && !state.moving());
            app.init_resource::<SceneDocuments>()
                .init_resource::<crate::authoring::GlobalEnvironmentAuthoringState>()
                .init_resource::<NextState<feathrise_scene_core::state::ScenePhase>>();
            let world = app.world_mut();
            let map = world.resource::<SceneEditorState>().selected_scene_id.clone().unwrap();
            let revision = world.resource::<EditorAuthoringSession>().revision;
            world.resource_mut::<SceneDocuments>().upsert(map.clone(), "场景".into(), true);
            let close = world.spawn((SceneDocumentButton::Close(map.clone()), EditorButtonClick::triggered())).id();
            world.run_system_once(handle_scene_document_buttons).unwrap();
            assert_eq!(world.resource::<SceneDocuments>().close_requested.as_ref(), Some(&map));
            world.run_system_once(finish_scene_document_close).unwrap();
            assert!(world.resource::<SceneDocuments>().contains(&map));
            assert!(world.resource::<SceneEditorState>().scene_switch_confirmation.is_none());
            let failures = crate::standalone::mesh_failure_revision(world);
            if stale { world.resource_mut::<EditorAuthoringSession>().revision += 1; }
            wait_for_confirmation(&mut app, node);
            let world = app.world_mut();
            assert_eq!(crate::standalone::mesh_failure_revision(world), failures + u64::from(stale),
                "发送和接收同一失败回执只能记一次");
            world.run_system_once(finish_scene_document_close).unwrap();
            if stale {
                // 拒收只撤掉这次点击；旧错误仍可提示，但不能吞掉再次点击。
                assert!(world.resource::<SceneDocuments>().close_requested.is_none());
                assert!(world.resource::<SceneEditorState>().scene_switch_confirmation.is_none());
                world.entity_mut(close).insert(EditorButtonClick::triggered());
                world.run_system_once(handle_scene_document_buttons).unwrap();
                world.run_system_once(finish_scene_document_close).unwrap();
            }
            let session = world.resource::<EditorAuthoringSession>();
            assert_eq!(session.undo.len(), if stale { 1 } else { 2 });
            let request = world.resource::<SceneEditorState>().scene_switch_confirmation.as_ref().unwrap();
            assert!(request.source_revision > revision);
            assert_eq!(request.source_revision, session.revision);
        }
    }

    fn file_commands_app() -> (App, Entity, Arc<AnimationDocument>) {
        use feathrise_editor_animation_model::{
            data::{GlbStructure, tests::skin_partition_fixture},
            host::{AnimationHost, AnimationProjectIdentity},
            media::{AssetPreviewContent, AssetPreviewModelSession, AssetPreviewPhase, ExpandedAssetPreview},
            resources::Session,
        };
        use feathrise_editor_core::{PresetWorkspaceState, PresetWorkspaceTab};

        let (mut app, root, node) = mesh::app();
        crate::ui::action_availability::install_test_commands(&mut app);
        crate::ui::asset_preview::documents::install_document_commands(&mut app);
        let world = app.world_mut();
        let path = "fixture.glb";
        let fixture = world.resource::<DocumentState>().asset_root().join(path);
        let mut glb = GlbStructure::from_bytes(&skin_partition_fixture::original()).unwrap();
        glb.prepare_unskinned_preview(0).unwrap();
        std::fs::write(&fixture, glb.encode().unwrap()).unwrap();
        let session = Session::new(AnimationDocument::load(&fixture).unwrap());
        // 加载器会规范化路径，工作台和树绑定必须用同一个实际工程根。
        let source = session.document.source_path().to_owned();
        let directory = source.parent().unwrap().to_owned();
        assert!(!session.dirty());
        let before = session.document.clone();
        world.resource_mut::<MeshEditState>().set_model_target_for_test(before.clone(), root, 0, node, Mat4::IDENTITY);
        let mut animation = AnimationEditorState::default();
        animation.active = Some(source.clone());
        animation.model_generation = Some((source.clone(), 1));
        animation.sessions.insert(source, session);
        world.insert_resource(animation);
        world.resource_mut::<DocumentState>().set_asset_root_for_tests(directory.clone());
        world.insert_resource(AnimationHost { asset_root: directory.clone(), open: true, geometry_owns_viewport: true,
            project_identity: Some(AnimationProjectIdentity { asset_root: directory, context: Some(1) }),
            tab: PresetWorkspaceTab::AssetPreview, ..default() });
        world.resource_mut::<PresetWorkspaceState>().active_tab = PresetWorkspaceTab::AssetPreview;
        world.insert_resource(AssetPreviewWorkspace { central_active: true, expanded: Some(ExpandedAssetPreview {
            id: 1, path: path.into(), return_tab: PresetWorkspaceTab::Scene, view: default(),
            image: default(), framed: false, target: default(), audio_position: 0.,
        }), ..default() });
        let mut preview = world.resource_mut::<AssetPreviewState>();
        preview.selected_path = Some(path.into());
        preview.selected_tab = Some(1);
        preview.content = AssetPreviewContent::Model { handle: default(), root, phase: AssetPreviewPhase::Ready };
        preview.model = Some(AssetPreviewModelSession::new(1, default()));
        (app, node, before)
    }

    fn request_file_save(world: &mut World) {
        use bevy::ecs::system::RunSystemOnce;
        let mut keys = world.resource_mut::<ButtonInput<KeyCode>>();
        keys.reset_all();
        keys.press(KeyCode::ControlLeft);
        keys.press(KeyCode::KeyS);
        world.run_system_once(crate::ui::actions::handle_editor_shortcuts).unwrap();
        world.resource_mut::<ButtonInput<KeyCode>>().reset_all();
        assert!(world.resource::<AnimationEditorState>().pending.is_none());
        assert!(!world.resource::<SceneEditorState>().save_requested);
    }

    #[test]
    fn pending_file_save_belongs_to_the_original_clean_tab_and_document() {
        let (mut app, node, _) = file_commands_app();
        let world = app.world_mut();
        world.resource_mut::<MeshEditState>().jobs.submit(JobKind::Commit, |_| Ok(Prepared::Commit(None)));
        for tab in [2, 1] {
            world.resource_mut::<AssetPreviewWorkspace>().expanded.as_mut().unwrap().id = tab;
            world.resource_mut::<AssetPreviewState>().selected_tab = Some(tab);
            request_file_save(world);
            let mesh = world.resource::<MeshEditState>();
            assert_eq!(mesh.after_confirmation.as_ref().is_some_and(|next| next.save), tab == 1);
        }
        // 候选无实际变化时，确认结束也不能写入干净的 GLB。
        wait_for_confirmation(&mut app, node);
        assert!(app.world().resource::<AnimationEditorState>().pending.is_none());
        assert!(app.world().resource::<MeshEditState>().after_confirmation.is_none());
        assert!(!app.world().resource::<SceneEditorState>().save_requested);
    }

    fn queue_file_material_save() -> (App, Entity, Arc<AnimationDocument>) {
        use feathrise_editor_animation_model::data::MeshSurfaceEdit;
        let (mut app, node, before) = file_commands_app();
        let original = before.clone();
        app.world_mut().resource_mut::<MeshEditState>().jobs.submit(JobKind::Commit, move |_| {
            let after = original.edit_surface_if_changed(0, |draft| draft.edit_mesh_surface(0, 0, &[(0, 0)],
                MeshSurfaceEdit::Create { color: [1., 0., 0., 1.], image: None }))?.unwrap();
            Ok(Prepared::Commit(Some((DocumentCommit::File { after: Arc::new(after), kind: MeshCommitKind::Surface },
                SelectionTransfer::Elements(MeshElementKind::Face, default())))))
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        // 先让网格候选交到真实文件槽。在文件驱动采用它之前按保存，不能提前写入原文档。
        while !app.world().resource::<MeshEditState>().awaiting_file_history() {
            assert!(Instant::now() < deadline, "{}", app.world().resource::<SceneEditorState>().status);
            fixture::step(&mut app, node, Vec2::ZERO);
            std::thread::yield_now();
        }
        assert!(app.world().resource::<AnimationEditorState>().busy());
        assert!(app.world().resource::<SceneEditorState>().status.contains("正在提交"));
        request_file_save(app.world_mut());
        (app, node, before)
    }

    fn install_file_drive(app: &mut App) {
        feathrise_editor_animation::test_support::install_document_drive(app);
        // 生产驱动属于 Tasks，实际按钮和鼠标收口均在它之前，宿主发布在它之后。
        app.configure_sets(Update, feathrise_editor_animation_model::assembly::AnimationSystems::Drive
            .after(crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard));
    }

    fn wait_for_file_drive(app: &mut App, node: Entity, waiting: impl Fn(&World) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while waiting(app.world()) {
            assert!(Instant::now() < deadline, "{}", app.world().resource::<AnimationEditorState>().status);
            fixture::step(app, node, Vec2::ZERO);
            std::thread::yield_now();
        }
    }

    fn deferred_file_play(conflict: bool, during_write: bool) -> (App, Entity) {
        use bevy::ecs::system::RunSystemOnce;
        let (mut app, node, before) = queue_file_material_save();
        if during_write {
            install_standalone(&mut app, false);
            app.add_systems(Update, crate::ui::systems::toggle_scene_editor
                .after(crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard)
                .before(feathrise_editor_animation_model::assembly::AnimationSystems::Drive));
        } else {
            request_play_during_save(&mut app, false);
            assert_play_waits_for_save(app.world_mut());
        }
        // 确认和保存分属不同任务。原文件在预约后被外部替换时，不能把旧盘或已失败的保存交给试玩。
        if conflict { std::fs::write(before.source_path(), b"external replacement").unwrap(); }
        install_file_drive(&mut app);
        let mut accepted = true;
        if during_write {
            use crate::resources::SceneEditorNumericScrubMouseGuard;
            // 交接之后到达的点击仍须遵守上一帧的静默门，不能穿透或伪造启动成功。
            wait_for_file_drive(&mut app, node, |world| world.resource::<AnimationEditorState>().saving_source().is_none());
            let world = app.world_mut();
            let mesh = world.resource::<MeshEditState>();
            let blocked = world.resource::<SceneEditorNumericScrubMouseGuard>().blocked() && !mesh.moving() && !mesh.confirming();
            click_action(world, crate::types::EditorAction::Close, false);
            assert_eq!(world.resource::<StandaloneEditorMode>().pending_launch_revision().is_some(), !blocked,
                "写入中点击：{}", world.resource::<SceneEditorState>().status);
            if !blocked {
                assert_play_waits_for_save(world);
                click_action(world, crate::types::EditorAction::Close, false); // 再次点击只撤掉等待。
            }
            assert!(world.resource::<StandaloneEditorMode>().pending_launch_revision().is_none());
            assert!(world.resource::<Messages<RunSavedProject>>().is_empty());
            // 在下一帧真实输入阶段按 F12。即使写入在同帧 Tasks 结束，发布仍应等到原会话的成功回执。
            world.resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::F12);
            fixture::step(&mut app, node, Vec2::ZERO);
            let world = app.world_mut();
            accepted = world.resource::<StandaloneEditorMode>().pending_launch_revision().is_some();
            assert_eq!(accepted, !world.resource::<SceneEditorNumericScrubMouseGuard>().blocked(),
                "写入中 F12：{}", world.resource::<SceneEditorState>().status);
            assert!(world.resource::<Messages<RunSavedProject>>().is_empty());
            if accepted && world.resource::<AnimationEditorState>().saved_play_pending() { assert_play_waits_for_save(world); }
        }
        wait_for_file_drive(&mut app, node, |world| world.resource::<MeshEditState>().confirming()
            || world.resource::<AnimationEditorState>().busy());
        let editor = app.world().resource::<AnimationEditorState>();
        let session = editor.current().unwrap();
        assert_eq!(session.cursor, 1, "{}", editor.status);
        if conflict {
            assert!(session.dirty() && session.adopted_disk_save().is_none());
            assert_eq!(std::fs::read(before.source_path()).unwrap(), b"external replacement");
        } else {
            assert!(!session.dirty() && session.adopted_disk_save().is_some(), "{}", editor.status);
            let saved = AnimationDocument::load(before.source_path()).unwrap();
            assert_eq!(saved.material_count(), before.material_count() + 1);
        }
        app.world_mut().run_system_once(publish_saved_play).unwrap();
        assert!(app.world().resource::<StandaloneEditorMode>().pending_launch_revision().is_none());
        assert_eq!(app.world().resource::<Messages<RunSavedProject>>().len(), usize::from(accepted && !conflict));
        (app, node)
    }

    #[test]
    fn selection_export_without_a_source_save_does_not_await_source_receipt() {
        use bevy::ecs::system::RunSystemOnce;
        use feathrise_editor_animation_model::resources::{TaskResult, Work};
        let (mut app, _, before) = file_commands_app();
        install_standalone(&mut app, false);
        let world = app.world_mut();
        {
            let mut state = world.resource_mut::<AnimationEditorState>();
            assert!(state.current().unwrap().adopted_disk_save().is_none());
            assert!(state.pending_saved_document.is_none());
            let path = before.source_path().to_owned();
            state.composition_output = Some(path.with_file_name("selected.glb"));
            state.composition_ticket = Some(Arc::new(()));
            state.work = Some(Work {
                path, generation: Some(1),
                task: bevy::tasks::IoTaskPool::get().spawn(std::future::pending::<TaskResult>()),
            });
        }
        world.resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::F12);
        world.run_system_once(crate::ui::systems::toggle_scene_editor).unwrap();
        assert!(world.resource::<StandaloneEditorMode>().pending_launch_revision().is_some());
        world.run_system_once(publish_saved_play).unwrap();
        let messages = world.resource::<Messages<RunSavedProject>>().len();
        let still_waiting = world.resource::<StandaloneEditorMode>().pending_launch_revision().is_some();
        assert_eq!((messages, still_waiting), (1, false), "另存所选不能等待原件回执，{}",
            world.resource::<SceneEditorState>().status);
    }

    #[test]
    fn same_selection_export_failure_is_independent_of_a_past_original_save() {
        let results = [false, true].map(failed_export_launch_count);
        assert_eq!(results, [1, 1], "同样的另存失败，无旧回执和已有原件保存回执分别发出 {results:?} 条启动消息");
    }

    fn failed_export_launch_count(previous: bool) -> usize {
        use bevy::ecs::system::RunSystemOnce;
        use feathrise_editor_animation_model::resources::{TaskResult, Work};
        // 两组都无待写原件。仅第二组预先完成一次真实网格材质编辑和落盘，随后注入相同的另存失败。
        let (mut app, node) = if previous { deferred_file_play(false, false) } else {
            let (mut app, node, _) = file_commands_app();
            install_standalone(&mut app, false);
            install_file_drive(&mut app);
            (app, node)
        };
        let world = app.world_mut();
        world.resource_mut::<Messages<RunSavedProject>>().clear();
        let request_id = {
            let mut state = world.resource_mut::<AnimationEditorState>();
            let path = state.source().unwrap().to_owned();
            let source = state.current().unwrap();
            assert!(!source.dirty());
            let id = state.save_request_id;
            assert_eq!(source.adopted_disk_save().map(|s| s.0), previous.then_some(id));
            state.composition_output = Some(path.with_file_name("selection.glb"));
            state.composition_ticket = Some(Arc::new(()));
            state.selection_written = false;
            state.work = Some(Work {
                path, generation: Some(1),
                task: bevy::tasks::IoTaskPool::get().spawn(async {
                    TaskResult::Exported(Err("另存目标写入失败".into()))
                }),
            });
            id
        };
        request_standalone_play(world);
        world.run_system_once(publish_saved_play).unwrap();
        let launched = world.resource_mut::<Messages<RunSavedProject>>().drain().count();
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.world().resource::<AnimationEditorState>().composition_output.is_some() {
            assert!(Instant::now() < deadline);
            fixture::step(&mut app, node, Vec2::ZERO);
            std::thread::yield_now();
        }
        let state = app.world().resource::<AnimationEditorState>();
        assert_eq!(state.status, "另存目标写入失败");
        assert_eq!(state.save_request_id, request_id);
        assert!(!state.selection_written);
        app.world_mut().run_system_once(publish_saved_play).unwrap();
        launched + app.world().resource::<Messages<RunSavedProject>>().len()
    }

    #[test]
    fn parallel_file_save_cannot_authorize_launch_for_a_replaced_scene_session() {
        use bevy::ecs::system::RunSystemOnce;
        use crate::ui::scene_documents::SceneDocuments;
        use feathrise_scene_content::SceneId;

        for (preview, reopen) in [(false, false), (true, true)] {
            let (mut app, node, before) = queue_file_material_save();
            install_standalone(&mut app, preview);
            install_file_drive(&mut app);
            wait_for_file_drive(&mut app, node, |world| world.resource::<AnimationEditorState>().saving_source().is_none());
            let world = app.world_mut();
            let original = world.resource::<SceneEditorState>().selected_scene_id.clone().unwrap();
            world.init_resource::<SceneDocuments>();
            world.resource_mut::<SceneDocuments>().upsert(original.clone(), "原场景".into(), true);
            // 原标签此前已有保存，新会话从零开始。本次请求期间不注入任何成功回执。
            world.resource_mut::<EditorAuthoringSession>().successful_save_sequence = 7;
            world.resource_mut::<SceneEditorState>().save_requested = true;
            request_standalone_play(world);
            assert_play_waits_for_save(world);

            // 场景保存未成功，独立 GLB 还在写入。切换和同名重开均不能凭另一会话的序号放行。
            let next = if reopen { original.clone() } else { SceneId::parse("another-scene").unwrap() };
            let mut tabs = world.resource_mut::<SceneDocuments>();
            if reopen { tabs.end_session(&original).unwrap(); }
            tabs.upsert(next.clone(), "新会话".into(), false);
            let mut editor = world.resource_mut::<SceneEditorState>();
            editor.selected_scene_id = Some(next.clone());
            editor.save_requested = false;
            let mut draft = world.resource_mut::<EditorAuthoringSession>().draft.take().unwrap();
            draft.scene_id = next.clone();
            draft.manifest.id = next;
            world.insert_resource(EditorAuthoringSession { draft: Some(draft), ..default() });
            if !reopen {
                world.run_system_once(publish_saved_play).unwrap();
                assert!(world.resource::<StandaloneEditorMode>().pending_launch_revision().is_none());
            }
            wait_for_file_drive(&mut app, node, |world| world.resource::<AnimationEditorState>().busy());
            let saved = AnimationDocument::load(before.source_path()).unwrap();
            assert_eq!(saved.material_count(), before.material_count() + 1);
            app.world_mut().run_system_once(publish_saved_play).unwrap();
            assert!(app.world().resource::<StandaloneEditorMode>().pending_launch_revision().is_none());
            assert!(app.world().resource::<Messages<RunSavedProject>>().is_empty());
        }
    }

    #[test]
    fn file_save_during_history_adoption_persists_the_confirmed_material() {
        let _ = deferred_file_play(false, false);
    }

    #[test]
    fn launch_waits_for_the_original_glb_when_save_already_handed_off() {
        let _ = deferred_file_play(false, true);
        let _ = deferred_file_play(true, true);
    }

    #[test]
    fn failed_file_save_during_history_adoption_cancels_launch() {
        let _ = deferred_file_play(true, false);
    }

    #[test]
    fn first_commit_survives_immediate_tab_and_close_but_rejects_a_stale_revision() {
        use MeshSurfaceAction::NewMaterial;
        let material = MeshEditAction::Surface(NewMaterial);
        for (action, key, conflict) in [
            (MeshEditAction::Move, KeyCode::Tab, false),
            (MeshEditAction::Move, KeyCode::Tab, true),
            (material, KeyCode::Tab, false),
            (material, KeyCode::F12, false),
            (material, KeyCode::F12, true),
        ] {
            let (mut app, _, node) = mesh::app();
            mesh::enter(&mut app, node);
            let before = mesh::current(&app).clone();
            start_first_change(&mut app, node, action);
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
                assert!(app.world().resource::<MeshEditState>().confirmed_overlay.is_none(), "拒收不能保留候选线框");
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
