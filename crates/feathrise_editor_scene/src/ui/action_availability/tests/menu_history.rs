//! 窄窗“更多”收纳的是原按钮。按下、释放与菜单退场分别走原点击协议和同一个 Update 分派器。

use super::*;
use crate::{
    ui::{asset_preview::documents::{DocumentState, RequestDocumentCommand, SharedDocumentTarget},
        text_input::EditorTextInputGuard},
    workbench::MenuHistoryButtons,
};
use feathrise_editor_core::EditorHostOverlay;
use feathrise_editor_documents_model::session::{history::fixture_document, types::ViewMode};
use feathrise_editor_ui::{EditorButtonClick, EditorButtonInputPlugin, InteractionButton, update_editor_button_clicks};

fn controller(world: &mut World, generation: u64) {
    let mut doc = fixture_document("{}");
    doc.path = "同名.animation_controller.json".into();
    doc.generation = generation;
    doc.mode = ViewMode::Preview;
    doc.edit(r#"{"value":1}"#);
    world.insert_resource(DocumentState {
        active: Some(doc.path.clone()), central_active: true, visible: true,
        documents: vec![doc], ..default()
    });
    world.resource_mut::<PresetWorkspaceState>().active_tab = PresetWorkspaceTab::Document;
}

fn menu(text: bool) -> (App, [Entity; 2]) {
    let mut app = app(true);
    app.add_plugins(EditorButtonInputPlugin)
        .add_message::<RequestDocumentCommand>()
        .insert_resource(EditorHostOverlay { active: true });
    let world = app.world_mut();
    let mut session = world.resource_mut::<EditorAuthoringSession>();
    session.undo.push(history());
    session.redo.push(history());
    if text { controller(world, 1); }
    let target = world.run_system_once(|inputs: EditorActionInputs| {
        inputs.documents.changed_binding(&SharedDocumentTarget::default(), Some(&inputs.session), &inputs.weights).unwrap()
    }).unwrap();
    let buttons = [EditorAction::Undo, EditorAction::Redo].map(|action| {
        let id = button(&mut app, action);
        app.world_mut().entity_mut(id).insert((
            InteractionButton, target.clone(), InheritedVisibility::VISIBLE,
            ComputedNode { size: Vec2::new(80., 26.), ..default() },
            bevy::ui::RelativeCursorPosition { cursor_over: true, normalized: Some(Vec2::ZERO) },
        ));
        id
    });
    let background = button(&mut app, EditorAction::Undo);
    let world = app.world_mut();
    world.insert_resource(MenuHistoryButtons(buttons.map(Some)));
    world.resource_mut::<EditorTextInputGuard>().block_shortcuts = true;
    world.resource_mut::<SceneEditorNumericScrubMouseGuard>().advance(true, false, false);
    world.run_schedule(Update);
    assert!(world.get::<InteractionDisabled>(background).is_some());
    assert!(world.get::<InteractionDisabled>(buttons[0]).is_none());
    assert_eq!(world.get::<InteractionDisabled>(buttons[1]).is_some(), text);
    (app, buttons)
}

fn release(app: &mut App, button: Entity, before_release: impl Fn(&mut World)) {
    for (interaction, released) in [(UiInteraction::Pressed, false), (UiInteraction::Hovered, true)] {
        let world = app.world_mut();
        if released { before_release(world); }
        world.entity_mut(button).insert(interaction);
        let mut mouse = world.resource_mut::<ButtonInput<MouseButton>>();
        mouse.clear();
        if released { mouse.release(MouseButton::Left); } else { mouse.press(MouseButton::Left); }
        world.resource_mut::<SceneEditorNumericScrubMouseGuard>().advance(!released, !released, released);
        world.run_system_once(update_editor_button_clicks).unwrap();
        assert_eq!(world.get::<EditorButtonClick>(button).unwrap().is_clicked(), released);
        world.run_schedule(Update);
        assert!(world.resource::<Messages<RequestDocumentCommand>>().is_empty());
        assert_no_requests(app);
    }
    let world = app.world_mut();
    world.resource_mut::<MenuHistoryButtons>().0 = [None; 2];
    world.resource_mut::<EditorHostOverlay>().active = false;
    world.resource_mut::<EditorTextInputGuard>().block_shortcuts = false;
    world.resource_mut::<SceneEditorNumericScrubMouseGuard>().advance(false, false, false);
    world.resource_mut::<ButtonInput<MouseButton>>().clear();
    world.run_system_once(update_editor_button_clicks).unwrap();
    assert!(!world.get::<EditorButtonClick>(button).unwrap().is_clicked());
}

#[test]
fn menu_click_is_delivered_once_after_release_and_never_unlocks_the_background() {
    for index in 0..2 {
        let (mut app, buttons) = menu(false);
        release(&mut app, buttons[index], |_| {});
        app.world_mut().run_schedule(Update);
        let editor = app.world().resource::<SceneEditorState>();
        assert_eq!((editor.undo_requested, editor.redo_requested), (index == 0, index == 1));
        clear_requests(&mut app);
        app.world_mut().run_schedule(Update);
        assert_no_requests(&app);
    }
}

#[test]
fn menu_keeps_business_gates_and_drops_a_release_that_lost_eligibility() {
    let (mut app, buttons) = menu(false);
    app.world_mut().resource_mut::<EditorAuthoringSession>().saving = true;
    app.world_mut().run_schedule(Update);
    assert!(buttons.iter().all(|&id| app.world().get::<InteractionDisabled>(id).is_some()));
    for block in 0..4 {
        let (mut app, [undo, _]) = menu(false);
        release(&mut app, undo, |_| {});
        let world = app.world_mut();
        match block {
            0 => world.resource_mut::<EditorAuthoringSession>().saving = true,
            1 => world.resource_mut::<SceneEditorState>().new_scene_dialog_open = true,
            2 => world.resource_mut::<EditorTextInputGuard>().block_shortcuts = true,
            _ => world.resource_mut::<SceneEditorNumericScrubMouseGuard>().advance(true, false, false),
        }
        world.run_schedule(Update);
        world.resource_mut::<EditorAuthoringSession>().saving = false;
        world.resource_mut::<SceneEditorState>().new_scene_dialog_open = false;
        world.resource_mut::<EditorTextInputGuard>().block_shortcuts = false;
        world.resource_mut::<SceneEditorNumericScrubMouseGuard>().advance(false, false, false);
        world.run_schedule(Update);
        assert_no_requests(&app);
    }
}

#[test]
fn menu_release_rejects_a_stale_enabled_button_and_the_previous_binding() {
    for change in 0..3 {
        let (mut app, [undo, _]) = menu(false);
        // 本帧的样式和按钮绑定尚未来得及更新。点击仍产生，但不能在下一帧投递给新目标。
        release(&mut app, undo, |world| match change {
            0 => world.resource_mut::<EditorAuthoringSession>().saving = true,
            1 => world.resource_mut::<MenuHistoryButtons>().0 = [None; 2],
            _ => controller(world, 1),
        });
        let world = app.world_mut();
        world.resource_mut::<EditorAuthoringSession>().saving = false;
        world.run_schedule(Update);
        assert!(world.resource::<Messages<RequestDocumentCommand>>().is_empty());
        assert_no_requests(&app);
    }
}

#[test]
fn menu_rejects_changed_scene_revision_reopened_document_and_another_tab() {
    for change in 0..4 {
        let (mut app, [undo, _]) = menu(false);
        release(&mut app, undo, |_| {});
        let world = app.world_mut();
        match change {
            0 => world.resource_mut::<EditorAuthoringSession>().revision += 1,
            1 => world.resource_mut::<EditorAuthoringSession>().undo = vec![history()].into(),
            2 => world.resource_mut::<EditorAuthoringSession>().placement_deletions = default(),
            _ => controller(world, 1),
        }
        world.run_schedule(Update);
        assert!(world.resource::<Messages<RequestDocumentCommand>>().is_empty());
        assert_no_requests(&app);
    }
}

#[test]
fn menu_uses_the_original_text_generation_even_when_name_and_revision_match() {
    for reopen in [false, true] {
        let (mut app, [undo, _]) = menu(true);
        release(&mut app, undo, |_| {});
        let world = app.world_mut();
        if reopen { controller(world, 2); }
        world.run_schedule(Update);
        assert_eq!(world.resource::<Messages<RequestDocumentCommand>>().len(), usize::from(!reopen));
        assert_no_requests(&app);
    }
}

#[test]
fn empty_scene_history_rechecks_the_original_document_owner() {
    use crate::ui::action_availability::history::History;
    let mut app = app(true);
    let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
    let key = History::scene(&session, false).unwrap().key();
    session.placement_deletions = default();
    assert!(!History::scene(&session, false).unwrap().matches(&key));
}
