//! 文档显式预览/编辑/保存及局部滚轮；输入法和未完成粘贴先于文件动作。

use super::{components::*, resources::DocumentState, session, types::ViewMode};
use crate::resources::{
    EditorTextInputGuard, SceneEditorLayoutState, SceneEditorNumericScrubMouseGuard,
    SceneEditorSettingsState, SceneEditorState,
};
use crate::ui::sidebars::SceneEditorSidebarState;
use crate::ui::systems::EDITOR_SCROLL_LINE_HEIGHT;
use feathrise_editor_core::{PresetWorkspaceTab, PresetWorkspaceState};
use bevy::{
    input::mouse::MouseWheel,
    input_focus::{FocusCause, InputFocus},
    prelude::*,
    text::EditableText,
    ui::RelativeCursorPosition,
};
use feathrise_editor_core::{EditorSettings, editor_scroll_delta};

pub(super) fn actions(
    mut editor: ResMut<SceneEditorState>,
    mut sidebar: ResMut<SceneEditorSidebarState>,
    settings: Option<Res<SceneEditorSettingsState>>,
    replacement: Option<Res<super::search::AssetReplaceState>>,
    guard: Res<EditorTextInputGuard>,
    mouse: Res<SceneEditorNumericScrubMouseGuard>,
    mut keyboard: super::commands::DocumentShortcuts,
    mut state: ResMut<DocumentState>,
    ui_layouts: Option<Res<super::ui_layout::UiLayouts>>,
    mut focus: ResMut<InputFocus>,
    buttons: Query<
        (&feathrise_editor_ui::EditorButtonClick, &DocumentAction, Option<&SharedDocumentTarget>),
        (Changed<feathrise_editor_ui::EditorButtonClick>, Without<super::rules::AuthorButton>),
    >,
    source: Query<(Entity, &EditableText, Has<DocumentSource>),
        Or<(With<DocumentSource>, With<super::ui_layout::Field>)>>,
    mut workspace: ResMut<PresetWorkspaceState>,
    mut layout: Option<ResMut<SceneEditorLayoutState>>,
    mut preview_focus: Option<ResMut<super::super::AssetPreviewFocus>>,
    destinations: (super::super::workspace::MediaReturnTabs, Option<Res<super::super::AssetPreviewWorkspace>>),
) {
    if !editor.open
        || editor.close_requested
        || editor.new_scene_dialog_open
        || editor.scene_transition_in_progress
        || editor.pending_scene_transition.is_some()
        || editor.unsaved_changes_confirmation_open()
        || settings.is_some_and(|settings| settings.open || settings.owns_mouse_this_frame)
        || mouse.blocked()
    {
        return;
    }
    let central = state.expanded.is_some() && workspace.active_tab == PresetWorkspaceTab::Document;
    let document_visible = session::visible(&editor, &sidebar, layout.as_deref(), central)
        && replacement
            .as_ref()
            .is_none_or(|state| !state.preview_visible())
        && (central || state.expanded.is_none())
        && (central || state.active.as_deref() == editor.selected_asset.as_deref());
    let mut actions: Vec<_> = buttons.iter()
        .filter_map(|(click, action, binding)| {
            (click.is_clicked() && (*action != DocumentAction::Save
                || binding.is_none_or(|target| target.matches_text(&state)))).then_some(*action)
        })
        .collect();
    if document_visible && state.active.is_some()
        && state.current().is_none_or(|doc| !super::commands::owns_document(doc))
        && keyboard.take(feathrise_editor_core::EditorShortcutAction::Save, focus.get().is_some_and(|entity| source.contains(entity)))
        && !actions.contains(&DocumentAction::Save)
    {
        actions.push(DocumentAction::Save);
    }
    if actions.is_empty() {
        return;
    }
    if source.iter().any(|(_, text, body)| !body && super::ui_layout::input_pending(text)) {
        // 文档状态变化会重建属性面板；先保留字段实体及其原生队列，不能用提示触发重建。
        return;
    }
    if guard.block_shortcuts
        || source.iter().any(|(_, text, body)| body && super::ui_layout::input_pending(text))
    {
        if let Some(doc) = state.current_mut() {
            doc.status = "请先确认中文输入或等待粘贴完成，再执行文档操作".into();
        }
        return;
    }
    // 同帧还可能有切换或关闭标签，不能在执行保存时改取新的活动文件。
    let save_target = actions.contains(&DocumentAction::Save).then(|| state.text_target()).flatten();
    for mut action in actions {
        if let DocumentAction::CloseTab(id) = action {
            use feathrise_editor_core::workspace_tabs::{close, CloseTab};
            let state = &mut *state;
            match close(&mut state.expanded, &mut state.parked, id, central) {
                CloseTab::Background => continue,
                CloseTab::Resumed => {
                    workspace.touch_ui();
                    continue;
                }
                CloseTab::Restore => action = DocumentAction::RestoreSidebar,
            }
        }
        match action {
            DocumentAction::ToggleExpand if document_visible && !central => {
                if let Some(path) = state.active.clone() {
                    if let Err(error) = state.expand(path, &mut workspace) {
                        editor.status = error;
                    }
                }
            }
            DocumentAction::OpenSelected
                if session::visible(&editor, &sidebar, layout.as_deref(), false) =>
            {
                if let Some(path) = editor
                    .selected_asset
                    .clone()
                    .filter(|path| crate::asset_catalog::document_format(path).is_some())
                {
                    if let Err(error) = state.open_file(path, &mut workspace, &editor, Some(&mut sidebar)) {
                        editor.status = error;
                    }
                }
            }
            DocumentAction::ActivateTab(id) => {
                let path = state
                    .tabs()
                    .find(|tab| tab.id == id)
                    .map(|tab| tab.path.clone());
                if let Some(path) = path {
                    if let Err(error) = state.expand(path, &mut workspace) {
                        editor.status = error;
                    }
                }
            }
            DocumentAction::RestoreSidebar | DocumentAction::ToggleExpand
                if central || action == DocumentAction::RestoreSidebar =>
            {
                if let Some(expanded) = state.expanded.take()
                    && workspace.active_tab == PresetWorkspaceTab::Document
                {
                    destinations.0.restore(
                        (expanded.path, expanded.return_tab),
                        (false, destinations.1.as_ref().is_some_and(|media| media.has_tabs())),
                        &mut workspace, &mut editor, &mut sidebar, preview_focus.as_deref_mut(), layout.as_deref_mut(),
                    );
                }
            }
            _ => (),
        }
        if matches!(
            action,
            DocumentAction::ToggleExpand
                | DocumentAction::OpenSelected
                | DocumentAction::ActivateTab(_)
                | DocumentAction::RestoreSidebar
        ) {
            if (document_visible || matches!(action, DocumentAction::ActivateTab(_)))
                && state.editing()
                && let Some((entity, _, _)) = source.iter().find(|(_, _, body)| *body)
            {
                focus.set(entity, FocusCause::Navigated); // 原实体移位不重绑整篇输入，继续保留光标、撤销与EditableText.viewport。
            }
            continue;
        }
        if !document_visible {
            continue;
        }
        if action == DocumentAction::Save {
            if ui_layouts.as_ref().is_some_and(|layouts| layouts.edit_pending_for(&state)) {
                // 快捷键和画布保存使用同一修订边界，等待应用属性或拖动结果采用。
                if let Some(doc) = state.current_mut() {
                    doc.status = "正在采用上一笔界面编辑".into();
                }
            } else if let Some(target) = &save_target {
                target.apply(&mut state, crate::types::EditorAction::Save, ui_layouts.as_deref());
            }
            continue;
        }
        if action == DocumentAction::KeepDraft {
            if let Some(path) = state.active.clone() {
                state.keep_draft(&path);
            }
            continue;
        }
        if action == DocumentAction::Reload {
            if let Some(path) = state.active.clone() {
                state.reload_document(&path, false);
            }
            continue;
        }
        if action == DocumentAction::Edit && state.active.as_ref().is_some_and(|path| state.file_change_pending(path)) {
            continue;
        }
        if action == DocumentAction::Edit
            && state.active.as_deref().is_some_and(|path| state.is_loading(path))
        {
            if let Some(doc) = state.current_mut() {
                doc.mode = ViewMode::Preview;
                doc.status = "正在重新载入，完成后可编辑；读取失败会保留原草稿".into();
            }
            continue;
        }
        if action == DocumentAction::Edit && state.active.as_deref().is_some_and(super::cinematic::is_path) {
            // 忽略切标签时旧文档工具按钮的输入，演出始终通过时间轴编辑。
            continue;
        }
        if action == DocumentAction::Edit
            && state.current().is_some_and(|doc| doc.owns_form(state.rules_form_input.as_ref()))
        {
            if let Some(doc) = state.current_mut() {
                doc.status = "请先保存或取消交互侧栏中的工程规则修改。".into();
            }
            continue;
        }
        let Some(doc) = state.current_mut() else {
            continue;
        };
        doc.confirm_reload = false;
        match action {
            DocumentAction::Preview => doc.mode = ViewMode::Preview,
            DocumentAction::Edit => doc.mode = ViewMode::Edit,
            _ => (),
        }
        if let Some((entity, _, _)) = source.iter().find(|(_, _, body)| *body) {
            if doc.mode == ViewMode::Edit {
                focus.set(entity, FocusCause::Navigated);
            } else if focus.get() == Some(entity) {
                focus.clear();
            }
        }
    }
}

/// 预览正文滚轮先于资产外栏；源码文字仍由既有EditableText.viewport入口接管。
pub(super) fn scroll(
    mut wheels: MessageReader<MouseWheel>,
    settings: Option<Res<EditorSettings>>,
    mut state: ResMut<DocumentState>,
    mut areas: Query<
        (&RelativeCursorPosition, &ComputedNode, &mut ScrollPosition),
        With<DocumentPreviewScroll>,
    >,
) {
    let settings = settings.as_deref();
    let delta: f32 = wheels
        .read()
        .map(|wheel| editor_scroll_delta(settings, wheel.unit, wheel.y, EDITOR_SCROLL_LINE_HEIGHT))
        .sum();
    if state.wheel_owned {
        state.wheel_owned = false;
    }
    if !state.visible
        || state
            .current()
            .is_none_or(|doc| doc.mode != ViewMode::Preview)
        || delta == 0.0
    {
        return;
    }
    for (cursor, node, mut scroll) in &mut areas {
        if !cursor.cursor_over() {
            continue;
        }
        let max = ((node.content_size().y - node.size().y) * node.inverse_scale_factor()).max(0.0);
        let next = (scroll.y + delta).clamp(0.0, max);
        state.wheel_owned = next != scroll.y;
        scroll.y = next;
    }
}
