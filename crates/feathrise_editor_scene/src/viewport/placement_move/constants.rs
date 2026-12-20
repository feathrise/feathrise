//! 旋转/缩放手柄的固定几何预算与逻辑像素规格，避免随场景规模扩大工作量。

pub(super) const ROTATION_SEGMENTS: usize = feathrise_author_tools::AUTHOR_ROTATION_SEGMENTS as usize;
#[cfg(test)]
pub(super) use feathrise_editor_animation_model::gizmo::handles::ROTATION_RADIUS_FRACTION;
pub(super) const PICK_LOGICAL_PIXELS: f32 = 8.0;
