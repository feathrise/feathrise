//! 场景动画关键帧事务、时间轴和触发区域。
use bevy::prelude::*;

mod keys;
mod timeline;
mod trigger;

pub struct SceneMotionPlugin;

impl Plugin for SceneMotionPlugin {
    fn build(&self, app: &mut App) {
        keys::install(app);
        timeline::install(app);
        trigger::install(app);
    }
}
