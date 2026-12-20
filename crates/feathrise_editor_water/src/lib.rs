//! 静水笔刷和水域预设业务。宿主仅注入操作表，输入和文件任务仍由原场景系统调度。

mod catalog;
mod fields;
mod paint;
mod preview;

use bevy::prelude::{App, Plugin};
use feathrise_editor_water_model::WaterOperations;

pub const OPERATIONS: WaterOperations = WaterOperations {
    paint_segment: paint::paint_segment,
    preview_mesh: preview::build_preview_water_mesh,
    commit_field: fields::commit_field,
    mutate_catalog: |asset, mutation| catalog::CATALOG.mutate(asset, mutation),
    write_catalog: |root, baseline, mutation, revision, tab| {
        catalog::CATALOG.write(root, baseline, mutation, revision, tab)
    },
};

pub struct WaterEditorPlugin;

impl Plugin for WaterEditorPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(OPERATIONS);
    }
}
