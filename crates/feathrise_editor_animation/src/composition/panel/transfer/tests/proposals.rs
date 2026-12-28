//! 通过正式粘贴预检、面板、拖放和单文档队列，验证同一提案的排他与释放。
use super::*;
use bevy::ecs::system::RunSystemOnce;
use crate::composition::tests::{ACTION, MODEL};
use feathrise_editor_animation_model::request::GlbContentDropTarget;
use feathrise_editor_core::{EditorTextInputGuard, retirement::AuthoringRetirement};

fn prepared_actor(conflict: bool) -> (TemporaryDirectory, App, Copied, PathBuf) {
    let (dir, mut app, mut panel, weapon) = fixture();
    app.insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(std::time::Duration::from_millis(40)));
    let path = panel.path.clone().unwrap();
    let source = weapon.origin;
    fs::write(&path, MODEL).unwrap();
    fs::write(&source, ACTION).unwrap();
    let mut target = AnimationDocument::load(&path).unwrap();
    let motion = Session::new(AnimationDocument::load(&source).unwrap());
    let span = ContentSpan { kind: ContentKind::Animation, first: 0, last: 0 };
    if conflict {
        let edit = crate::composition::import(&target, &motion.document, &[span], false).unwrap();
        edit.apply(&mut target, true).unwrap();
        target = target.save_rebased(&path).unwrap();
    }
    let actor = Session::new(target);
    panel.shown = Some(actor.document.clone());
    panel.version = Some(AnimationDocumentVersion::capture(&actor));
    let origin = State { path: Some(source.clone()), root: panel.root.clone(), tab: Some(1),
        shown: Some(motion.document.clone()), version: Some(AnimationDocumentVersion::capture(&motion)), ..default() };
    let mut selection = GlbTreeSelection::default();
    selection.select(source.clone(), Some(ContentItem { kind: ContentKind::Animation, id: 0 }), false, false, false);
    let copied = origin.freeze(&selection).unwrap();
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        state.sessions.insert(path.clone(), actor);
        state.sessions.insert(source.clone(), motion);
    }
    app.insert_resource(panel).init_resource::<GlbTreeSelection>().init_resource::<GlbObjectMenu>()
        .add_message::<GlbObjectCommand>().init_resource::<GarmentClipboard>()
        .init_resource::<AuthoringRetirement>().add_systems(Update, (
            input.in_set(SceneEditorSystemSet::Input).before(crate::drive::drive),
            sync.after(crate::drive::drive),
        ));
    drag::install(&mut app);
    app.world_mut().spawn((import::ReviewName, EditableText::new("")));
    (dir, app, copied, path)
}

fn proposal(conflict: bool) -> (TemporaryDirectory, App, PathBuf, PathBuf) {
    let (dir, mut app, copied, path) = prepared_actor(conflict);
    let source = copied.origin.clone();
    app.world_mut().resource_scope(|world, mut state: Mut<AnimationEditorState>| {
        world.resource::<State>().paste(&mut state, copied, true, false).unwrap();
    });
    // 任务刚交回且面板还未收件的这一帧，其他入口也不得再抢占文档。
    wait_worker(&mut app);
    let state = app.world().resource::<AnimationEditorState>();
    assert!(state.ready_import.is_some() && state.busy(), "{}", state.status);
    assert!(app.world().resource::<State>().review.is_none());
    (dir, app, source, path)
}

fn wait_worker(app: &mut App) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while app.world().resource::<AnimationEditorState>().task_busy() {
        app.update();
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
}

fn click(app: &mut App, action: import::Action) {
    press(app, Button::Import(action));
}

fn press(app: &mut App, button: Button) {
    let entity = app.world_mut().spawn((button, EditorButtonClick::triggered())).id();
    app.update();
    app.world_mut().despawn(entity);
}

#[test]
fn ready_proposal_blocks_drag_tab_switch_and_edits_before_and_after_review_but_not_ime_escape() {
    let (_dir, mut app, _, target) = proposal(true);
    let world = app.world_mut();
    let hover = || RelativeCursorPosition { cursor_over: true, normalized: Some(Vec2::ZERO) };
    let item = ContentItem { kind: ContentKind::Node, id: 5 };
    world.spawn((GlbTreeRow { path: target.clone(), item }, hover(), InheritedVisibility::VISIBLE,
        ComputedNode { size: Vec2::splat(20.), ..default() }));
    let tab = world.spawn((GlbContentDropTarget("武器.glb".into(), 1), hover(),
        InheritedVisibility::VISIBLE, EditorButtonClick::default())).id();
    world.resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
    world.resource_mut::<State>().dependency_busy = true;
    world.resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape);
    world.insert_resource(EditorTextInputGuard { block_shortcuts: true });
    for _ in 0..2 {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        assert!(state.queue_new_clip(None).is_err());
        assert!(state.queue_structure_edit(&target, |_| Ok(())).is_err());
        assert!(state.pending.is_none() && state.work.is_none());
        app.update();
        assert!(!app.world().get::<EditorButtonClick>(tab).unwrap().is_clicked());
        let panel = app.world().resource::<State>();
        assert!(panel.drag.is_none() && panel.pending_drop.is_none() && panel.review.is_some());
        assert!(!panel.dependency_busy);
    }
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
    app.world_mut().resource_mut::<EditorTextInputGuard>().block_shortcuts = false;
    app.update();
    let state = app.world().resource::<AnimationEditorState>();
    assert!(!state.busy() && state.ready_import.is_none() && state.current().unwrap().history.is_empty());
    // 真正退回空闲后，同一行拖到其他标签可再次触发切签。
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().clear();
    let mut mouse = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
    mouse.clear();
    mouse.press(MouseButton::Left);
    app.update();
    assert!(app.world().get::<EditorButtonClick>(tab).unwrap().is_clicked());
}

#[test]
fn manual_binding_explains_unavailable_trial_without_starting_or_losing_the_proposal() {
    let (_dir, mut app, _, _) = proposal(true);
    app.update();
    app.world_mut().resource_mut::<AnimationEditorState>().current_mut().unwrap().model_path = Some("手动.glb".into());
    click(&mut app, import::Action::Play);
    let state = app.world().resource::<AnimationEditorState>();
    assert!(state.status.contains("解除手动模型绑定") && !state.task_busy(), "{}", state.status);
    assert!(state.ready_import.is_some() && state.composition_ticket.is_none());
    click(&mut app, import::Action::Cancel);
    assert!(!app.world().resource::<AnimationEditorState>().busy());
}

#[test]
fn proposal_cancel_only_revokes_its_own_preview_ticket_and_holds_work_until_return() {
    for other in [true, false] {
        let (_dir, mut app, _, _) = proposal(true);
        app.update();
        if !other {
            // 不轮询 drive，保证取消时工作槽尚在，不依赖后台线程的执行速度。
            let entity = app.world_mut().spawn((Button::Import(import::Action::Play), EditorButtonClick::triggered())).id();
            app.world_mut().run_system_once(input).unwrap();
            app.world_mut().despawn(entity);
        }
        let ticket = Arc::new(());
        if other { app.world_mut().resource_mut::<AnimationEditorState>().composition_ticket = Some(ticket.clone()); }
        app.world_mut().spawn((Button::Import(import::Action::Cancel), EditorButtonClick::triggered()));
        app.world_mut().run_system_once(input).unwrap();
        let state = app.world().resource::<AnimationEditorState>();
        assert!(state.ready_import.is_none() && state.current().unwrap().history.is_empty());
        if other {
            assert!(Arc::ptr_eq(state.composition_ticket.as_ref().unwrap(), &ticket));
        } else {
            assert!(state.composition_ticket.is_none() && state.work.is_some() && state.busy());
            run_until_idle(&mut app);
            assert!(app.world().resource::<AnimationEditorState>().mix.is_none());
        }
    }
}

#[test]
fn confirmed_real_proposal_rechecks_live_source_for_planning_preview_and_history() {
    for stage in ["preview", "commit", "unchanged"] {
        let (_dir, mut app, source, target) = proposal(true);
        app.update();
        let original = fs::read(&target).unwrap();
        if stage != "unchanged" { fs::write(&source, b"external change").unwrap(); }
        if stage == "preview" {
            click(&mut app, import::Action::Play);
            wait_worker(&mut app);
            let state = app.world().resource::<AnimationEditorState>();
            assert!(state.mix.is_none() && state.status.contains("外部修改"), "{}", state.status);
            click(&mut app, import::Action::Cancel);
        } else {
            click(&mut app, import::Action::Apply);
        }
        run_until_idle(&mut app);
        let state = app.world().resource::<AnimationEditorState>();
        let session = state.current().unwrap();
        let adopted = usize::from(stage == "unchanged");
        assert_eq!((session.history.len(), session.cursor, session.document.clips.len()),
            (adopted, adopted, 1 + adopted), "{}", state.status);
        if adopted == 1 {
            assert_eq!(session.document.clips[1].name, format!("{}_2", session.document.clips[0].name));
            assert!(session.import_action(&PendingAction::Undo));
        }
        assert_eq!(fs::read(target).unwrap(), original);
    }
}

#[test]
fn direct_paste_auto_applies_without_a_dialog_and_replacement_waits_for_published_pose() {
    let (_dir, mut app, source, target) = proposal(false);
    run_until_idle(&mut app);
    let state = app.world().resource::<AnimationEditorState>();
    assert_eq!(state.current().unwrap().cursor, 1, "{}", state.status);
    assert_eq!(fs::read(source).unwrap(), ACTION);
    assert_eq!(fs::read(target).unwrap(), MODEL);
    let (_dir, mut app, _, _) = proposal(true);
    app.update();
    click(&mut app, import::Action::Replace);
    click(&mut app, import::Action::Apply);
    wait_worker(&mut app);
    let state = app.world().resource::<AnimationEditorState>();
    assert!(state.mix_preview().is_some() && !state.playback_busy() && state.busy(), "{}", state.status);
    let time = state.position();
    app.update();
    assert_ne!(app.world().resource::<AnimationEditorState>().position(), time);
    click(&mut app, import::Action::Apply);
    let state = app.world().resource::<AnimationEditorState>();
    assert!(state.status.contains("试播画面就绪") && state.mix_preview().is_some(), "{}", state.status);
    assert_eq!(state.current().unwrap().cursor, 0);
    click(&mut app, import::Action::Cancel);
    run_until_idle(&mut app);
    assert!(app.world().resource::<AnimationEditorState>().current().unwrap().history.is_empty());
}

#[test]
fn import_then_local_rename_rechecks_the_committed_draft_and_keeps_its_history() {
    use crate::resources::LocalDocumentOutcome;

    let (_dir, mut app, _, path) = proposal(true);
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    let planned = state.ready_import.as_ref().unwrap().transfer.clone();
    let local = |state: &AnimationEditorState| {
        let mut target = TransferFile::capture(planned.target.tab, &path, state.current().unwrap());
        target.check_source = Some(|_, _| Err("预检来源被拒绝".into()));
        Arc::new(TransferWork {
            project: planned.project.clone(), target, model: planned.model, live_source: None, cancel: default(),
        })
    };
    // 跨文件预检已归还工作槽，面板尚未接收。单文档预检不能挤掉待确认的提案。
    let stale = local(&state);
    assert!(!state.task_busy());
    assert!(state.queue_rename_preview(stale.clone(), 0, |_, _| unreachable!()).is_err());
    assert!(state.local_edit.is_none() && state.work.is_none());
    app.update();
    click(&mut app, import::Action::Apply);
    run_until_idle(&mut app);

    // 导入改变了草稿身份。重选两条实际动作后，只有新文档能提交预检。
    let doc = &app.world().resource::<AnimationEditorState>().current().unwrap().document;
    let items = [0usize, 1].map(|i| ContentItem { kind: ContentKind::Animation, id: doc.clips[i].source_index });
    let mut selection = app.world_mut().resource_mut::<GlbTreeSelection>();
    selection.select(path.clone(), Some(items[0]), false, false, false);
    selection.select(path.clone(), Some(items[1]), true, false, false);
    let revision = selection.revision;
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    assert!(state.queue_rename_preview(stale, revision, |_, _| unreachable!()).is_err());
    let work = local(&state);
    state.queue_rename_preview(work.clone(), revision, move |doc, cancel| {
        doc.preview_content_renames(&items, |_, old| format!("新{old}"), cancel)
    }).unwrap();
    assert!(crate::drive::launch_save(&mut state, &path, Some(&work.project)).is_err());
    run_until_idle(&mut app);

    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    assert!(state.take_local_receipt(&planned).is_none());
    assert!(matches!(state.take_local_receipt(&work),
        Some(LocalDocumentOutcome::Rejected(reason)) if reason == "预检来源被拒绝"));
    let session = state.current().unwrap();
    assert_eq!((session.cursor, session.history.len(), session.document.clips.len()), (1, 1, 2));
    assert!(session.transfer_dirty());
}

#[test]
fn same_tab_adapt_opens_the_shared_rig_picker_and_cancel_keeps_the_original_clip() {
    let (_dir, mut app, _, path) = prepared_actor(true);
    // 外部动作已写入第一套角色。再加入一套独立的蒙皮和网格，确保必须选择目标骨架。
    let original = app.world().resource::<State>().shown.clone().unwrap();
    let items = [ContentItem { kind: ContentKind::Skin, id: 0 }, ContentItem { kind: ContentKind::Node, id: 5 }];
    let actor = original.edit_structure(|target| target.copy_selection_from(
        &original, &items, GlbParent::Scene(0), path.parent().unwrap(), &AtomicBool::new(false),
    )).unwrap().save_rebased(&path).unwrap();
    let disk = fs::read(&path).unwrap();
    let session = Session::new(actor);
    let doc = session.document.clone();
    app.world_mut().resource_mut::<AnimationEditorState>().sessions.insert(path.clone(), session);
    app.update();
    let mut selection = app.world_mut().resource_mut::<GlbTreeSelection>();
    let item = ContentItem { kind: ContentKind::Animation, id: doc.clips[0].source_index };
    selection.select(path.clone(), Some(item), false, false, false);
    selection.bind_primary(Some(Arc::downgrade(&doc)));
    press(&mut app, Button::Copy);
    press(&mut app, Button::Adapt);
    wait_worker(&mut app);
    app.update();
    let state = app.world().resource::<AnimationEditorState>();
    let proposal = state.ready_import.as_ref().unwrap_or_else(|| panic!("{}", state.status));
    assert!(state.busy() && proposal.plan.adapt && Arc::ptr_eq(&proposal.source, &doc));
    assert!(proposal.transfer.live_source.is_none() && proposal.transfer.target.version.matches(state.current().unwrap()));
    assert_eq!(proposal.plan.skins, [0, 1]);
    assert_eq!(proposal.plan.skin, None);
    assert_eq!(proposal.plan.rows[0].source, item.id);
    assert_eq!(import::button(app.world().resource::<State>(), state, import::Action::Rig(1)), (true, false));
    click(&mut app, import::Action::Rig(1));
    assert_eq!(app.world().resource::<AnimationEditorState>().ready_import.as_ref().unwrap().plan.skin, Some(1));
    click(&mut app, import::Action::Cancel);
    run_until_idle(&mut app);
    let state = app.world().resource::<AnimationEditorState>();
    let session = state.current().unwrap();
    assert!(state.ready_import.is_none() && session.history.is_empty() && Arc::ptr_eq(&session.document, &doc));
    assert_eq!(fs::read(path).unwrap(), disk);
}

#[test]
fn same_tab_rejects_models_live_drags_and_clipboards_from_a_reopened_draft() {
    let (_dir, mut app, mut panel, _) = fixture();
    let path = panel.path.clone().unwrap();
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    let reopen = |panel: &mut State, state: &mut AnimationEditorState| {
        let session = Session::new(AnimationDocument::load(&path).unwrap());
        panel.shown = Some(session.document.clone());
        panel.version = Some(AnimationDocumentVersion::capture(&session));
        state.sessions.insert(path.clone(), session);
    };
    fs::write(&path, weapons()).unwrap();
    reopen(&mut panel, &mut state);
    let mut selection = GlbTreeSelection::default();
    selection.select(path.clone(), Some(ContentItem { kind: ContentKind::Node, id: 0 }), false, false, false);
    let model = panel.freeze(&selection).unwrap();
    assert!(panel.paste(&mut state, model, false, false).is_err());
    selection.select(path.clone(), Some(ContentItem { kind: ContentKind::Animation, id: 0 }), false, false, false);
    let clip = panel.freeze(&selection).unwrap();
    assert!(panel.paste(&mut state, clip.clone(), true, true).is_err());

    // 路径、标签和编号未变。当前面板已换稿，不能用新版本认领剪贴板中的旧来源。
    reopen(&mut panel, &mut state);
    for adapt in [false, true] {
        assert!(panel.paste(&mut state, clip.clone(), false, adapt).is_err());
    }
    assert!(!state.busy() && state.transfer_work.is_none() && state.ready_import.is_none());
    assert!(state.current().unwrap().history.is_empty());
}
