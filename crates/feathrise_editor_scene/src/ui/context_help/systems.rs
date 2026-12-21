//! 帮助沿用编辑器的管理弹框门，设置窗口仍可展示自身帮助。
use bevy::prelude::*;
use crate::{resources::SceneEditorState, ui::input_ownership::EditorModals};
use feathrise_editor_workbench::context_help::systems as help;

pub(super) use feathrise_editor_workbench::context_help::position_popup;

pub(super) fn track_pointer(editor: Res<SceneEditorState>, params: help::HelpPointer) {
    help::track_pointer(editor.open, params);
}

pub(super) fn handle_input(editor: Res<SceneEditorState>, modals: EditorModals, params: help::HelpInput) {
    help::handle_input(editor.selected_scene_id.as_ref(), modals.blocks_help(&editor), params);
}

pub(super) fn sync_popup(editor: Res<SceneEditorState>, modals: EditorModals, params: help::HelpPresentation) {
    help::sync_popup(editor.selected_scene_id.as_ref(), modals.blocks_help(&editor), params);
}
