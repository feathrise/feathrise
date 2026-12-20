//! 世界 Y 旋转环的命中与拖动共用公共手柄。

pub(crate) use feathrise_editor_animation_model::gizmo::handles::{pick_rotation, rotation_ring, rotation_yaw};

#[cfg(test)]
pub(crate) fn yaw_direction(degrees: f32) -> bevy::prelude::Vec3 {
    let angle = degrees.to_radians();
    bevy::prelude::Vec3::new(angle.cos(), 0.0, -angle.sin()) // 与Quat::from_rotation_y同向，不能用XZ的常规atan2把拖动方向反过来。
}
