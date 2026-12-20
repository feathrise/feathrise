//! 按实际画布换算冻结的笔迹。水域插件只借用本层遮罩和本笔首次差分，不接触场景草稿。

use bevy::prelude::Vec3;
use feathrise_editor_water_model::{WaterOperations, paint::{WaterMaskSegment, WaterSegmentOutcome}};
use feathrise_scene_content::SceneWaterLayer;

use super::super::paint::interpolated_dab_count; // 快速拖动以世界距离补齐中间dab。
use super::super::resources::{EditorSceneDraft, WaterBrushStroke}; // 普通刷水只写R8作者源。

#[allow(clippy::too_many_arguments)]
pub(super) fn paint_water_segment(
    ops: &WaterOperations,
    draft: &mut EditorSceneDraft,
    layer: &SceneWaterLayer,
    from: Vec3,
    to: Vec3,
    radius: f32,
    erase: bool,
    amount: f32,
    cursor: usize,
    stroke: &mut WaterBrushStroke,
) -> Result<WaterSegmentOutcome, String> {
    // 仅在算法入口恢复各轴的世界米数；冻结轨迹仍保存源坐标，分帧游标不随鼠标重解释。
    let metric = super::super::terrain_documents::PaintMetricSpace::from_draft(draft);
    let from = metric.point(from);
    let to = metric.point(to);
    let (min, max) = super::super::water_canvas::layer_bounds(draft, layer);
    let segment = WaterMaskSegment {
        resolution: layer.resolution,
        world_min: metric.bounds(min),
        world_max: metric.bounds(max),
        from, to, radius, erase, amount, cursor,
        dab_count: interpolated_dab_count(from, to, radius),
    };
    let mask = draft.water_masks.get_mut(&layer.id)
        .ok_or_else(|| format!("静水体{}缺少R8作者源", layer.id))?;
    (ops.paint_segment)(mask, &mut stroke.mask_before, segment)
}

#[cfg(test)]
#[path = "bed_tests.rs"]
mod tests;

#[cfg(test)]
pub(crate) fn paint_roundtrip_fixture(draft: &mut EditorSceneDraft, layer: &SceneWaterLayer) {
    let mut stroke = WaterBrushStroke::default();
    let point = Vec3::new(0.0, layer.water_level, 0.0);
    match paint_water_segment(
        &feathrise_editor_water::OPERATIONS, draft, layer, point, point, 8.0, false, 1.0, 0, &mut stroke,
    ).unwrap() {
        WaterSegmentOutcome::Progressed { changed, complete, .. } => {
            assert!(complete && changed.mask_changed && !changed.height_changed);
            draft.water_dirty_layers.insert(layer.id.clone());
        }
        WaterSegmentOutcome::Deferred => panic!("隔离保存夹具不应仍被历史共享R8写侧"),
    }
}
