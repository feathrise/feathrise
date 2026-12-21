//! 顶栏与视口命令共享可用资格；表现、悬停说明和输入分派不各自维护一套规则。

mod commands;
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
