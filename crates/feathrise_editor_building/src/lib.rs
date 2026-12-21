//! 建筑预设、院落几何和地基整平。场景按同一修订提交实例与地形历史。

mod catalog;
mod courtyard;
mod fields;
mod leveling;
mod sparse_leveling;
pub use wall::PLANNER as WALL_PLANNER;
mod wall;

use bevy::prelude::{App, Plugin};
use feathrise_editor_building_model::BuildingOperations;

pub const FOUNDATIONS: feathrise_editor_scene_model::foundation::BuildingFoundations =
    feathrise_editor_scene_model::foundation::BuildingFoundations {
        level_mesh: leveling::build_leveling,
        grid_bounds: sparse_leveling::grid_bounds,
        level_sparse: sparse_leveling::build,
    };

pub const OPERATIONS: BuildingOperations = BuildingOperations {
    commit_text: fields::commit_text,
    commit_number: fields::commit_number,
    mutate_catalog: |asset, mutation| catalog::CATALOG.mutate(asset, mutation),
    write_catalog: |root, baseline, mutation, revision, tab| {
        catalog::CATALOG.write(root, baseline, mutation, revision, tab)
    },
    preset_from_placements: courtyard::preset_from_placements,
    instantiate_preset: courtyard::instantiate_preset,
    transform_group: courtyard::transform_group,
    write_courtyard: catalog::write_courtyard,
};

pub struct BuildingEditorPlugin;

impl Plugin for BuildingEditorPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(OPERATIONS).insert_resource(FOUNDATIONS).insert_resource(WALL_PLANNER);
    }
}
