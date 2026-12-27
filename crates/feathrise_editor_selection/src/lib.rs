//! 统一场景选择的点击、取景和描边索引。
pub mod sparse;
pub mod snapping;
mod layer_query;
mod gameplay;
mod candidates;
pub mod multi;
use bevy::prelude::*;
use feathrise_editor_scene_model::selection::framing::SparseBounds;

pub struct SelectionPlugin;
impl Plugin for SelectionPlugin {
    fn build(&self, app: &mut App) {
        candidates::install(app);
        multi::install(app);
        app.insert_resource(snapping::OPERATIONS);
        app.insert_resource(feathrise_editor_scene_queries::layer_query::LayerQuery(layer_query::schedule));
        app.insert_resource(SparseBounds(sparse::bounds));
    }
}
