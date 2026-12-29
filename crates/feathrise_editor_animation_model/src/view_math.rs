//! 图片导航数学及缩略图与动画测试所需的公共三维取景入口。

#[cfg(test)]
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

pub use feathrise_editor_core::viewport::{apply_model_preview_frame, frame_thumbnail_camera, include_transformed_aabb};

#[cfg(test)]
#[path = "view_math_tests.rs"]
mod tests;
