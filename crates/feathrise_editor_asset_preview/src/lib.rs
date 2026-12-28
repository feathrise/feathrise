//! 所有宿主共用一个媒体会话。入口提供内容与输入归属，只有完整资源才进入画布。
mod mount;
mod model;
mod subassets;
mod navigation;
mod loading;
mod workspace;

use bevy::{camera::visibility::VisibilitySystems, prelude::*};
use feathrise_editor_core::SceneEditorSystemSet;
use feathrise_editor_domain_api::AssetPreviewLoading;
use feathrise_editor_scene_model::preview::{ImageInput, PreviewStage as Stage};

pub const START_PREVIEW: feathrise_editor_scene_model::preview::StartPreview = feathrise_editor_scene_model::preview::StartPreview(mount::start);

pub struct AssetPreviewPlugin;
impl Plugin for AssetPreviewPlugin {
    fn build(&self, app: &mut App) {
        subassets::install_primitive_checks(app);
        app.insert_resource(START_PREVIEW).init_resource::<ImageInput>()
            .configure_sets(Update, (Stage::Input, Stage::ImageGesture).chain().in_set(SceneEditorSystemSet::Input))
            .add_systems(Update, navigation::control_asset_preview.in_set(Stage::ImageGesture))
            // 先核对标签身份，再恢复目标。热更后重新枚举目录，最后按正式画布更新尺寸。
            .configure_sets(Update, (
                Stage::Activity, Stage::Restore, Stage::Source, Stage::Invalidate, Stage::Catalog,
                Stage::Embedded, Stage::Poll, Stage::View,
            ).chain().in_set(AssetPreviewLoading).in_set(SceneEditorSystemSet::Tasks))
            .add_systems(Update, (
                workspace::restore_navigation.in_set(Stage::Restore),
                subassets::invalidate_model_hot_reload.in_set(Stage::Invalidate),
                subassets::advance_model_catalog.in_set(Stage::Catalog),
                loading::poll_asset_preview_loading.in_set(Stage::Poll),
                navigation::sync_asset_preview_view.in_set(Stage::View),
            ))
        .add_systems(
            PostUpdate,
            (
                // 取景读取已发布包围盒，下一帧再在可见性传播前公开完整模型。
                model::advance_asset_preview_bounds
                    .after(VisibilitySystems::CalculateBounds)
                    .after(VisibilitySystems::VisibilityPropagate),
                model::reveal_asset_preview.in_set(Stage::Reveal).before(VisibilitySystems::VisibilityPropagate),
                model::position_scene_model.in_set(Stage::Position).after(model::reveal_asset_preview).before(TransformSystems::Propagate),
            ),
        )
        .add_systems(Last, model::reclaim_external_preview_roots)
        .add_observer(model::observe_asset_preview_world_ready);
    }
}

#[cfg(feature = "test-support")]
pub mod testing {
    pub use super::{loading::poll_asset_preview_loading, navigation::{control_asset_preview as image_gesture, sync_asset_preview_view}, workspace::restore_navigation};
    pub use super::model::{advance_asset_preview_bounds, observe_asset_preview_world_ready, reveal_asset_preview};
    pub use super::subassets::{advance_model_catalog, invalidate_model_hot_reload, revalidate_primitive_mesh};
}
