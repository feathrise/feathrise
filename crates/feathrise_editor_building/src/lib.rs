//! 建筑预设与院落几何业务。宿主仅注入操作表，输入和文件任务仍由原场景系统调度。

mod catalog;
mod courtyard;
mod fields;

use bevy::prelude::{App, Plugin};
use feathrise_editor_building_model::BuildingOperations;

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
        app.insert_resource(OPERATIONS);
    }
}
