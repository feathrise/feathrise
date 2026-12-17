//! 在原生队列采用前记录事务边界，采用后只处理当前文件的显式撤销/重做。

use super::super::{commands::{DocumentShortcuts, NativeText}, components::{DocumentSource, SharedDocumentTarget}, resources::DocumentState, types::ViewMode};
use super::{components::HistoryAction, resources::HistoryCapture, types::*};
use crate::resources::{
    EditorTextInputGuard, SceneEditorNumericScrubMouseGuard, SceneEditorSettingsState, SceneEditorState,
};
use bevy::{
    input_focus::InputFocus,
    prelude::*,
    text::{EditableText, TextEdit},
};
use std::time::Instant;

pub(super) fn prepare(
    mut documents: ResMut<DocumentState>,
    mut capture: ResMut<HistoryCapture>,
    focus: Option<Res<InputFocus>>,
    sources: Query<(Entity, &DocumentSource, &EditableText)>,
) {
    let Ok((entity, binding, text)) = sources.single() else {
        return;
    };
    let Some(key) = binding.key.as_ref().filter(|key| {
        documents
            .current()
            .is_some_and(|doc| documents.editing() && doc.source_key() == **key)
    }) else {
        *capture = HistoryCapture::default();
        return;
    };
    let changed_file = capture.key.as_ref() != Some(key);
    if changed_file {
        *capture = HistoryCapture {
            key: Some(key.clone()),
            ..default()
        };
    }
    let selection = Selection::read(text);
    let ime_action = text.pending_edits.iter().any(|edit| {
        matches!(
            edit,
            TextEdit::ImeSetCompose { .. } | TextEdit::ImeCommit { .. }
        )
    });
    if !text.is_composing() && ime_action && capture.ime_before.is_none() {
        capture.ime_before = Some(selection); // 候选替换选区前冻结；预编辑文字不产生历史步骤。
    } else if !text.is_composing() && !ime_action {
        capture.ime_before = None;
    }
    let typing = !text.is_composing()
        && text.pending_paste.is_none()
        && selection.anchor == selection.focus
        && !text.pending_edits.is_empty()
        && text.pending_edits.len() <= 32
        && text.pending_edits.iter().all(|edit| {
            matches!(edit, TextEdit::Insert(value)
            if value.chars().next().is_some_and(|ch| !ch.is_control()) && value.chars().nth(1).is_none())
        });
    capture.before = capture.ime_before.unwrap_or(selection);
    capture.typing = typing;
    capture.at = Some(Instant::now());
    if changed_file
        || focus
            .as_ref()
            .is_none_or(|focus| focus.get() != Some(entity))
        || (!typing
            && (!text.pending_edits.is_empty()
                || text.is_composing()
                || text.pending_paste.is_some()))
    {
        if documents
            .current()
            .is_some_and(|doc| doc.history.group.is_some())
        {
            documents.current_mut().unwrap().history.break_group(); // 光标移动、粘贴、删除、保存和切文件都划分输入步骤。
        }
    }
}

pub(super) fn input(
    editor: Res<SceneEditorState>,
    settings: Option<Res<SceneEditorSettingsState>>,
    guard: Res<EditorTextInputGuard>,
    mouse: Res<SceneEditorNumericScrubMouseGuard>,
    mut keys: DocumentShortcuts,
    mut native: NativeText,
    mut documents: ResMut<DocumentState>,
    buttons: Query<(&HistoryAction, &feathrise_editor_ui::EditorButtonClick, Option<&SharedDocumentTarget>),
        Changed<feathrise_editor_ui::EditorButtonClick>>,
    inputs: Query<(), Or<(With<EditableText>, With<crate::components::EditorTextInput>)>>,
    workspace: Option<Res<feathrise_editor_core::PresetWorkspaceState>>,
) {
    if !editor.open
        || editor.close_requested
        || editor.new_scene_dialog_open
        || editor.scene_transition_in_progress
        || editor.pending_scene_transition.is_some()
        || editor.unsaved_changes_confirmation_open()
        || settings.is_some_and(|settings| settings.open || settings.owns_mouse_this_frame)
        || guard.block_shortcuts
        || mouse.blocked()
        || !documents.visible
    {
        return;
    }
    let Some(doc) = documents.current() else {
        return;
    };
    let ui_document = documents.ui_layout_in_center()
        && workspace.as_ref().is_none_or(|workspace| {
            workspace.active_tab == feathrise_editor_core::PresetWorkspaceTab::Document
        });
    let source_entity = native.source(&documents);
    let canvas = ui_document && doc.mode == ViewMode::Preview;
    if source_entity.is_none() && !canvas { return; }
    let owns_shortcuts = source_entity.is_some_and(|entity| native.focus() == Some(entity))
        || (canvas && native.focus().is_none_or(|entity| !inputs.contains(entity)));
    use crate::types::EditorAction;
    use feathrise_editor_core::EditorShortcutAction;
    let action = if owns_shortcuts && keys.take(EditorShortcutAction::Undo, !canvas) {
        EditorAction::Undo
    } else if owns_shortcuts && keys.take(EditorShortcutAction::Redo, !canvas) {
        EditorAction::Redo
    } else if let Some((action, _, _)) = buttons.iter()
        .find(|(_, click, binding)| source_entity.is_some() && click.is_clicked()
            && binding.is_none_or(|target| target.matches_text(&documents)))
    {
        match action {
            HistoryAction::Undo => EditorAction::Undo,
            HistoryAction::Redo => EditorAction::Redo,
        }
    } else {
        return;
    };
    if let Some(target) = documents.text_target() {
        native.apply(&mut documents, &target, action);
    }
}
