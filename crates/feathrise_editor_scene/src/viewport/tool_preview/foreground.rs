//! 由原拾取相机投影手柄、约束线和可见顶点，将当前画布交给公共前景管线。

use crate::viewport::{components::ViewportHost, placement_move::{MoveAxis, MoveCamera, plane_corners}};
use bevy::{prelude::*, render::{RenderApp, extract_resource::{ExtractResource, ExtractResourcePlugin}}};
use feathrise_author_tools::TransformPreview;
use feathrise_editor_core::viewport::{ExtractedForeground, ForegroundVertex};

#[derive(Default, Resource)]
pub(crate) struct Foreground {
    vertices: Vec<ForegroundVertex>,
    host: ViewportHost,
    /// 实窗验收只跟踪指定工具条目的箭头。切帧或清空前景时证据一同失效。
    #[cfg(feature = "validation")]
    pub(crate) move_sample: Option<(usize, u8)>,
}

impl Foreground {
    pub(crate) fn vertex_count(&self) -> usize { self.vertices.len() }

    pub(crate) fn clear(&mut self) {
        self.vertices.clear();
        self.host = ViewportHost::Scene;
        #[cfg(feature = "validation")]
        { self.move_sample = None; }
    }

    /// 本帧的画布坐标只属于一个宿主，不能叠到同时存在的另一个视口。
    pub(crate) fn set_host(&mut self, host: ViewportHost) { self.host = host; }

    pub(crate) fn canvas(&mut self, size: Vec2) -> Canvas<'_> { Canvas { vertices: &mut self.vertices, size } }

    #[cfg(test)]
    pub(crate) fn contains_viewport_guide(&self) -> bool {
        self.vertices.iter().any(|vertex| vertex[0].abs() > 1. || vertex[1].abs() > 1.)
    }
}

/// 所有尺寸使用视口逻辑像素，最终按真实离屏纹理大小投影。
pub(crate) struct Canvas<'a> {
    vertices: &'a mut Vec<ForegroundVertex>,
    size: Vec2,
}

impl Canvas<'_> {
    pub(crate) fn point(&self, camera: MoveCamera, world: Vec3) -> Option<Vec2> {
        Some(camera.project(world)? * self.size)
    }

    pub(crate) fn quad_points(&self, camera: MoveCamera, [a, b, c, d]: [Vec3; 4]) -> Option<[Vec2; 4]> {
        Some([self.point(camera, a)?, self.point(camera, b)?, self.point(camera, c)?, self.point(camera, d)?])
    }

    pub(crate) fn triangle(&mut self, points: [Vec2; 3], tint: Color) {
        let [r, g, b, a] = tint.to_linear().to_f32_array();
        self.vertices.extend(points.map(|point| {
            let ndc = (point / self.size) * Vec2::new(2., -2.);
            [ndc.x, ndc.y, r, g, b, a, 0., 0., 0., 0., 0., 0., 0.]
        }));
    }

    pub(crate) fn quad(&mut self, [a, b, c, d]: [Vec2; 4], tint: Color) {
        self.triangle([a, b, c], tint);
        self.triangle([a, c, d], tint);
    }

    /// 圆点始终使用屏幕像素尺寸，深度只在真实顶点所在位置比较。
    pub(crate) fn point_marker(&mut self, camera: MoveCamera, world: Vec3, radius: f32, tint: Color, rim: f32, depth_bias: f32) {
        let clip = camera.clip(world);
        if !clip.is_finite() || clip.w <= 0. { return; }
        let center = clip.truncate() / clip.w;
        if !(0. ..=1.).contains(&center.z) { return; }
        // 颜色和深度都覆盖完整的离屏相机图像，UV 由同一个裁剪坐标得到。
        let uv = center.truncate() * Vec2::new(0.5, -0.5) + Vec2::splat(0.5);
        // 共用 Bevy Gizmo 线框的前置深度，避免同一个顶点的三条边写入深度后遮住圆点。
        // Bevy lines.wesl 在 clip.w / clip.z 中使用这个 epsilon 防止偏移越过近裁面。
        const GIZMO_DEPTH_EPSILON: f32 = 4.88e-4;
        let depth = if depth_bias < 0. && center.z > 0. {
            center.z * (-depth_bias * (center.z.recip() - GIZMO_DEPTH_EPSILON).log2()).exp2()
        } else {
            center.z * (1. - depth_bias)
        };
        let radius_ndc = Vec2::new(2., -2.) * radius / self.size;
        let [r, g, b, a] = tint.to_linear().to_f32_array();
        let core_radius = 1. - 1. / radius;
        let corners = [Vec2::NEG_ONE, Vec2::new(1., -1.), Vec2::ONE, Vec2::new(-1., 1.)];
        self.vertices.extend([0, 1, 2, 0, 2, 3].map(|index| {
            let local = corners[index];
            let ndc = center.truncate() + local * radius_ndc;
            [ndc.x, ndc.y, r, g, b, a, local.x, local.y, core_radius, rim, uv.x, uv.y, depth]
        }));
    }

    pub(crate) fn line(&mut self, start: Vec2, end: Vec2, width: f32, tint: Color) {
        if let Some(offset) = (end - start).perp().try_normalize() {
            let offset = offset * (width * 0.5);
            self.quad([start + offset, end + offset, end - offset, start - offset], tint);
        }
    }

    pub(crate) fn plane(&mut self, corners: [Vec2; 4], tint: Color) {
        self.quad(corners, tint.with_alpha(tint.alpha() * 0.5));
        for i in 0..4 { self.line(corners[i], corners[(i + 1) % 4], 1., tint); }
    }

    pub(crate) fn world_line(&mut self, camera: MoveCamera, start: Vec3, end: Vec3, width: f32, tint: Color) {
        if let Some((start, end)) = self.point(camera, start).zip(self.point(camera, end)) {
            self.line(start, end, width, tint);
        }
    }

    pub(crate) fn radial_scale_guide(&mut self, center: Vec2, pointer: Vec2, radius: f32) {
        let ray = pointer - center;
        let Some(direction) = ray.try_normalize() else { return; };
        let side = direction.perp() * 4.0;
        let outline = Color::srgb_u8(24, 24, 24);
        let dash_start = radius + 3.0;
        let dash_end = ray.length() - 12.0;
        // 一次仅有一条拖动线。普通视口保留短节奏，高分屏或移出视口时也只提交有界的线段。
        const MAX_DASHES: usize = 256;
        let period = 9.0_f32.max((dash_end - dash_start) / MAX_DASHES as f32);
        for index in 0..MAX_DASHES {
            let start = dash_start + index as f32 * period;
            if start >= dash_end { break; }
            let a = center + direction * start;
            let b = center + direction * (start + 5.0).min(dash_end);
            self.line(a, b, 3.0, outline);
            self.line(a, b, 1.0, Color::WHITE);
        }
        let inner = pointer - direction * 10.0;
        let outer = pointer + direction * 10.0;
        for (tint, width) in [(outline, 4.0), (Color::WHITE, 2.0)] {
            self.line(inner, outer, width, tint);
            for (tip, base) in [(inner, inner + direction * 5.0), (outer, outer - direction * 5.0)] {
                self.line(base + side, tip, width, tint);
                self.line(base - side, tip, width, tint);
            }
        }
    }

    pub(crate) fn guide(&mut self, camera: MoveCamera, origin: Vec3, axis: Vec3, length: f32, tint: Color) {
        let Some(start) = self.point(camera, origin) else { return; };
        let Some(end) = self.point(camera, origin + axis * length)
            .or_else(|| self.point(camera, origin - axis * length)) else { return; };
        let projected = end - start;
        if projected.length_squared() <= 1. { return; } // 端视轴不到一个逻辑像素，避免把浮点误差放大成斜线。
        // 透视投影的世界直线仍为屏幕直线，延伸到视口之外后由裁剪器收口。
        let span = projected.normalize() * (self.size.length() + start.length());
        self.line(start - span, start + span, 2., tint);
    }
}

pub(super) fn draw_scale_center(foreground: &mut Foreground, camera: MoveCamera, handle: &TransformPreview) {
    let TransformPreview::Scale { origin, right, up, half_size, color, .. } = *handle else { return; };
    let mut canvas = foreground.canvas(camera.size * camera.inverse_scale);
    let tint = LinearRgba::from_f32_array(color).into();
    feathrise_editor_animation_model::gizmo::scale::center_segments(origin.into(), Vec3::from_array(right) * half_size,
        Vec3::from_array(up) * half_size, |a, b| canvas.world_line(camera, a, b, 2., tint));
}

pub(super) fn draw_move(foreground: &mut Foreground, camera: MoveCamera, handle: &TransformPreview, _item: usize) {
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
        let first = canvas.vertices.len();
        canvas.line(start, (left + right) * 0.5, 2., tint);
        canvas.triangle([tip, left, right], tint);
        // 轴杆的两个三角形和箭头的一个三角形必须同时生成。端视退化、平面和辅助线均不计入。
        #[cfg(feature = "validation")]
        if canvas.vertices.len() == first + 9 { drawn |= bit; }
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

// 以场景私有资源作提取标记。沿用 Bevy 的变更检测和单次复制，渲染世界无需读取作者工具。
impl ExtractResource<RenderApp, Foreground> for ExtractedForeground {
    type Source = Foreground;

    fn extract_resource(source: &Foreground) -> Self {
        Self { vertices: source.vertices.clone(), host: source.host }
    }
}

pub(super) fn install(app: &mut App) {
    app.init_resource::<Foreground>();
    if app.get_sub_app(RenderApp).is_none() { return; }
    app.add_plugins(ExtractResourcePlugin::<ExtractedForeground, Foreground>::default());
    // 离屏夹具直接安装场景工具，生产入口由宿主并列安装同一个视口插件。
    #[cfg(test)]
    if !app.is_plugin_added::<feathrise_editor_viewport::ViewportPlugin>() {
        app.add_plugins(feathrise_editor_viewport::ViewportPlugin);
    }
}

#[cfg(test)]
#[path = "foreground_tests.rs"]
mod tests;
