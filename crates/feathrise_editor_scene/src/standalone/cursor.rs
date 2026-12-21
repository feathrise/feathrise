//! 共享场景只发布当前作者是否仍可显示自定义光标，窗口光标由独立插件写入。

use crate::{game_authoring::EditorCursorPresentation, resources::SceneEditorState};
use bevy::prelude::*;
use feathrise_editor_scene_model::standalone::SceneHostInput;
use feathrise_scene_core::input::{GameCursorSystemSet, GamePauseSystemSet};

pub(super) fn install(app: &mut App) {
    // 原暂停、作者手势和自定义光标意图全部收口后，才允许独立窗口消费本帧可见性。
    app.add_systems(Update, publish_cursor
        .after(GamePauseSystemSet::Apply)
        .after(EditorCursorPresentation)
        .after(crate::SceneEditorSystemSet::Cursor)
        .before(GameCursorSystemSet::Apply));
}

fn publish_cursor(editor: Option<Res<SceneEditorState>>, mut scene: ResMut<SceneHostInput>) {
    scene.custom_cursor_ready = editor.as_deref().is_some_and(|editor| {
        editor.open && !editor.close_requested && !editor.new_scene_dialog_open
            && !editor.scene_transition_in_progress
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
    use feathrise_editor_core::EditorHostOverlay;
    use feathrise_scene_core::{input::{EditorInputState, InputGateState}, residency::SceneResidencyActivity};
    use crate::{
        components::SceneEditorViewport,
        resources::{SceneBrowserDragState, SceneBrowserState, SceneDeletionTask},
        types::{EditorTool, EditorView},
    };
    use bevy::ui::RelativeCursorPosition;

    fn fixture() -> (App, Entity) {
        let mut app = App::new();
        app.insert_resource(SceneEditorState { open: true, tool: EditorTool::Water,
                view: EditorView::Top, ..default() })
            .insert_resource(crate::resources::SceneCursorHit { brush_cursor_world: Some(Vec3::ZERO), ..default() })
            .insert_resource(EditorInputState { scene_editor_open: true, scene_editor_custom_cursor_visible: true })
            .init_resource::<InputGateState>()
            .init_resource::<EditorHostOverlay>()
            .init_resource::<SceneResidencyActivity>();
        install(&mut app);
        feathrise_editor_embedded_preview::install_play(&mut app);
        let window = app.world_mut().spawn((PrimaryWindow,
            Window { focused: true, ..default() },
            CursorOptions { visible: true, grab_mode: CursorGrabMode::Locked, ..default() })).id();
        (app, window)
    }

    fn assert_cursor(app: &App, window: Entity, visible: bool) {
        let cursor = app.world().get::<CursorOptions>(window).unwrap();
        assert_eq!(cursor.visible, visible);
        assert_eq!(cursor.grab_mode, CursorGrabMode::None);
    }

    #[test]
    fn standalone_cursor_applies_the_real_brush_intent_in_the_same_frame() {
        let (mut app, window) = fixture();
        app.init_resource::<SceneDeletionTask>()
            .init_resource::<SceneBrowserState>()
            .init_resource::<SceneBrowserDragState>()
            .add_systems(Update, crate::ui::systems::sync_scene_editor_custom_cursor
                .in_set(EditorCursorPresentation));
        let viewport = app.world_mut().spawn((SceneEditorViewport,
            RelativeCursorPosition { cursor_over: true, normalized: Some(Vec2::ZERO) })).id();
        app.world_mut().resource_mut::<EditorInputState>().scene_editor_custom_cursor_visible = false;
        app.update();
        assert_cursor(&app, window, false);
        app.world_mut().get_mut::<RelativeCursorPosition>(viewport).unwrap().cursor_over = false;
        app.update();
        assert_cursor(&app, window, true);
        app.world_mut().get_mut::<RelativeCursorPosition>(viewport).unwrap().cursor_over = true;
        app.update();
        assert_cursor(&app, window, false);
    }

    #[test]
    fn standalone_cursor_restores_on_focus_modal_close_or_stale_scene_intent() {
        for guard in 0..10 {
            let (mut app, window) = fixture();
            app.update();
            assert_cursor(&app, window, false);
            // 不运行刷圈发布，模拟失焦或驻留期间保留true的旧意图；最终写侧仍须归还系统指针。
            match guard {
                0 => app.world_mut().get_mut::<Window>(window).unwrap().focused = false,
                1 => app.world_mut().resource_mut::<InputGateState>().system_cursor_required = true,
                2 => app.world_mut().resource_mut::<EditorHostOverlay>().active = true,
                3 => app.world_mut().resource_mut::<SceneEditorState>().close_requested = true,
                4 => app.world_mut().resource_mut::<SceneEditorState>().new_scene_dialog_open = true,
                5 => app.world_mut().resource_mut::<SceneEditorState>().open = false,
                6 => app.world_mut().resource_mut::<SceneEditorState>().scene_transition_in_progress = true,
                7 => app.world_mut().resource_mut::<SceneResidencyActivity>().switching = true,
                8 => app.world_mut().resource_mut::<EditorInputState>().scene_editor_open = false,
                _ => { app.world_mut().remove_resource::<InputGateState>(); }
            }
            app.update();
            assert_cursor(&app, window, true);
        }
    }
}
