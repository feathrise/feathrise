//! 吸附工具栏只控制编辑器偏好。
use super::components::{SnapAction, SnapButton};
use crate::resources::{SceneEditorSettingsState, SceneEditorState};
use bevy::{ecs::system::RunSystemOnce, prelude::*};
use feathrise_editor_ui::UiInteraction;
use feathrise_editor_core::{EditorSettings, EditorSnapMode};

#[test]
fn toolbar_switches_preferences_without_dirtying_author_data_and_respects_modals() {
    let (mut app, _, _) = crate::viewport::placement_move::interaction_tests::app();
    app.init_resource::<EditorSettings>();
    app.world_mut().spawn((Window::default(), bevy::window::PrimaryWindow));
    let before_revision = app
        .world()
        .resource::<crate::authoring::EditorAuthoringSession>()
        .revision;
    for action in [
        SnapAction::Enabled,
        SnapAction::Mode,
        SnapAction::Step,
        SnapAction::Grid,
    ] {
        let button = app
            .world_mut()
            .spawn((SnapButton(action), crate::viewport::components::ViewportHost::Scene, feathrise_editor_ui::EditorButtonClick::triggered(), UiInteraction::Pressed))
            .id();
        app.world_mut()
            .resource_mut::<SceneEditorState>()
            .suppress_world_pick_this_frame = false;
        app.world_mut()
            .run_system_once(super::handle_buttons)
            .unwrap();
        app.world_mut().despawn(button);
    }
    let snap = app.world().resource::<EditorSettings>().editor_snapping;
    assert!(snap.enabled);
    assert!(!snap.show_grid);
    assert_eq!(snap.mode, EditorSnapMode::Relative);
    assert_eq!(snap.translation_meters, 2.0);
    assert_eq!(
        app.world()
            .resource::<crate::authoring::EditorAuthoringSession>()
            .revision,
        before_revision
    );
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .suppress_world_pick_this_frame = false;
    app.world_mut()
        .resource_mut::<SceneEditorSettingsState>()
        .open = true;
    app.world_mut()
        .spawn((SnapButton(SnapAction::Enabled), crate::viewport::components::ViewportHost::Scene, feathrise_editor_ui::EditorButtonClick::triggered(), UiInteraction::Pressed));
    app.world_mut()
        .run_system_once(super::handle_buttons)
        .unwrap();
    assert_eq!(app.world().resource::<EditorSettings>().editor_snapping, snap);
}
