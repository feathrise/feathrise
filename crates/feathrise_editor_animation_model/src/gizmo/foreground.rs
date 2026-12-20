//! 共享逻辑像素画布，三维前景、约束线和网格圆点使用同一顶点编码。

use super::handles::MoveCamera;
use bevy::prelude::*;
use feathrise_editor_core::viewport::ForegroundVertex;

/// 所有尺寸使用视口逻辑像素，最终按真实离屏纹理大小投影。
pub struct Canvas<'a> {
    pub(super) vertices: &'a mut Vec<ForegroundVertex>,
    pub(super) size: Vec2,
}

impl Canvas<'_> {
    #[cfg(feature = "validation")]
    pub fn vertex_count(&self) -> usize { self.vertices.len() }

    pub fn point(&self, camera: MoveCamera, world: Vec3) -> Option<Vec2> {
        Some(camera.project(world)? * self.size)
    }

    pub fn quad_points(&self, camera: MoveCamera, [a, b, c, d]: [Vec3; 4]) -> Option<[Vec2; 4]> {
        Some([self.point(camera, a)?, self.point(camera, b)?, self.point(camera, c)?, self.point(camera, d)?])
    }

    pub fn triangle(&mut self, points: [Vec2; 3], tint: Color) {
        let [r, g, b, a] = tint.to_linear().to_f32_array();
        self.vertices.extend(points.map(|point| {
            let ndc = (point / self.size) * Vec2::new(2., -2.);
            [ndc.x, ndc.y, r, g, b, a, 0., 0., 0., 0., 0., 0., 0.]
        }));
    }

    pub fn quad(&mut self, [a, b, c, d]: [Vec2; 4], tint: Color) {
        self.triangle([a, b, c], tint);
        self.triangle([a, c, d], tint);
    }

    /// 圆点始终使用屏幕像素尺寸，深度只在真实顶点所在位置比较。
    pub fn point_marker(&mut self, camera: MoveCamera, world: Vec3, radius: f32, tint: Color, rim: f32, depth_bias: f32) {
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

    pub fn line(&mut self, start: Vec2, end: Vec2, width: f32, tint: Color) {
        if let Some(offset) = (end - start).perp().try_normalize() {
            let offset = offset * (width * 0.5);
            self.quad([start + offset, end + offset, end - offset, start - offset], tint);
        }
    }

    pub fn plane(&mut self, corners: [Vec2; 4], tint: Color) {
        self.quad(corners, tint.with_alpha(tint.alpha() * 0.5));
        for i in 0..4 { self.line(corners[i], corners[(i + 1) % 4], 1., tint); }
    }

    pub fn world_line(&mut self, camera: MoveCamera, start: Vec3, end: Vec3, width: f32, tint: Color) {
        if let Some((start, end)) = self.point(camera, start).zip(self.point(camera, end)) {
            self.line(start, end, width, tint);
        }
    }

    pub fn radial_scale_guide(&mut self, center: Vec2, pointer: Vec2, radius: f32) {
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

    pub fn guide(&mut self, camera: MoveCamera, origin: Vec3, axis: Vec3, length: f32, tint: Color) {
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
