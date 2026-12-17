//! 中央工作区的资源由宿主统一注册。标签布局和命中使用编辑器 UI 库的同一实现。

use bevy::prelude::App;
use feathrise_editor_core::{PresetWorkspaceState, WorkspaceDomainState};

pub(super) use feathrise_editor_ui::workspace_tabs::{spawn_preset_tab, tab_list_node};

pub(crate) fn init(app: &mut App) {
    app.init_resource::<PresetWorkspaceState>()
        .init_resource::<WorkspaceDomainState>();
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::{ecs::system::RunSystemOnce, prelude::*};
    use feathrise_editor_core::{PresetWorkspaceTab, edit_shared_workspace};

    #[test]
    fn workspace_switches_without_vegetation_and_skips_unchanged_extension_calls() {
        let mut app = App::new();
        init(&mut app);
        let world = app.world_mut();
        world.clear_trackers();
        world
            .run_system_once(|mut state: ResMut<PresetWorkspaceState>| {
                edit_shared_workspace(&mut state, |_| {});
            })
            .unwrap();
        assert!(!world.resource_ref::<PresetWorkspaceState>().is_changed());
        world
            .run_system_once(|mut state: ResMut<PresetWorkspaceState>| {
                edit_shared_workspace(&mut state, |workspace| {
                    workspace.active_tab = PresetWorkspaceTab::Document;
                    workspace.touch_ui();
                });
            })
            .unwrap();
        let workspace = world.resource_ref::<PresetWorkspaceState>();
        assert!(workspace.is_changed());
        assert_eq!(workspace.active_tab, PresetWorkspaceTab::Document);
        assert_eq!(workspace.ui_revision, 2);
        assert!(!world.contains_resource::<crate::ui::vegetation_preset_editor::VegetationPresetEditorState>());
    }
}
