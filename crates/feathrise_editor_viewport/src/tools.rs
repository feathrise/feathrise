//! 对语义帧只遍历一次，手柄沿用拾取相机，空间笔刷保留其原深度规则。

use bevy::prelude::*;
use feathrise_author_tools::{AuthorTool, TransformPreview};
use feathrise_editor_animation_model::gizmo::{
    MoveAxis, handles::{MoveCamera, plane_corners},
    presentation::{AuthorSpatialToolGizmos, AuthorToolGizmos, AuthorTransformGizmos},
    resources::{AuthorToolFrame, Foreground},
};

pub(super) fn draw(
    frame: &AuthorToolFrame,
    camera: Option<MoveCamera>,
    mut gizmos: Gizmos<AuthorToolGizmos>,
    mut spatial: Gizmos<AuthorSpatialToolGizmos>,
    mut transforms: Gizmos<AuthorTransformGizmos>,
    foreground: &mut Foreground,
) {
    use feathrise_scene::author_view::tools::{draw_brush, draw_selection, draw_transform};
    for (index, item) in frame.preview.items.iter().enumerate() {
        match item {
            AuthorTool::Brush(brush) if brush.spatial => draw_brush(&mut spatial, brush),
            AuthorTool::Brush(brush) => draw_brush(&mut gizmos, brush),
            AuthorTool::Selection(selection) => draw_selection(&mut gizmos, selection),
            AuthorTool::Transform(handle @ TransformPreview::Move { spatial: true, .. }) => draw_transform(&mut spatial, handle),
            AuthorTool::Transform(handle @ TransformPreview::Move { .. }) => match camera {
                Some(camera) => draw_move(foreground, camera, handle, index),
                None => draw_transform(&mut transforms, handle),
            },
            AuthorTool::Transform(handle @ TransformPreview::Scale { cube: false, .. }) if let Some(camera) = camera => {
                draw_scale_center(foreground, camera, handle);
            }
            AuthorTool::Transform(TransformPreview::Rotate { origin, radius, yaw_degrees, before_yaw_degrees, color })
                if let Some(camera) = camera => {
                // 建筑、地形的水平朝向使用同一旋转环，额外两条射线标记当前和按下前朝向。
                use feathrise_editor_animation_model::gizmo::{MoveConstraint, RotationRing};
                let origin = Vec3::from_array(*origin);
                let Some(ring) = RotationRing::new(*camera, origin, MoveConstraint::Y, *radius, 0.0) else { continue; };
                let color = Color::from(LinearRgba::from_f32_array(*color));
                for edge in ring.world.windows(2) { transforms.line(edge[0], edge[1], color); }
                let tip = |degrees: f32| origin + Quat::from_rotation_y(degrees.to_radians()) * Vec3::X * *radius;
                if let Some(yaw) = yaw_degrees { transforms.arrow(origin, tip(*yaw), color).with_tip_length(*radius * 0.12); }
                if let Some(yaw) = before_yaw_degrees { transforms.line(origin, tip(*yaw), Color::srgba(0.745, 0.529, 0.243, 0.45)); }
            }
            AuthorTool::Transform(handle) => draw_transform(&mut transforms, handle),
        }
    }
}

pub fn draw_scale_center(foreground: &mut Foreground, camera: MoveCamera, handle: &TransformPreview) {
    let TransformPreview::Scale { origin, right, up, half_size, color, .. } = *handle else { return; };
    let mut canvas = foreground.canvas(camera.size * camera.inverse_scale);
    let tint = LinearRgba::from_f32_array(color).into();
    feathrise_editor_animation_model::gizmo::scale::center_segments(origin.into(), Vec3::from_array(right) * half_size,
        Vec3::from_array(up) * half_size, |a, b| canvas.world_line(camera, a, b, 2., tint));
}

pub fn draw_move(foreground: &mut Foreground, camera: MoveCamera, handle: &TransformPreview, _item: usize) {
    let TransformPreview::Move {
        origin, length, axes, active_axes, plane, plane_active, plane_cross,
        plane_color, color_active, axis_colors, anchor, marker_radius, ..
    } = *handle else { return; };
    let origin = Vec3::from_array(origin);
    let mut canvas = foreground.canvas(camera.size * camera.inverse_scale);
    let active = Color::from(LinearRgba::from_f32_array(color_active));
    #[cfg(feature = "validation")]
    let mut drawn = 0;
    for axis in MoveAxis::ALL {
        let bit = 1 << axis.index();
        if axes & bit == 0 { continue; }
        let Some(arrow) = feathrise_editor_animation_model::gizmo::MoveArrow::new(*camera, origin, axis, length) else { continue; };
        let [start, tip, left, right] = arrow.screen;
        let tint = if active_axes & bit != 0 { active } else { LinearRgba::from_f32_array(axis_colors[axis.index()]).into() };
        // 对象、网格与动画共用实心箭头，工程 3D 仍通过同一语义包读取姿态。
        #[cfg(feature = "validation")]
        let first = canvas.vertex_count();
        canvas.line(start, (left + right) * 0.5, 2., tint);
        canvas.triangle([tip, left, right], tint);
        // 轴杆的两个三角形和箭头的一个三角形必须同时生成。端视退化、平面和辅助线均不计入。
        #[cfg(feature = "validation")]
        if canvas.vertex_count() == first + 9 { drawn |= bit; }
    }
    if plane && let Some(corners) = camera.project_quad(plane_corners(origin, length)) {
        let tint = if plane_active { active } else { LinearRgba::from_f32_array(plane_color).into() };
        canvas.plane(corners, tint);
        if plane_cross {
            canvas.line(corners[0], corners[2], 1., tint);
            canvas.line(corners[1], corners[3], 1., tint);
        }
    }
    if let Some(anchor) = anchor { canvas.world_line(camera, anchor.into(), origin, 2., active); }
    if let Some(radius) = marker_radius {
        let circle = |index: u32| {
            let angle = index as f32 / 16. * std::f32::consts::TAU;
            origin + Vec3::new(angle.cos(), 0., angle.sin()) * radius
        };
        for i in 0..16 { canvas.world_line(camera, circle(i), circle(i + 1), 2., active); }
    }
    #[cfg(feature = "validation")]
    if let Some((item, axes)) = &mut foreground.move_sample && *item == _item { *axes = drawn; }
}
