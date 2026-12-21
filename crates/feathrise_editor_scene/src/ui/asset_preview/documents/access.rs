//! 工作台在输入和回显前分别采样当前模态及 Esc 归属，避免在业务插件中读取场景私有资源。

use super::{DocumentStage, SceneEditorSystemSet};
use crate::{
    resources::{EditorTextInputGuard, SceneEditorNumericScrubMouseGuard, SceneEditorSettingsState, SceneEditorState},
    ui::input_ownership::{BackgroundInput, TextEscape},
};
use bevy::{input_focus::InputFocus, prelude::*};
use feathrise_editor_documents_model::session::DocumentAccess;

pub(super) fn install(app: &mut App) {
    app.init_resource::<DocumentAccess>()
        .add_systems(Update, sync
            .after(super::interaction::actions)
            .after(super::history::HistorySystemSet::Input)
            .in_set(DocumentStage::ReadInput)
            .in_set(SceneEditorSystemSet::Input))
        .add_systems(Update, sync
            .after(DocumentStage::Present)
            .in_set(DocumentStage::ReadDisplay)
            .in_set(SceneEditorSystemSet::Presentation))
        .configure_sets(Update, DocumentStage::Tools.before(crate::ui::actions::handle_editor_shortcuts));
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
        json_blocked: !editor.open || editor.close_requested || editor.new_scene_dialog_open
            || settings.is_some_and(|settings| settings.open) || guard.block_shortcuts || mouse.blocked(),
        escape_owner: TextEscape::owner(&focus, escape.as_deref()),
    });
}
