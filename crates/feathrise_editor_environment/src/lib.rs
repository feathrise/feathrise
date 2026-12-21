//! 工程方案和场景共用的环境回显、模拟控件与天空预览。场景会话只提交已核对身份的环境输入。

mod cards;
mod controls;
mod helpers;
mod inspector;
pub mod preview;
mod systems;
mod types;

use bevy::prelude::*;
use feathrise_editor_scene_model::environment::{EnvironmentPresentation, EnvironmentSetup};

#[cfg(feature = "test-support")]
pub use {
    cards::sync_profile_cards,
    controls::{setup_world_environment_controls, setup_world_environment_slider_layout},
    inspector::sync_inspector,
    systems::sync_editor_environment_text,
};

pub struct EnvironmentPlugin;

impl Plugin for EnvironmentPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, (
            controls::setup_world_environment_controls,
            controls::setup_world_environment_slider_layout,
        ).chain().in_set(EnvironmentSetup))
        .add_systems(Update, (
            systems::sync_editor_environment_text,
            inspector::sync_inspector,
            cards::sync_profile_cards,
        ).chain().in_set(EnvironmentPresentation));
        preview::install(app);
    }
}
