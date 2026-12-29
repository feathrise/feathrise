//! 缩略图和 GLB 预览共用同一份资源身份及三维取景算法，不依赖编辑会话。

use super::ViewportView;
use bevy::{camera::Projection, prelude::*};

/// 正文组合按草稿版本、距离档及独显部件隔离迟到结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EmbeddedModelKey {
    pub tab: u64,
    pub revision: u64,
    pub lod: usize,
    pub part: Option<usize>,
}

// 迁移后保留已注册的反射路径，使用旧入口的资产加载器仍识别同一份纹理。
#[derive(Asset, TypePath, Debug)]
#[type_path = "feathrise_editor_animation_model::media"]
pub struct CompatiblePreviewTexture {
    pub image: Handle<Image>,
    pub description: String,
    pub failure: Option<String>, // 转换不支持仍发布真实源元数据；画面保持透明，诊断进入底栏。
}

/// 静态缩略图和离屏验收沿用相同的公共取景与投影，不维护第二套模型相机。
pub fn apply_model_preview_frame(
    minimum: Vec3,
    maximum: Vec3,
    aspect_ratio: f32,
    mut view: ViewportView,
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
    let mut view = ViewportView::default();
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
