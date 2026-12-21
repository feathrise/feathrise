//! 独立作者窗口的唯一系统光标写侧；跟随刷圈隐藏指针，但绝不抓取或锁定鼠标。

use feathrise_editor_scene_model::standalone::SceneHostInput;
use bevy::{prelude::*, window::{CursorGrabMode, CursorOptions, PrimaryWindow}};
use feathrise_scene_core::input::{EditorInputState, GameCursorSystemSet, InputGateState};
use feathrise_scene_core::residency::SceneResidencyActivity;
use feathrise_editor_core::EditorHostOverlay;

pub(super) fn install(app: &mut App) {
    app.add_systems(Update, apply_cursor_options.in_set(GameCursorSystemSet::Apply));
}

fn apply_cursor_options(
    scene: Res<SceneHostInput>,
    intent: Option<Res<EditorInputState>>,
    gate: Option<Res<InputGateState>>,
    overlay: Option<Res<EditorHostOverlay>>,
    residency: Option<Res<SceneResidencyActivity>>,
    mut windows: Query<(&Window, &mut CursorOptions), With<PrimaryWindow>>,
) {
    // 场景交接可暂停Cursor发布；关闭、浮层和失焦不能继续相信上一帧留下的刷圈意图。
    let custom = scene.custom_cursor_ready && intent.as_deref().is_some_and(|intent| {
        intent.scene_editor_open && intent.scene_editor_custom_cursor_visible
    }) && gate.as_deref().is_some_and(|gate| !gate.system_cursor_required)
        && !overlay.as_deref().is_some_and(|overlay| overlay.active)
        && !residency.as_deref().is_some_and(|residency| residency.switching);
    for (window, mut cursor) in &mut windows {
        let visible = !custom || !window.focused || !window.visible;
        if cursor.visible != visible { cursor.visible = visible; }
        // 作者视口使用绝对坐标；即使隐藏系统指针，也必须允许自然离开视口、Alt+Tab和关闭。
        if cursor.grab_mode != CursorGrabMode::None { cursor.grab_mode = CursorGrabMode::None; }
    }
}
