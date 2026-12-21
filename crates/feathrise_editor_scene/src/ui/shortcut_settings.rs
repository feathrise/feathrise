//! 工作台在各个输入和回显时机读取当前场景状态，普通工程和空工作台共用系统实现。

use bevy::prelude::*;
use crate::resources::SceneEditorState;
use feathrise_editor_workbench::shortcut_settings as workbench;
pub(crate) use workbench::sync_shortcut_settings_panel;

pub(crate) fn scroll_shortcut_settings(editor: Res<SceneEditorState>, params: workbench::ShortcutScroll) {
    workbench::scroll_shortcut_settings(crate::workbench::state(&editor), params);
}

#[cfg(test)]
use crate::components::{SceneEditorShortcutBindingText, SceneEditorShortcutNoticeText, SceneEditorShortcutSettingsBody};
#[cfg(test)]
use crate::resources::SceneEditorSettingsState;
#[cfg(test)]
use crate::types::{EditorSettingsAction, EditorShortcutNoticeKind};
#[cfg(test)]
use crate::ui::{editor_settings::components::ShortcutNoticeCard, theme as colors};
#[cfg(test)]
use bevy::{input::mouse::{MouseScrollUnit, MouseWheel}, ui::RelativeCursorPosition, ui_widgets::Scrollbar};
#[cfg(test)]
use feathrise_editor_core::{EditorSettings, EditorKeyBindings};

#[cfg(test)]
#[path = "shortcut_settings_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "shortcut_settings_layout_tests.rs"]
mod layout_tests;
