//! 宿主安装一次场景历史执行器，每个打开的场景只保留自己的命令和游标。
mod budget;
mod order;
mod portal;
mod replay;

use bevy::prelude::*;
use feathrise_editor_scene_model::history::SceneHistory;

pub struct SceneHistoryPlugin;

pub const HISTORY: SceneHistory = SceneHistory {
    prune: budget::prune,
    portal: portal::apply,
    admit: replay::admit,
    water_stroke: replay::apply_water_stroke_diffs,
    merge: order::merge,
};

impl Plugin for SceneHistoryPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(HISTORY);
    }
}

#[cfg(any(test, feature = "test-support"))]
pub use {
    budget::{MAX_RETAINED_WATER_COMMANDS, prefix},
    replay::apply_water_stroke_diffs,
};
