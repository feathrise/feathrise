//! 传送点方向派生、列表、世界文字与已保存预览交接。
use bevy::prelude::*;
use feathrise_editor_core::SceneEditorSystemSet;
use feathrise_editor_scene_model::portals::{PortalBadgeSetup, PortalPreviewCleanup, PortalViewportVisible};

mod badge;
mod direction;
mod handoff;
mod labels;
mod lists;

#[cfg(feature = "test-support")]
pub use lists::install as install_lists_for_test;

pub struct PortalsPlugin;

impl Plugin for PortalsPlugin {
    fn build(&self, app: &mut App) {
        lists::install(app);
        app.init_resource::<PortalViewportVisible>()
            .insert_resource(direction::worker())
            .add_systems(Update, badge::setup_selected_portal_badge
                .in_set(PortalBadgeSetup).in_set(SceneEditorSystemSet::Cursor))
            .add_systems(Update, handoff::cleanup_saved_portal_previews
                .in_set(PortalPreviewCleanup).in_set(SceneEditorSystemSet::Tasks))
            .add_systems(PostUpdate, labels::sync_editor_portal_labels
                .before(bevy::transform::TransformSystems::Propagate)
                .before(bevy::camera::visibility::VisibilitySystems::VisibilityPropagate));
    }
}
