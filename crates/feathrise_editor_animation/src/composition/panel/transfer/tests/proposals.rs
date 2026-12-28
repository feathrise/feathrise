//! 通过正式粘贴预检、面板、拖放和单文档队列，验证同一提案的排他与释放。
use super::*;
use bevy::ecs::system::RunSystemOnce;
use crate::composition::tests::{ACTION, MODEL};
use feathrise_editor_animation_model::request::GlbContentDropTarget;
use feathrise_editor_core::{EditorTextInputGuard, retirement::AuthoringRetirement};

fn proposal(conflict: bool) -> (TemporaryDirectory, App, PathBuf, PathBuf) {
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
        panel.paste(&mut state, copied, true, false).unwrap();
    }
    app.insert_resource(panel).init_resource::<GlbTreeSelection>().init_resource::<GlbObjectMenu>()
        .add_message::<GlbObjectCommand>().init_resource::<GarmentClipboard>()
        .init_resource::<AuthoringRetirement>().add_systems(Update, (
            input.in_set(SceneEditorSystemSet::Input).before(crate::drive::drive),
            sync.after(crate::drive::drive),
        ));
    drag::install(&mut app);
    app.world_mut().spawn((import::ReviewName, EditableText::new("")));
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
    let entity = app.world_mut().spawn((Button::Import(action), EditorButtonClick::triggered())).id();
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
