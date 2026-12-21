//! 批量受理冻结当前草稿；回执只结清提交保存点，继续输入与失败文件都留在原会话。

use super::super::{
    components::DocumentAction,
    resources::DocumentState,
    search::SearchGate,
};
use super::{SaveAllDocuments, components::*, resources::DocumentBatchSaveState, types::*};
use super::request;
use feathrise_editor_documents_model::ui_layout::input_pending;
use feathrise_editor_core::{PresetWorkspaceTab, PresetWorkspaceState};
use crate::{
    resources::SceneEditorState,
    ui::systems::EDITOR_SCROLL_LINE_HEIGHT,
};
use bevy::{
    input::mouse::MouseWheel,
    prelude::*,
    text::EditableText,
    ui::RelativeCursorPosition,
};
use feathrise_editor_core::{EditorSettings, editor_scroll_delta};

pub(super) fn input(
    editor: Res<SceneEditorState>,
    content: Res<feathrise_editor_documents_model::DocumentContentOperations>,
    gate: SearchGate,
    workspace: Res<PresetWorkspaceState>,
    replacement: Option<Res<super::super::search::AssetReplaceState>>,
    ui_layouts: Option<Res<super::super::ui_layout::UiLayouts>>,
    mut documents: ResMut<DocumentState>,
    mut state: ResMut<DocumentBatchSaveState>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut menu_requests: MessageReader<SaveAllDocuments>,
    sources: Query<&EditableText>,
    buttons: Query<(&DocumentAction, &feathrise_editor_ui::EditorButtonClick), Changed<feathrise_editor_ui::EditorButtonClick>>,
    hide: Query<&feathrise_editor_ui::EditorButtonClick, (With<HideSaveReport>, Changed<feathrise_editor_ui::EditorButtonClick>)>,
) {
    let menu_requested = menu_requests.read().count() > 0;
    let shown = documents.visible
        || replacement
            .as_ref()
            .is_some_and(|state| state.preview_visible())
            && workspace.active_tab == PresetWorkspaceTab::Document;
    let ctrl = keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight);
    let shift = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
    let save_key = shown
        && ctrl
        && shift
        && keys.just_pressed(KeyCode::KeyS)
        && !keys.pressed(KeyCode::AltLeft)
        && !keys.pressed(KeyCode::AltRight);
    if save_key {
        keys.clear_just_pressed(KeyCode::KeyS);
    } // 被拒绝时也不能穿透到单文件或场景保存。
    let pressed = shown
        && buttons.iter().any(|(action, interaction)| {
            *action == DocumentAction::SaveAll && interaction.is_clicked()
        });
    // 菜单消息已由菜单自己的完整模态/IME门受检；同帧菜单仍捕获鼠标，不再以该捕获拦截意图。
    if !editor.open || editor.close_requested || (!menu_requested && gate.blocked(&editor)) {
        return;
    }
    if hide
        .iter()
        .any(|interaction| interaction.is_clicked())
    {
        state.shown = false;
    }
    if !menu_requested && !pressed && !save_key {
        return;
    }
    if ui_layouts.as_ref().is_some_and(|layouts| layouts.edit_pending()) {
        state.shown = true;
        state.hint = "正在采用上一笔界面编辑".into();
        return;
    }
    if sources.iter().any(input_pending) {
        state.shown = true;
        state.hint = "请先确认中文输入或等待粘贴完成，再保存草稿".into();
        return;
    }
    request(&mut state, &mut documents, SaveScope::All, *content);
}

pub(super) fn scroll(
    mut wheels: MessageReader<MouseWheel>,
    settings: Option<Res<EditorSettings>>,
    editor: Res<SceneEditorState>,
    gate: SearchGate,
    mut state: ResMut<DocumentBatchSaveState>,
    mut views: Query<
        (&RelativeCursorPosition, &ComputedNode, &mut ScrollPosition),
        With<SaveReportScroll>,
    >,
) {
    if state.wheel_owned {
        state.wheel_owned = false;
    }
    let settings = settings.as_deref();
    let delta: f32 = wheels
        .read()
        .map(|wheel| editor_scroll_delta(settings, wheel.unit, wheel.y, EDITOR_SCROLL_LINE_HEIGHT))
        .sum();
    if !state.shown || gate.blocked(&editor) {
        return;
    }
    for (cursor, node, mut scroll) in &mut views {
        if state.reset_scroll {
            scroll.y = 0.0;
        }
        if delta != 0.0 && cursor.cursor_over() && node.size().y > 0.0 {
            let max =
                ((node.content_size().y - node.size().y) * node.inverse_scale_factor()).max(0.0);
            scroll.y = (scroll.y + delta).clamp(0.0, max);
            state.wheel_owned = true; // 边缘也独占，不能滚动外层资产或场景。
        }
    }
    if state.reset_scroll {
        state.reset_scroll = false;
    }
}
