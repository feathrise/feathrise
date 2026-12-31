//! 顶栏与视口命令共享可用资格；表现、悬停说明和输入分派不各自维护一套规则。

mod commands;
pub(in crate::ui) mod history;
mod inputs;
use feathrise_editor_input::availability as types;

pub(in crate::ui) use commands::{CommandOrigin, EditorCommands};
pub(crate) use inputs::{EditorActionInputs, MeshShortcuts};
pub(in crate::ui) use types::EditorActionAvailability;

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(in crate::ui) use tests::app as test_editor_app;
#[cfg(test)]
pub(crate) use tests::install_test_commands;

#[cfg(test)]
pub(crate) fn scene_history_tip(
    world: &bevy::prelude::World,
    action: crate::types::EditorAction,
) -> (Option<usize>, Option<String>) {
    let session = world.resource::<crate::authoring::EditorAuthoringSession>();
    let history = history::History::scene(session, world.resource::<crate::resources::SceneEditorState>().dirty).unwrap();
    (history.saved(), history.next(action, feathrise_editor_ui::localization::EditorLocale::Chinese))
}
