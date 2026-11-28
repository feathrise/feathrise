//! 场景范围转换；三维相机和取景统一使用公共视口数学。

use bevy::prelude::*;
#[cfg(test)]
use feathrise_editor_core::viewport::EditorView;

pub(crate) use feathrise_editor_core::viewport::{MAX_EXTENT_METERS, framing_extent, orbit_angles_from_view};
#[cfg(test)]
pub(crate) use feathrise_editor_core::viewport::{
    PERSPECTIVE_FOV_RADIANS, focus_plane_height, navigation_axes, orthographic_projection,
    orthographic_transform, perspective_transform,
};

// 场景双击定位沿用原有 8m 工作范围；公共相机仍可按模型实际尺寸放大细节。
pub(crate) const MIN_EXTENT_METERS: f32 = 8.0;

/// 场景清单的水平范围和高度量程转换为公共三维包围盒。
pub(super) fn scene_scene_frame(
    horizontal_center: Vec2,
    horizontal_size: Vec2,
    base_height: f32,
    height_scale: f32,
) -> (Vec3, Vec3) {
    let terrain_end = base_height + height_scale;
    let lower_y = base_height.min(terrain_end);
    let upper_y = base_height.max(terrain_end);
    (
        Vec3::new(horizontal_center.x, (lower_y + upper_y) * 0.5, horizontal_center.y),
        Vec3::new(horizontal_size.x.abs() * 0.5, (upper_y - lower_y) * 0.5, horizontal_size.y.abs() * 0.5),
    )
}

#[cfg(test)]
#[path = "camera_math_tests.rs"]
mod tests;
