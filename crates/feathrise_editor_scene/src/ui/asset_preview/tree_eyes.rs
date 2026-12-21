//! 在场景预览和候选网格挂载后，交由公共树插件同步当前模型的可见性。

use bevy::prelude::*;
pub(crate) use feathrise_editor_scene_model::tree::AssetTreeEyes;
use feathrise_editor_scene_model::tree::eyes::ApplyTreeVisibility;

pub(crate) fn install(app: &mut App) {
    app.configure_sets(PostUpdate, ApplyTreeVisibility
        .after(feathrise_editor_scene_model::preview::PreviewStage::Reveal)
        .after(super::surface_projection::adopt));
}
