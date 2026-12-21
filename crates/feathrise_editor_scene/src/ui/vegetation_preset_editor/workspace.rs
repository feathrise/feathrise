//! 只提供植被预设的标签与表单。中央工作台负责多类预设的挂载与焦点。
#[cfg(test)]
use feathrise_editor_core::PresetWorkspaceState;
mod document; // 植被文档的页头和表单，不混入共享标签条重建逻辑。
mod notes;
mod sections; // Blade/Mesh各分区字段清单与结构动作。
mod widgets; // 动态标题、按钮、字段和只读行的统一视觉构件。 // 基础页可选多行备注与有限滚动视区，不参与资产引用。
#[cfg(test)]
mod tab_snapshot;
#[cfg(test)]
pub(crate) use tab_snapshot::{install_workspace_tab_fixture, set_workspace_tab_fixture_context};

pub(super) use self::document::draft_badge;
use self::document::spawn_editor;
use super::types::{PresetEditorAction, PresetEditorButton, PresetWorkspaceTab, VegetationPresetEditorState};
use bevy::prelude::*;
use feathrise_editor_ui::workspace_tabs::{TabKey, TabWriter};

pub(crate) fn spawn_vegetation_tabs(tabs: &mut TabWriter, state: &VegetationPresetEditorState, active: PresetWorkspaceTab) {
    for tab in &state.tabs {
        let key = PresetWorkspaceTab::Vegetation(tab.id);
        tabs.tab(
            TabKey::Preset(key),
            &tab.draft.descriptor.label,
            tab.draft.needs_save(),
            active == key,
            tab.close_confirmation,
            || (
                PresetEditorButton(PresetEditorAction::ActivatePresetTab(tab.id)),
                PresetEditorButton(PresetEditorAction::ClosePresetTab(tab.id)),
            ),
        );
    }
}

pub(crate) fn spawn_active_vegetation_editor(
    commands: &mut Commands, host: Entity, font: &Handle<Font>, tab: u64, state: &VegetationPresetEditorState,
    gltfs: &Assets<bevy::gltf::Gltf>, gltf_meshes: &Assets<bevy::gltf::GltfMesh>,
) {
    if let Some(draft) = state.active_draft(PresetWorkspaceTab::Vegetation(tab)) {
        // 名称只为实际可见子资产读取，不遍历整个模型。
        spawn_editor(commands, host, font, draft, tab, state, gltfs, gltf_meshes);
    }
}

#[cfg(test)]
mod workbench_tests;
