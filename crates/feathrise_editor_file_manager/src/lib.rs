//! 固定文件栏和浮动文件窗口共用工程文件服务。宿主只负责编辑器焦点与作者操作交接。
mod browser;
#[cfg(feature = "test-support")]
pub mod fixed;
#[cfg(not(feature = "test-support"))]
mod fixed;
mod context_menu;
#[cfg(feature = "test-support")]
pub mod input;
#[cfg(not(feature = "test-support"))]
mod input;
mod presentation;
#[cfg(feature = "test-support")]
pub mod shortcuts;
#[cfg(not(feature = "test-support"))]
mod shortcuts;
mod scene;

use bevy::prelude::*;
use feathrise_editor_thumbnails_model::{SharedDemandSet, SharedThumbnailDemand};
use feathrise_editor_core::SceneEditorSystemSet;
use feathrise_editor_file_manager_model::{
    WindowPoll, WindowStart, WindowPresentation, browser::BrowserSessions, resources::{FileManagerState, FixedFileSelection},
};

#[cfg(feature = "test-support")]
pub mod scan;
#[cfg(not(feature = "test-support"))]
mod scan;

pub struct FileManagerPlugin;

impl Plugin for FileManagerPlugin {
    fn build(&self, app: &mut App) {
        input::install(app);
        fixed::install(app);
        shortcuts::install(app);
        app.init_resource::<FileManagerState>()
            .init_resource::<FixedFileSelection>()
            .init_resource::<BrowserSessions>()
            .add_systems(Update, (scan::poll.in_set(WindowPoll), scan::start.in_set(WindowStart))
                .chain().in_set(SceneEditorSystemSet::Tasks))
            .add_systems(Update, (
                scene::mount, presentation::sync, browser::scene::row_extras,
                browser::presentation::sync_rows, browser::presentation::sync_toolbar,
                browser::presentation::sync_popup,
            ).chain().in_set(WindowPresentation).in_set(SceneEditorSystemSet::Presentation))
            .add_systems(PostUpdate, context_menu::place
                .after(bevy::ui::widget::measure_text_system).before(bevy::ui::UiSystems::Layout))
            // 空工作台也能选择工程，只有完整作者会话才装配缩略图烘焙和地表预设。
            .add_systems(Update, browser::presentation::demand
                .run_if(resource_exists::<SharedThumbnailDemand>)
                .before(SharedDemandSet).in_set(SceneEditorSystemSet::Tasks))
            .add_systems(Update, browser::presentation::sync_surface_textures
                .run_if(resource_exists::<SharedThumbnailDemand>)
                .after(feathrise_editor_core::PresetWorkspaceRebuildSet)
                .in_set(SceneEditorSystemSet::Presentation));
    }
}
