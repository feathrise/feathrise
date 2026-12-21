//! 在原生队列采用前记录事务边界，采用后只处理当前文件的显式撤销/重做。

use super::super::{commands::{DocumentShortcuts, NativeText}, components::SharedDocumentTarget, resources::DocumentState, types::ViewMode};
use super::components::HistoryAction;
#[cfg(test)]
pub(super) use feathrise_editor_document_session::testing::prepare;
use crate::resources::{
    EditorTextInputGuard, SceneEditorNumericScrubMouseGuard, SceneEditorSettingsState, SceneEditorState,
};
use bevy::{prelude::*, text::EditableText};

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
    if let Some(target) = super::super::components::TextTarget::of(&documents) {
        native.apply(&mut documents, &target, action);
    }
}
