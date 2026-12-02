//! 世界Y旋转圆环的实际投影、固定线段拾取与相对角度；不读取Mesh或场景层级。

use super::{constants::{ROTATION_MIN_THICKNESS, ROTATION_RADIUS_FRACTION}, math::MoveCamera};
use feathrise_editor_animation_model::gizmo::{MoveConstraint, RotationRing, angle_between_on_axis, snapped_rotation_delta};
use bevy::prelude::*;

pub(crate) fn rotation_ring(camera: MoveCamera, origin: Vec3) -> Option<RotationRing> {
    let radius = camera.handle_length(origin)? * ROTATION_RADIUS_FRACTION;
    RotationRing::new(*camera, origin, MoveConstraint::Y, radius, ROTATION_MIN_THICKNESS)
}

pub(crate) fn pick_rotation(camera: MoveCamera, origin: Vec3, normalized: Vec2) -> bool {
    let Some((ring, center)) = rotation_ring(camera, origin).zip(camera.logical_point(origin)) else { return false; };
    ring.hit_distance(normalized * camera.size * camera.inverse_scale, center).is_some()
}

#[cfg(test)]
pub(crate) fn yaw_direction(degrees: f32) -> Vec3 {
    let angle = degrees.to_radians();
    Vec3::new(angle.cos(), 0.0, -angle.sin()) // 与Quat::from_rotation_y同向，不能用XZ的常规atan2把拖动方向反过来。
}

pub(crate) fn rotation_yaw(
    before: f32,
    origin: Vec3,
    grabbed: Vec3,
    current: Vec3,
    step_degrees: f32,
) -> Option<f32> {
    let start = (grabbed - origin).xz();
    let end = (current - origin).xz();
    if !before.is_finite()
        || !start.is_finite()
        || !end.is_finite()
        || start.length_squared() <= f32::EPSILON
        || end.length_squared() <= start.length_squared() * 0.0025
    {
        return None;
    } // 接近轴心时方向不确定，保留上次预览但不准松手采用。
    let delta = angle_between_on_axis(Vec3::Y, grabbed - origin, current - origin)?;
    let yaw = before + snapped_rotation_delta(delta.to_degrees(), before, step_degrees);
    yaw.is_finite().then(|| yaw.rem_euclid(360.0)) // 整圈等价；跨±180°不翻转，也不需要积累任务或历史。
}
