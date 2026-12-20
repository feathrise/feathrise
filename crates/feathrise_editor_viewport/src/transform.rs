//! 场景对象、动画姿态和网格元素按同一可拾取几何绘制，局部缩放使用选区自己的坐标基。

use bevy::prelude::*;
use feathrise_author_tools::{AuthorTool, TransformPreview};
use feathrise_editor_animation_model::gizmo::{
    self, MoveAxis, MoveConstraint, MovePlane, foreground::Canvas,
    handles::{MoveHandle, rotation_ring, scale_gizmo}, presentation::*, resources::AuthorToolFrame,
    scale::UNIFORM_SCALE_RADIUS, transform::{TransformHandles, move_plane_corners},
};
use feathrise_editor_core::viewport::ViewportMode;

fn tint(g: &PlacementGizmo, handle: MoveHandle, normal: Color) -> Color {
    handle_color(normal, g.active == Some(handle))
}

pub(super) fn draw(g: &PlacementGizmo, handles: TransformHandles, pointer: Option<Vec2>, tools: &mut AuthorToolFrame, canvas: &mut Canvas) {
    if g.local && g.guide == Some(MoveHandle::UniformScale) {
        // 等比拖动期间凸显中心和径向反馈，松开后恢复可选择的轴、平面和外环。
        publish_scale_center(g, tools);
        if let Some((center, pointer)) = canvas.point(g.camera, g.origin).zip(pointer) {
            canvas.radial_scale_guide(center, pointer, UNIFORM_SCALE_RADIUS);
        }
        return;
    }
    if g.local && let Some(handle) = g.guide && let Some(length) = g.camera.handle_length(g.origin) {
        // 单轴、平面与局部缩放按已捕获的约束绘制。自由旋转和等比缩放没有轴线。
        for axis in MoveAxis::ALL {
            let direction = axis.direction();
            let direction = if handle.scales_axis(axis) {
                g.basis * direction
            } else if handle.moves_axis(axis)
                || handle == MoveHandle::RotationY && axis == MoveAxis::Y
                || matches!(handle, MoveHandle::AnimationRotation(constraint) if constraint.axis() == Some(direction))
            {
                direction
            } else { continue; };
            // 按参考图调成同一轴色的浅色贯穿线，长线经过模型表面时仍易识别。
            let tint = transform_axis_color(axis, true).mix(&Color::srgb_u8(198, 198, 198), 0.5);
            canvas.guide(g.camera, g.origin, direction, length, tint);
        }
    }
    if handles.shows(ViewportMode::Move) { draw_move(g, tools, canvas); }
    if handles.shows(ViewportMode::Rotate) { draw_rotate(g, tools, canvas); }
    if handles.shows(ViewportMode::Scale) && !g.building {
        draw_scale(g, handles.mode == ViewportMode::Transform, tools, canvas);
    }
}

fn draw_move(g: &PlacementGizmo, tools: &mut AuthorToolFrame, canvas: &mut Canvas) {
    let Some(length) = g.camera.handle_length(g.origin) else { return; };
    let axes = visible_axes(g.camera, g.origin, length, if g.building { 0b101 } else { 0b111 });
    let active_axes = match g.active {
        Some(MoveHandle::Axis(axis)) => axes & (1 << axis.index()),
        _ => 0,
    };
    let plane = g.camera.plane_quad(g.origin, length).is_some();
    tools.push(AuthorTool::Transform(TransformPreview::Move {
        spatial: false, origin: g.origin.to_array(), length, axes, active_axes, plane,
        plane_active: plane && g.active == Some(MoveHandle::XzPlane), plane_cross: false,
        plane_color: transform_axis_color(MoveAxis::Y, false).to_linear().to_f32_array(),
        color_active: active_move_color(g.active),
        axis_colors: axis_colors(), anchor: g.anchor, marker_radius: g.anchor.map(|_| length * 0.15),
    }));
    if g.local && !g.building {
        for plane in [MovePlane::Xy, MovePlane::Yz] {
            let corners = move_plane_corners(g.origin, length, plane);
            if let Some(points) = g.camera.project_quad(corners) {
                canvas.plane(points, transform_axis_color(plane.normal(), g.active == Some(MoveHandle::from(plane))));
            }
        }
    }
}

fn draw_rotate(g: &PlacementGizmo, tools: &mut AuthorToolFrame, canvas: &mut Canvas) {
    if !g.local || g.yaw_only {
        if !g.animated && let Some(ring) = rotation_ring(g.camera, g.origin) {
            tools.push(AuthorTool::Transform(TransformPreview::Rotate {
                origin: g.origin.to_array(), radius: ring.world[0].distance(g.origin),
                yaw_degrees: Some(g.yaw), before_yaw_degrees: g.before_yaw,
                color: transform_axis_color(MoveAxis::Y, g.active == Some(MoveHandle::RotationY)).to_linear().to_f32_array(),
            }));
        }
        return;
    }
    gizmo::rotation_segments(*g.camera, g.origin, |constraint, a, b| {
        let active = g.active == Some(MoveHandle::AnimationRotation(constraint));
        let color = match constraint {
            MoveConstraint::X => transform_axis_color(MoveAxis::X, active),
            MoveConstraint::Y => transform_axis_color(MoveAxis::Y, active),
            MoveConstraint::Z => transform_axis_color(MoveAxis::Z, active),
            MoveConstraint::View => handle_color(Color::WHITE, active),
        };
        canvas.world_line(g.camera, a, b, 3., color);
    });
}

fn publish_scale_center(g: &PlacementGizmo, tools: &mut AuthorToolFrame) {
    if let Some(corners) = feathrise_editor_animation_model::gizmo::scale::center_frame(*g.camera, g.origin)
        && let Some(preview) = screen_scale_preview(g.origin, corners, tint(g, MoveHandle::UniformScale, Color::WHITE))
    {
        tools.push(AuthorTool::Transform(preview));
    }
}

fn draw_scale(g: &PlacementGizmo, combined: bool, tools: &mut AuthorToolFrame, canvas: &mut Canvas) {
    if !g.local { publish_scale_center(g, tools); return; }
    use feathrise_editor_animation_model::gizmo::scale::{ScaleShape, ScaleTarget};
    let Some(geometry) = scale_gizmo(g.camera, g.origin, g.basis, combined) else { return; };
    geometry.shapes(|target, shape| {
        let active = g.active == Some(MoveHandle::from(target));
        let color = match target {
            ScaleTarget::Axis(axis) => transform_axis_color(axis, active),
            ScaleTarget::Plane(plane) => transform_axis_color(plane.normal(), active),
            ScaleTarget::Uniform => tint(g, MoveHandle::UniformScale, Color::WHITE),
        };
        match shape {
            ScaleShape::Center => publish_scale_center(g, tools),
            ScaleShape::Line(a, b) => canvas.world_line(g.camera, a, b, 2., color),
            ScaleShape::Quad(corners) => if let Some(points) = canvas.quad_points(g.camera, corners) {
                if matches!(target, ScaleTarget::Plane(_)) { canvas.plane(points, color); }
                else { canvas.quad(points, color); }
            },
        }
    });
}
