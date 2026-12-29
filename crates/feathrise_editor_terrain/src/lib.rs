//! 独立编辑器与 F12 共用的多地形作者后端，不持有第二份活动画布。
mod documents;
mod ground;
mod height;
mod jobs;
mod objects;
mod sculpt;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

use bevy::prelude::*;
use feathrise_editor_scene_queries::terrain::TerrainTools;
#[cfg(feature = "test-support")]
pub use sculpt::edit;

pub const TERRAIN_TOOLS: TerrainTools = TerrainTools {
    ground: &feathrise_editor_scene_queries::terrain_ground::GroundOperations::new::<feathrise_scene_queries::TerrainObjectRaySnapshot>(),
    height: height::start,
    trace: ground::trace,
    follow_portals: ground::follow_portals,
    prepare: jobs::prepare,
    load: documents::load,
    load_vegetation: documents::load_vegetation,
    plan_save: documents::plan_save,
};

pub struct TerrainEditorPlugin;

impl Plugin for TerrainEditorPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(TERRAIN_TOOLS);
    }
}
