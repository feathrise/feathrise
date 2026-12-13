//! 场景摆放只适配手柄身份、局部坐标基与记录允许的比例范围。

use super::{math::MoveCamera, types::{MoveAxis, MoveHandle}};
use bevy::prelude::*;
use feathrise_editor_animation_model::gizmo::scale::{self, ScaleGesture, ScaleGizmo, ScaleMode, ScaleTarget};
use feathrise_scene_content::{MAX_SCENE_PLACEMENT_SCALE, MIN_SCENE_PLACEMENT_SCALE};

pub(super) use scale::UNIFORM_SCALE_RADIUS;
pub(crate) use feathrise_editor_animation_model::gizmo::group_scale_factor;

pub(super) fn frame_scale_basis(degrees: [f32; 3]) -> Mat3 {
    let [x, y, z] = degrees.map(f32::to_radians);
    Mat3::from_quat(Quat::from_euler(EulerRot::XYZ, x, y, z))
}

impl From<ScaleTarget> for MoveHandle {
    fn from(target: ScaleTarget) -> Self {
        match target {
            ScaleTarget::Uniform => Self::UniformScale,
            ScaleTarget::Axis(axis) => Self::AxisScale(axis),
            ScaleTarget::Plane(plane) => Self::PlaneScale(plane),
        }
    }
}

pub(super) fn scale_gizmo(camera: MoveCamera, origin: Vec3, basis: Mat3, combined: bool) -> Option<ScaleGizmo> {
    ScaleGizmo::new(*camera, origin, basis, if combined { ScaleMode::Combined } else { ScaleMode::Full })
}

#[cfg(any(test, feature = "validation"))]
pub(super) fn pick_scale_handle(camera: MoveCamera, origin: Vec3, basis: Mat3, cursor: Vec2, combined: bool) -> Option<MoveHandle> {
    scale_gizmo(camera, origin, basis, combined)?.pick(*camera, cursor).map(MoveHandle::from)
}

pub(crate) fn pick_scale(camera: MoveCamera, origin: Vec3, cursor: Vec2) -> bool {
    scale::pick_center(*camera, origin, cursor)
}

pub(super) fn scale_values(
    camera: MoveCamera, origin: Vec3, basis: Mat3, start: Vec2, cursor: Vec2,
    handle: MoveHandle, before: [f32; 3], step: f32,
) -> Option<[f32; 3]> {
    let scale = Vec3::from_array(before);
    if !scale.is_finite()
        || scale.min_element() < MIN_SCENE_PLACEMENT_SCALE
        || scale.max_element() > MAX_SCENE_PLACEMENT_SCALE
    {
        return None;
    }
    let axes = MoveAxis::ALL.into_iter().filter(|axis| handle.scales_axis(*axis));
    let bounds = axes.clone().fold((0.0_f32, f32::INFINITY), |(min, max), axis| {
        let value = before[axis.index()];
        (min.max(MIN_SCENE_PLACEMENT_SCALE / value), max.min(MAX_SCENE_PLACEMENT_SCALE / value))
    });
    let factor = scale_drag_factor(camera, origin, basis, start, cursor, handle, step, bounds)?;
    let mut result = before;
    for axis in axes {
        result[axis.index()] = (result[axis.index()] * factor).clamp(MIN_SCENE_PLACEMENT_SCALE, MAX_SCENE_PLACEMENT_SCALE);
    } // 同一平面上的两轴共享倍率，其他轴逐位保留。
    Some(result)
}

pub(crate) fn scale_drag_factor(camera: MoveCamera, origin: Vec3, basis: Mat3, start: Vec2, cursor: Vec2,
    handle: MoveHandle, step: f32, bounds: (f32, f32)) -> Option<f32> {
    let target = match handle {
        MoveHandle::UniformScale => ScaleTarget::Uniform,
        MoveHandle::AxisScale(axis) => ScaleTarget::Axis(axis),
        MoveHandle::PlaneScale(plane) => ScaleTarget::Plane(plane),
        _ => return None,
    };
    scale::drag_factor(*camera, origin, basis, start, cursor, ScaleGesture::Handle(target), step, bounds)
}
