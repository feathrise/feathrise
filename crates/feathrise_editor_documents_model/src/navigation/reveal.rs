//! 查找、JSON、跨文件定位与工程源码跳转使用相同的视区规则。
use crate::components::DocumentScrollState;
use bevy::{prelude::*, text::{TextLayoutInfo, TextViewport}};

/// 查找、跳行与JSON错误定位共用真实选区边界，保持手动滚动及4逻辑像素边距口径。
pub fn reveal_selection(
    node: &ComputedNode, layout: &TextLayoutInfo, viewport: &mut TextViewport,
    preservation: &mut DocumentScrollState,
) {
    let mut bounds = layout
        .selection_rects
        .iter()
        .copied()
        .reduce(|a, b| Rect {
            min: a.min.min(b.min),
            max: a.max.max(b.max),
        })
        .or_else(|| layout.cursor.map(|(_, rect)| rect));
    let Some(ref mut bounds) = bounds else {
        return;
    };
    let view = node.content_box().size();
    if !view.is_finite() || view.min_element() <= 0.0 {
        return;
    }
    // 原生caret跟随不保证完整选区可见；保留4逻辑像素边距，并以真实全文边界夹取。
    let margin = 4.0 / node.inverse_scale_factor();
    bounds.min -= Vec2::splat(margin);
    bounds.max += Vec2::splat(margin);
    let mut offset = viewport.offset;
    for axis in 0..2 {
        if bounds.min[axis] < offset[axis] {
            offset[axis] = bounds.min[axis];
        } else if bounds.max[axis] > offset[axis] + view[axis] {
            offset[axis] = bounds.max[axis] - view[axis];
        }
    }
    let maximum = (layout.size - view).max(Vec2::ZERO);
    let offset = offset.clamp(Vec2::ZERO, maximum);
    if viewport.offset != offset { viewport.offset = offset; }
    preservation.preserved = None; // 后续稳定帧继续保存这里的滚动，不改变光标、选区或文字。
}
