//! 独立编辑器的作者投影与试玩交接。只消费原作者发布的数据，工程运行和通信由宿主负责。
use bevy::prelude::*;

pub mod embedded_author_preview;
pub mod embedded_overlay;
pub mod embedded_placement_preview;
pub mod embedded_scene_tree;
pub mod embedded_snapshot;
pub mod embedded_surface_trail;
pub mod embedded_tools;
pub mod embedded_vegetation;
mod play;

pub use play::{cancel_waiting_saved_play, set_embedded_playing, viewport_projection};
#[cfg(feature = "test-support")]
pub use play::install as install_play;

/// 只在独立工程工作台安装。RPG 作者模式和无工程工作台不创建预览任务。
pub struct EmbeddedPreviewPlugin;

impl Plugin for EmbeddedPreviewPlugin {
    fn build(&self, app: &mut App) {
        play::install(app);
        app.add_plugins((
            embedded_snapshot::SnapshotCapturePlugin,
            embedded_vegetation::VegetationPreviewPlugin,
            embedded_author_preview::AuthorPreviewPlugin,
            embedded_surface_trail::SurfaceTrailPreviewPlugin,
        ));
        embedded_placement_preview::install(app);
        embedded_overlay::install(app);
        embedded_scene_tree::install(app);
    }
}
