//! F12固定底栏、真实操作回执与非模态完整诊断，不拥有保存或加载事务。

mod helpers;
mod inputs;
pub(crate) mod save_files;
mod systems;

use feathrise_editor_workbench::status_bar::{self, components, resources, types};
pub(crate) use resources::EditorStatusBarState;
pub(crate) use components::PanelStatusText;
#[cfg(any(test, feature = "validation"))]
pub(crate) use components::StatusPopup;
pub(super) use status_bar::popup;

/// 加载组件归属场景切换，与普通底栏共用原来的单行空间。
pub(super) fn footer() -> impl Scene {
    status_bar::footer(super::scene_loading::scene_loading_panel)
}

#[cfg(feature = "validation")]
pub(super) use {components::{StatusButton, StatusText}, types::{StatusAction, StatusTextRole}};
#[cfg(feature = "validation")]
pub(super) use status_bar::file_receipts::ITEMS_PER_PAGE;

use bevy::prelude::*;

pub(crate) fn install(app: &mut App) {
    app.init_resource::<EditorStatusBarState>()
        .init_resource::<Clipboard>()
        .add_systems(
            PreUpdate,
            systems::track_pointer.after(bevy::ui::ui_focus_system),
        )
        .add_systems(
            Update,
            systems::control_details
                .in_set(crate::SceneEditorSystemSet::Input)
                .after(feathrise_editor_ui::EditorUiSystemSet::NumericInput)
                .after(crate::scene_browser::handle_scene_browser_input)
                .before(
                    super::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard,
                ),
        )
        .add_systems(
            PostUpdate,
            (systems::hide_panel_status_texts, systems::observe_status, save_files::request, systems::sync_popup_layout, systems::sync_presentation)
                .chain()
                .after(feathrise_editor_ui::feedback::PanelStatusProjection)
                .before(bevy::ui::UiSystems::Prepare)
                .before(bevy::camera::visibility::VisibilitySystems::VisibilityPropagate),
        );
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod layout_tests;

#[cfg(test)]
mod gpu_tests;

#[cfg(test)]
pub(crate) mod feedback_tests;
