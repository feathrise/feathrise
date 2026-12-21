//! 取景实例和工具栏共用渲染风摆开关。
use bevy::{ecs::world::EntityRef, prelude::*};
use feathrise_environment::vegetation::VegetationPlugin;

// 新 SDK 的固有方法接管相机标记。公开锁中的旧版本返回空 Bundle 和 None，工具栏据此禁用风摆。
#[allow(dead_code)]
trait LegacyWindPreview {
    fn author_wind_preview(_: bool) {}
    fn author_wind_preview_playing(_: EntityRef<'_>) -> Option<bool> { None }
}

impl LegacyWindPreview for VegetationPlugin {}

pub fn author_wind_preview(playing: bool) -> impl Bundle {
    VegetationPlugin::author_wind_preview(playing)
}

pub fn author_wind_preview_playing(camera: EntityRef<'_>) -> Option<bool> {
    VegetationPlugin::author_wind_preview_playing(camera)
}
