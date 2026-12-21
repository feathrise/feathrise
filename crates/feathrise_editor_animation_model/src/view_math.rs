//! 图片导航数学及缩略图与动画测试所需的公共三维取景入口。

use bevy::camera::Projection;
use bevy::prelude::*;

pub use feathrise_editor_core::viewport::{EditorView, ViewportView as AssetPreviewView};
pub use feathrise_editor_core::viewport::PERSPECTIVE_FOV_RADIANS as MODEL_PREVIEW_FOV_RADIANS;

const MIN_ZOOM: f32 = 0.1;
const MAX_ZOOM: f32 = 32.0;

/// 图片缩放使用倍率，独立于三维视口的世界距离。
pub fn zoom_after_scroll(zoom: f32, lines: f32) -> f32 {
    let zoom = if zoom.is_finite() && zoom > 0.0 {
        zoom.clamp(MIN_ZOOM, MAX_ZOOM)
    } else {
        1.0
    };
    if !lines.is_finite() {
        return zoom;
    }
    (zoom * (lines.clamp(-8.0, 8.0) * 0.12).exp()).clamp(MIN_ZOOM, MAX_ZOOM)
}

/// 图片小于画布时居中，放大后最多平移到任一边缘。
pub fn clamp_image_pan(pan: Vec2, zoom: f32, image_size: Vec2, canvas_size: Vec2) -> Vec2 {
    if !canvas_size.is_finite() || canvas_size.min_element() <= 0.0 || !pan.is_finite() {
        return Vec2::ZERO;
    }
    let limit = ((image_size * zoom - canvas_size) * 0.5).max(Vec2::ZERO) / canvas_size;
    pan.clamp(-limit, limit)
}

pub fn image_pan_after_zoom(pan: Vec2, cursor: Vec2, old_zoom: f32, new_zoom: f32) -> Vec2 {
    cursor - (cursor - pan) * (new_zoom / old_zoom)
}

/// 静态缩略图和离屏验收沿用相同的公共取景与投影，不维护第二套模型相机。
pub fn apply_model_preview_frame(
    minimum: Vec3,
    maximum: Vec3,
    aspect_ratio: f32,
    mut view: AssetPreviewView,
    transform: &mut Transform,
    projection: &mut Projection,
) {
    let center = minimum.midpoint(maximum);
    let half = (maximum - minimum).abs() * 0.5;
    let aspect = if aspect_ratio.is_finite() && aspect_ratio > 0.0 { aspect_ratio } else { 1.0 };
    let size = UVec2::new((aspect * 1024.0).max(1.0) as u32, 1024);
    view.set_bounds(center, half);
    view.frame(center, half, size);
    view.apply(aspect, transform, projection);
}

pub fn frame_thumbnail_camera(minimum: Vec3, maximum: Vec3, flat: bool, transform: &mut Transform, projection: &mut Projection) {
    let mut view = AssetPreviewView::default();
    if flat {
        view.yaw = 0.0;
        view.pitch = 0.0;
    }
    apply_model_preview_frame(minimum, maximum, 1.0, view, transform, projection);
}

/// 将一个局部Aabb八角经过完整世界仿射后加入联合范围。
pub fn include_transformed_aabb(
    minimum: &mut Vec3,
    maximum: &mut Vec3,
    transform: &GlobalTransform,
    aabb: &bevy::camera::primitives::Aabb,
) {
    let center = Vec3::from(aabb.center);
    let half = Vec3::from(aabb.half_extents);
    let affine = transform.affine(); // 非均匀缩放和父级旋转都必须参与实际取景。
    for x in [-1.0, 1.0] {
        for y in [-1.0, 1.0] {
            for z in [-1.0, 1.0] {
                let corner = affine.transform_point3(center + half * Vec3::new(x, y, z));
                *minimum = minimum.min(corner);
                *maximum = maximum.max(corner);
            }
        }
    }
}

#[cfg(test)]
#[path = "view_math_tests.rs"]
mod tests;
