//! 多窗口复用工程资产浏览的目录、属性、片段、缩略图与导航服务，路径与历史仍归文件窗口。

use feathrise_editor_file_manager_model::browser::{components, types};
pub(super) use feathrise_editor_file_manager_model::browser::resources;
mod control;
mod services;

pub(crate) use components::BrowserNavigate;
#[cfg(feature = "validation")]
pub(crate) use components::{BrowserButton, BrowserChoice, BrowserOverlay, ClipExpander, RowHint};
#[cfg(feature = "validation")]
pub(crate) use types::BrowserAction;
pub(crate) use resources::BrowserSessions;
#[cfg(any(test, feature = "validation"))]
pub(crate) use types::BrowserFilter;

use bevy::prelude::*;

#[derive(SystemSet, Debug, Clone, Copy, Hash, PartialEq, Eq)]
pub(crate) struct BrowserInput;

pub(super) fn install_windows(app: &mut App) {
    app.add_message::<BrowserNavigate>()
        .add_systems(Update, (services::yield_to_sidebar, control::control, services::scroll).chain()
            .after(super::FileManagerInput)
            .before(crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard)
            .in_set(BrowserInput).in_set(crate::SceneEditorSystemSet::Input))
        .add_systems(Update, services::mount
            .in_set(feathrise_editor_documents_model::project_search::SearchStage::Mount)
            .before(feathrise_editor_file_manager_model::WindowPresentation)
            .in_set(crate::SceneEditorSystemSet::Presentation));
}

pub(super) fn install_author_tools(app: &mut App) {
    app.add_systems(Update, control::select.after(control::control).before(services::scroll)
            .in_set(BrowserInput).in_set(crate::SceneEditorSystemSet::Input));
}
