//! 同一手柄的显示参数与可拾取轴。工具只提供已确认的目标姿态和选区能力。

use super::{MoveAxis, handles::{MoveCamera, MoveHandle}};
use bevy::{gizmos::config::GizmoConfigGroup, prelude::*};
use feathrise_author_tools::TransformPreview;

#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct AuthorToolGizmos;

#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct AuthorSpatialToolGizmos;

#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct AuthorTransformGizmos;

pub struct PlacementGizmo {
    pub camera: MoveCamera,
    pub origin: Vec3,
    pub basis: Mat3,
    pub building: bool,
    pub local: bool,
    pub animated: bool,
    pub yaw_only: bool,
    pub active: Option<MoveHandle>,
    pub guide: Option<MoveHandle>,
    pub yaw: f32,
    pub before_yaw: Option<f32>,
    pub anchor: Option<[f32; 3]>,
}

const COPPER: Color = Color::srgba(0.745, 0.529, 0.243, 0.8);

/// 发送前保留原相机的逐轴退化门；共享绘制端不能把不可拾取的轴重新画出来。
pub fn visible_axes(camera: MoveCamera, origin: Vec3, length: f32, allowed: u8) -> u8 {
    MoveAxis::ALL.into_iter().fold(0, |mask, axis| {
        let bit = 1 << axis.index();
        mask | if allowed & bit != 0 && camera.axis_segment(origin, axis, length).is_some() { bit } else { 0 }
    })
}

pub fn axis_colors() -> [[f32; 4]; 3] {
    MoveAxis::ALL.map(|axis| transform_axis_color(axis, false).to_linear().to_f32_array())
}

pub fn transform_axis_color(axis: MoveAxis, active: bool) -> Color {
    // Blender 默认轴色。悬停和捕获只提高不透明度，轴与平面保持其方向色。
    let color = match axis {
        MoveAxis::X => Color::srgb_u8(255, 51, 82),
        MoveAxis::Y => Color::srgb_u8(139, 220, 0),
        MoveAxis::Z => Color::srgb_u8(40, 144, 255),
    };
    handle_color(color, active)
}

pub fn handle_color(color: Color, active: bool) -> Color {
    color.with_alpha(if active { 1. } else { 0.6 })
}

pub fn active_move_color(handle: Option<MoveHandle>) -> [f32; 4] {
    let tint = match handle {
        Some(MoveHandle::Axis(axis)) => transform_axis_color(axis, true),
        Some(MoveHandle::XzPlane) => transform_axis_color(MoveAxis::Y, true),
        _ => COPPER,
    };
    tint.to_linear().to_f32_array()
}

/// 继续使用原screen_square的实际四角，只把显示转换为正交基与世界半边长。
pub fn screen_scale_preview(origin: Vec3, corners: [Vec3; 4], color: Color) -> Option<TransformPreview> {
    let right = (corners[1] - corners[0]) * 0.5;
    let up = (corners[3] - corners[0]) * 0.5;
    Some(TransformPreview::Scale {
        origin: origin.to_array(), right: right.try_normalize()?.to_array(), up: up.try_normalize()?.to_array(),
        half_size: right.length(), color: color.to_linear().to_f32_array(), cube: false,
    })
}
