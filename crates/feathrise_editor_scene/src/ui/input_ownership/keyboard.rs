//! 键盘输入优先交给模态、组合输入和当前字段。业务快捷键只消费允许的动作。

use super::EditorModals;
use crate::{
    authoring::WaterNetworkEditState,
    game_authoring::scene_interaction::SceneInteractionState,
    resources::{SceneEditorNumericScrubMouseGuard, SceneEditorState},
    ui::{
        building_presets::BuildingPresetEditorState,
        file_manager::FileManagerState,
        surface_preset_editor::SurfacePresetEditorState,
        vegetation_preset_editor::VegetationPresetEditorState,
        water_preset_editor::{WaterNumericField, WaterPresetButton, WaterPresetEditorState},
    },
};
use bevy::{ecs::system::SystemParam, prelude::*};
use feathrise_editor_core::PresetWorkspaceTab;
use feathrise_editor_input::keyboard::{FieldOwner, NativeFocus};
pub(crate) use feathrise_editor_input::keyboard::Shortcuts;

pub(crate) use feathrise_editor_scene_model::input::TextEscape;

/// 原生文本、公共数值框和领域编辑器都能拥有输入。只查询当前焦点实体，不遍历表单。
#[derive(SystemParam)]
pub(crate) struct FieldFocus<'w, 's> {
    native: NativeFocus<'w, 's>,
    domain: Option<Res<'w, SceneInteractionState>>,
    vegetation: Option<Res<'w, VegetationPresetEditorState>>,
    surface: Option<Res<'w, SurfacePresetEditorState>>,
    water: Option<Res<'w, WaterPresetEditorState>>,
    building: Option<Res<'w, BuildingPresetEditorState>>,
}

impl FieldFocus<'_, '_> {
    fn owner(&self) -> FieldOwner {
        let domain = self.domain.as_ref().is_some_and(|state| state.text_input_active)
            || self.vegetation.as_ref().is_some_and(|state| state.text_input_active())
            || self.surface.as_ref().is_some_and(|state| state.text_input_active())
            || self.building.as_ref().is_some_and(|state| state.text_input_active());
        self.native.owner(domain, self.water.as_ref().is_some_and(|state| state.text_input_active()))
    }

    pub(crate) fn occupied(&self) -> bool {
        !matches!(self.owner(), FieldOwner::Free)
    }
}

#[derive(SystemParam)]
pub(crate) struct ShortcutGate<'w, 's> {
    modals: EditorModals<'w>,
    fields: FieldFocus<'w, 's>,
    mouse: Res<'w, SceneEditorNumericScrubMouseGuard>,
    files: Option<Res<'w, FileManagerState>>,
    documents: Option<Res<'w, crate::ui::asset_preview::DocumentState>>,
    tool_labels: Option<Res<'w, crate::game_authoring::DomainToolLabels>>,
    sidebar: Option<Res<'w, crate::ui::sidebars::SceneEditorSidebarState>>,
    network: Option<Res<'w, WaterNetworkEditState>>,
    water_numbers: Query<'w, 's, &'static WaterNumericField>,
    water_fields: Query<'w, 's, (), With<WaterPresetButton>>,
}

impl ShortcutGate<'_, '_> {
    pub(crate) fn document_owns_shortcuts(&self) -> bool {
        self.documents.as_ref().is_some_and(|state| state.owns_shortcuts())
    }

    pub(crate) fn local_owner(&self) -> bool {
        self.document_owns_shortcuts()
            || self.sidebar.as_ref().zip(self.tool_labels.as_ref()).is_some_and(|(sidebar, labels)| {
                matches!(sidebar.left, crate::ui::sidebars::EditorLeftSidebarTab::Domain(id)
                    if labels.0.contains_key(id) && sidebar.tool_page_visible(sidebar.left))
            })
    }

    pub(crate) fn allowed(&self, editor: &SceneEditorState, tab: PresetWorkspaceTab) -> Option<Shortcuts> {
        if self.modals.blocks_background(editor) || self.modals.deletion_busy()
            || self.files.as_ref().is_some_and(|state| state.owns_keyboard())
            || self.network.as_ref().is_some_and(|state| state.dragging())
            || editor.water_level_input_target.is_some()
        {
            return None;
        }
        self.fields.owner().shortcuts(
            self.mouse.blocked(),
            |entity| self.water_numbers.get(entity).is_ok_and(|binding| tab == PresetWorkspaceTab::Water(binding.tab)),
            |focus| matches!(tab, PresetWorkspaceTab::Water(_)) && focus.is_none_or(|id| self.water_fields.contains(id)),
        )
    }
}
