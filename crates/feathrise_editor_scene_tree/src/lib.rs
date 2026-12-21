//! 场景与文件共用的对象树行、层级和定位。
use bevy::prelude::*;

mod rows;
mod asset;
mod eyes;
mod layers;
mod menu;
mod search;

#[cfg(feature = "test-support")]
pub use {
    asset::projection as asset_projection_for_test,
    layers::install as install_layer_visibility_for_test,
    menu::setup as setup_menu_for_test,
    rows::spawn_gltf_browser_rows as setup_rows_for_test,
};

pub struct SceneTreePlugin;

impl Plugin for SceneTreePlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(asset::projection());
        rows::install(app);
        eyes::install(app);
        layers::install(app);
        menu::install(app);
        search::install(app);
    }
}
