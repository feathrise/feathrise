//! 地表标签是稳定宿主构件；复杂正文在独立实现库构造。
use super::{components::*, resources::SurfacePresetEditorState, types::*};
use feathrise_editor_core::PresetWorkspaceTab;
use feathrise_editor_ui::workspace_tabs::{TabKey, TabWriter};

pub fn spawn_surface_tabs(
    tabs: &mut TabWriter,
    state: &SurfacePresetEditorState,
    active_tab: PresetWorkspaceTab,
) {
    for tab in &state.tabs {
        let key = PresetWorkspaceTab::Surface(tab.id);
        tabs.tab(
            TabKey::Preset(key),
            &format!("地表·{}", tab.draft.descriptor.label),
            tab.draft.dirty(),
            active_tab == key,
            tab.close_confirmation,
            || (
                SurfacePresetButton(SurfacePresetAction::ActivateTab(tab.id)),
                SurfacePresetButton(SurfacePresetAction::CloseTab(tab.id)),
            ),
        );
    }
}
