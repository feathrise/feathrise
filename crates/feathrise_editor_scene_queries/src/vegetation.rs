//! 已准备的密度图只由植被执行插件发布给 SDK 的正式草稿。
use bevy::prelude::*;
use feathrise_editor_scene_model::vegetation::preview::{LiveBladeDensityState, PreviewFrame};
use feathrise_scene::DynamicBladeDraft;

#[derive(Resource)]
pub struct VegetationPublisher {
    pub sync: fn(
        &mut LiveBladeDensityState,
        PreviewFrame<'_>,
        &AssetServer,
        &mut Assets<Image>,
        &mut DynamicBladeDraft,
    ),
}
