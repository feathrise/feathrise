//! 多窗口复用工程资产浏览的目录、属性、片段、缩略图与导航服务，路径与历史仍归文件窗口。

mod components;
mod control;
mod presentation;
pub(super) mod resources;
mod scene;
mod services;
mod types;

pub(crate) use components::{BrowserButton, BrowserNavigate};
#[cfg(feature = "validation")]
pub(crate) use components::{BrowserChoice, BrowserOverlay, ClipExpander, RowHint};
#[cfg(feature = "validation")]
pub(crate) use types::BrowserAction;
pub(crate) use resources::BrowserSessions;
pub(crate) use types::BrowserFilter;
pub(super) use scene::spawn_toolbar;

use bevy::prelude::*;

#[derive(SystemSet, Debug, Clone, Copy, Hash, PartialEq, Eq)]
pub(crate) struct BrowserInput;

pub(super) fn install_windows(app: &mut App) {
    app.init_resource::<BrowserSessions>().add_message::<BrowserNavigate>()
        .add_systems(Update, (services::yield_to_sidebar, control::control, services::scroll).chain()
            .after(super::FileManagerInput)
            .before(crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard)
            .in_set(BrowserInput).in_set(crate::SceneEditorSystemSet::Input))
        .add_systems(Update, services::mount.before(super::scene::mount).in_set(crate::SceneEditorSystemSet::Presentation))
        .add_systems(Update, (scene::row_extras, presentation::sync_rows, presentation::sync_toolbar, presentation::sync_popup).chain()
            .after(super::presentation::sync).in_set(crate::SceneEditorSystemSet::Presentation));
}

pub(super) fn install_author_tools(app: &mut App) {
    app.add_systems(Update, control::select.after(control::control).before(services::scroll)
            .in_set(BrowserInput).in_set(crate::SceneEditorSystemSet::Input))
        .add_systems(Update, presentation::demand
            .before(crate::ui::asset_thumbnails::SharedDemandSet)
            .in_set(crate::SceneEditorSystemSet::Tasks))
        .add_systems(Update, presentation::sync_surface_textures
            .after(crate::ui::vegetation_preset_editor::PresetWorkspaceRebuildSet)
            .in_set(crate::SceneEditorSystemSet::Presentation));
}
