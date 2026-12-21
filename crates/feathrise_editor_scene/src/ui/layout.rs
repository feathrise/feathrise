//! 工作台在各个输入和回显时机读取当前场景状态，普通工程和空工作台共用系统实现。

use bevy::prelude::*;
use crate::resources::SceneEditorState;
use feathrise_editor_workbench::layout as workbench;
pub(crate) use workbench::{
    remember_editor_layout_preferences, restore_editor_layout_preferences, sync_editor_layout,
};

pub(crate) fn handle_editor_layout_input(editor: Res<SceneEditorState>, params: workbench::LayoutInput) {
    workbench::handle_editor_layout_input(crate::workbench::state(&editor), params);
}

#[cfg(test)]
use workbench::pane_layout;
#[cfg(test)]
use crate::components::{SceneEditorLayoutButton, SceneEditorLayoutButtonText, SceneEditorPane, SceneEditorPaneSplitter, SceneEditorSceneContext};
#[cfg(test)]
use crate::constants::{EDITOR_CONTENT_MIN_WIDTH, EDITOR_INSPECTOR_MIN_WIDTH, EDITOR_SPLITTER_WIDTH, EDITOR_WORKSPACE_MIN_WIDTH};
#[cfg(test)]
use crate::resources::{SceneEditorLayoutState, SceneEditorNumericScrubMouseGuard};
#[cfg(test)]
use crate::types::{EditorLayoutAction, EditorPane};
#[cfg(test)]
use crate::ui::{sidebars::{EditorRightSidebarTab, EditorSidebarTab, SceneEditorSidebarTabButton, SceneEditorSidebarTabText}, theme as colors};
#[cfg(test)]
use bevy::window::PrimaryWindow;
#[cfg(test)]
use feathrise_editor_core::{EditorSettings, PresetWorkspaceTab, PresetWorkspaceState};

#[cfg(test)]
#[path = "layout_tests.rs"]
mod tests;
