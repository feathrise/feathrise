//! 工作台在输入和回显前分别采样当前模态及 Esc 归属，避免在业务插件中读取场景私有资源。

use super::{DocumentStage, SceneEditorSystemSet};
use crate::{
    resources::{
        EditorTextInputGuard, SceneEditorNumericScrubMouseGuard, SceneEditorSettingsState,
        SceneEditorState,
    },
    ui::input_ownership::{BackgroundInput, TextEscape},
};
use bevy::{input_focus::InputFocus, prelude::*};
use feathrise_editor_documents_model::session::{DocumentAccess, DocumentContext, DocumentNotice};

pub(super) fn install(app: &mut App) {
    app.init_resource::<DocumentAccess>()
        .init_resource::<DocumentContext>()
        .add_message::<DocumentNotice>()
        .add_systems(
            Update,
            snapshot
                .in_set(DocumentStage::Entry)
                .in_set(SceneEditorSystemSet::Input),
        )
        .add_systems(
            PostUpdate,
            apply_notice.run_if(on_message::<DocumentNotice>),
        )
        .add_systems(
            Update,
            sync.after(super::interaction::actions)
                .after(super::history::HistorySystemSet::Input)
                .in_set(DocumentStage::ReadInput)
                .in_set(SceneEditorSystemSet::Input),
        )
        .add_systems(
            Update,
            sync.after(DocumentStage::Present)
                .in_set(DocumentStage::ReadDisplay)
                .in_set(SceneEditorSystemSet::Presentation),
        )
        .configure_sets(
            Update,
            DocumentStage::Tools.before(crate::ui::actions::handle_editor_shortcuts),
        );
}

pub(super) fn sync(
    editor: Res<SceneEditorState>,
    settings: Option<Res<SceneEditorSettingsState>>,
    guard: Res<EditorTextInputGuard>,
    mouse: Res<SceneEditorNumericScrubMouseGuard>,
    background: BackgroundInput,
    focus: Res<InputFocus>,
    escape: Option<Res<TextEscape>>,
    mut access: ResMut<DocumentAccess>,
) {
    access.set_if_neq(DocumentAccess {
        navigation_blocked: background.blocked(&editor),
        json_blocked: !editor.open
            || editor.close_requested
            || editor.new_scene_dialog_open
            || settings.is_some_and(|settings| settings.open)
            || guard.block_shortcuts
            || mouse.blocked(),
        escape_owner: TextEscape::owner(&focus, escape.as_deref()),
    });
}

fn snapshot(editor: Res<SceneEditorState>, mut context: ResMut<DocumentContext>) {
    let changing = editor.scene_transition_in_progress || editor.pending_scene_transition.is_some();
    if context.open != editor.open
        || context.close_requested != editor.close_requested
        || context.new_scene_dialog_open != editor.new_scene_dialog_open
        || context.selected_scene_id != editor.selected_scene_id
        || context.scene_changing != changing
    {
        context.open = editor.open;
        context.close_requested = editor.close_requested;
        context.new_scene_dialog_open = editor.new_scene_dialog_open;
        context
            .selected_scene_id
            .clone_from(&editor.selected_scene_id);
        context.scene_changing = changing;
    }
}

fn apply_notice(mut messages: MessageReader<DocumentNotice>, mut editor: ResMut<SceneEditorState>) {
    if let Some(message) = messages.read().last() {
        editor.status.clone_from(&message.0);
    }
}
