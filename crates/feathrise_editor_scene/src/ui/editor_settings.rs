//! 工作台在各个输入和回显时机读取当前场景状态，普通工程和空工作台共用系统实现。

use bevy::prelude::*;
use crate::resources::SceneEditorState;
use feathrise_editor_workbench::editor_settings as workbench;
use feathrise_editor_core::EditorSettings;
pub(crate) use workbench::{
    settings_entry, settings_panel, setup_snap_inputs, setup_mesh_lod_inputs,
    setup_wheel_scroll_input, sync_settings_panel,
};

/// 编辑器与玩法视图共用显示偏好；F12开关不撤销背面显示，避免关闭后画面变化。
pub(crate) fn sync_terrain_backfaces_preview(
    settings: Res<EditorSettings>,
    preview: Option<ResMut<feathrise_scene::TerrainBackfacesPreview>>,
) {
    let Some(mut preview) = preview else {
        return;
    };
    let enabled = settings.editor_show_terrain_backfaces;
    if preview.enabled != enabled {
        preview.enabled = enabled;
    }
}

pub(crate) fn handle_settings_input(editor: Res<SceneEditorState>, params: workbench::SettingsInput) {
    workbench::handle_settings_input(crate::workbench::state(&editor), params);
}

pub(crate) fn scroll_settings_body(editor: Res<SceneEditorState>, params: workbench::SettingsScroll) {
    workbench::scroll_settings_body(crate::workbench::state(&editor), params);
}

pub(crate) fn handle_snap_inputs(editor: Res<SceneEditorState>, params: workbench::SnapInput) {
    workbench::handle_snap_inputs(crate::workbench::state(&editor), params);
}

pub(crate) fn sync_snap_inputs(editor: Res<SceneEditorState>, params: workbench::SnapPresentation) {
    workbench::sync_snap_inputs(crate::workbench::state(&editor), params);
}

pub(crate) fn handle_wheel_scroll_input(editor: Res<SceneEditorState>, params: workbench::WheelInput) {
    workbench::handle_wheel_scroll_input(crate::workbench::state(&editor), params);
}

pub(crate) fn sync_wheel_scroll_input(editor: Res<SceneEditorState>, params: workbench::WheelPresentation) {
    workbench::sync_wheel_scroll_input(crate::workbench::state(&editor), params);
}

pub(crate) fn handle_mesh_lod_inputs(editor: Res<SceneEditorState>, params: workbench::LodInput) {
    workbench::handle_mesh_lod_inputs(crate::workbench::state(&editor), params);
}

pub(crate) fn sync_mesh_lod_inputs(editor: Res<SceneEditorState>, params: workbench::LodPresentation) {
    workbench::sync_mesh_lod_inputs(crate::workbench::state(&editor), params);
}

#[cfg(test)]
use crate::{
    components::{SceneEditorSettingsButton, SceneEditorSettingsPanel, SceneEditorSettingsScaleText, SceneEditorShortcutSettingsPanel},
    resources::{SceneEditorLayoutState, SceneEditorNumericScrubMouseGuard, SceneEditorSettingsState},
    types::{EditorSettingsAction, EditorShortcutNoticeKind},
    ui::{text_input::EditorTextInput, theme as colors},
    workbench::{BlenderAutoPath, BlenderPathPicker},
};
#[cfg(test)]
use bevy::{input::mouse::{MouseScrollUnit, MouseWheel}, input_focus::InputFocus, ui::{FocusPolicy, RelativeCursorPosition}};
#[cfg(test)]
use feathrise_editor_core::{EditorColorTheme, EditorLayoutPreferences};
#[cfg(test)]
use feathrise_editor_ui::EditorButtonClick;
#[cfg(test)]
use workbench::{mesh_lod, snapping};
#[cfg(test)]
pub(crate) use workbench::components;
#[cfg(any(test, feature = "validation"))]
pub(crate) use workbench::WheelScrollField;

#[cfg(test)]
#[path = "editor_settings/snapping_tests.rs"]
mod snapping_tests;

#[cfg(test)]
#[path = "editor_settings/mesh_lod/tests.rs"]
mod mesh_lod_tests;

#[cfg(test)]
#[path = "editor_settings_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "editor_settings_layout_tests.rs"]
mod layout_tests;

#[cfg(test)]
#[path = "editor_settings_gpu_tests.rs"]
mod gpu_tests;
#[cfg(test)]
pub(crate) use gpu_tests::click as click_settings_button;

#[cfg(test)]
#[path = "editor_settings/layout_tests.rs"]
mod snapping_layout_tests;

#[cfg(test)]
#[path = "editor_settings/host_access_tests.rs"]
mod host_access_tests;
