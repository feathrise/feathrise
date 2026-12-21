//! 原工作台的工程页面挂载点与输入边界；宿主页不拥有或重建任何作者文档。

use bevy::prelude::*;

pub use feathrise_editor_scene_model::workbench::{WorkbenchDocumentTabs, WorkbenchCentralPageHost, WorkbenchSettingsBody, WorkbenchHostTabs, WorkbenchHostPageState};

/// 仅正式宿主安装；原一体入口没有该插件时，原界面与输入路径不变。
pub struct WorkbenchHostPagesPlugin;

pub use feathrise_editor_workbench::host_pages::WorkbenchHostPageInput;

impl Plugin for WorkbenchHostPagesPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(feathrise_editor_workbench::host_pages::HostPagesPlugin)
            .configure_sets(Update, WorkbenchHostPageInput.before(crate::SceneEditorSystemSet::Input))
            .add_systems(
                Update,
                observe_native_navigation
                    .after(crate::SceneEditorSystemSet::Input)
                    .before(crate::SceneEditorSystemSet::Presentation),
            );

        if !app.is_plugin_added::<crate::SceneEditorPlugin>() {
            // 无工程的工作台仍使用原设置窗口与字段，不安装会写仓库settings.json的游戏保存插件。
            // 按钮改偏好后必须由唯一原设置系统写入真正UiScale；该插件只同步固定资源，没有落盘IO。
            if !app.is_plugin_added::<feathrise_editor_core::EditorSettingsPlugin>() {
                app.add_plugins(feathrise_editor_core::EditorSettingsPlugin);
            }
            app.init_resource::<feathrise_editor_core::EditorSettings>()
                .init_resource::<super::WorkbenchSettingsAccess>()
                .add_systems(
                    Update,
                    super::settings_access::prepare
                        .after(feathrise_editor_ui::update_editor_button_clicks)
                        .before(crate::SceneEditorSystemSet::Input)
                        .before(super::WorkbenchUiSet::Update),
                )
                .add_systems(
                    Update,
                    (
                        crate::ui::editor_settings::handle_settings_input,
                        crate::ui::editor_settings::setup_snap_inputs,
                        crate::ui::editor_settings::setup_mesh_lod_inputs,
                        crate::ui::editor_settings::setup_wheel_scroll_input,
                        crate::ui::editor_settings::handle_snap_inputs,
                        crate::ui::editor_settings::handle_mesh_lod_inputs,
                        crate::ui::editor_settings::handle_wheel_scroll_input,
                        crate::ui::editor_settings::scroll_settings_body,
                        crate::ui::shortcut_settings::scroll_shortcut_settings,
                    )
                        .chain()
                        .in_set(crate::SceneEditorSystemSet::Input),
                )
                .add_systems(
                    PostUpdate,
                    (
                        crate::ui::editor_settings::sync_settings_panel,
                        crate::ui::editor_settings::sync_snap_inputs,
                        crate::ui::editor_settings::sync_mesh_lod_inputs,
                        crate::ui::editor_settings::sync_wheel_scroll_input,
                        crate::ui::shortcut_settings::sync_shortcut_settings_panel,
                    )
                        .before(bevy::ui::UiSystems::Prepare),
                )
                .add_systems(
                    Update,
                    crate::ui::ime::sync_scene_editor_ime
                        .after(crate::SceneEditorSystemSet::Presentation),
                )
                .add_systems(
                    PostUpdate,
                    super::settings_access::present
                        .after(crate::ui::editor_settings::sync_settings_panel)
                        .after(crate::ui::editor_settings::sync_mesh_lod_inputs)
                        .after(crate::ui::editor_settings::sync_wheel_scroll_input)
                        .after(crate::ui::shortcut_settings::sync_shortcut_settings_panel)
                        .before(bevy::ui::UiSystems::Prepare),
                );
        }
    }
}

#[cfg(test)]
#[path = "host_pages_scale_tests.rs"]
mod scale_tests;

#[cfg(test)]
#[path = "host_layout_tests.rs"]
mod layout_tests;

fn observe_native_navigation(
    workspace: Res<feathrise_editor_core::PresetWorkspaceState>,
    editor: Res<crate::resources::SceneEditorState>,
    mut previous: Local<Option<(feathrise_editor_core::PresetWorkspaceTab, bool)>>,
    mut state: ResMut<WorkbenchHostPageState>,
) {
    let current = (workspace.active_tab, editor.scene_transition_in_progress);
    if let Some(before) = *previous {
        // 原侧栏打开预设或发起切换场景，同样激活原文档；纯后台标签摘要刷新不抢走开始页。
        if state.active && (before.0 != current.0 || (!before.1 && current.1)) {
            state.active = false;
            state.native_tab_revision = state.native_tab_revision.wrapping_add(1);
        }
    }
    *previous = Some(current);
}
