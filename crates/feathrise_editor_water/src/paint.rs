//! 静水 R8 分帧落笔。游标按实际访问样本计数，历史块满时停在尚未写入的一项。

use std::{collections::BTreeMap, sync::Arc};

use feathrise_editor_core::brush::{BrushBounds, brush_bounds};
use feathrise_editor_water_model::paint::{
    MAX_WATER_GRID_VISITS_PER_FRAME, MAX_WATER_STROKE_SAMPLES,
    WaterDabChanges, WaterMaskSegment, WaterSegmentOutcome,
};

fn validate_sources(mask_len: usize, sample: &WaterMaskSegment) -> Result<(), String> {
    let [width, height] = sample.resolution;
    if width < 2 || height < 2 {
        return Err("河水R8分辨率无效".to_owned());
    }
    let expected_mask = (width as usize).checked_mul(height as usize)
        .ok_or_else(|| "河水R8分辨率无效".to_owned())?;
    if mask_len != expected_mask {
        return Err(format!("河水R8为{mask_len}字节，期望{expected_mask}字节"));
    }
    let (min, max) = (sample.world_min, sample.world_max);
    let span_x = max[0] - min[0];
    let span_z = max[1] - min[1];
    if sample.dab_count == 0
        || !sample.from.is_finite()
        || !sample.to.is_finite()
        || !sample.radius.is_finite()
        || sample.radius <= 0.0
        || !sample.amount.is_finite()
        || sample.amount < 0.0
        || !span_x.is_finite()
        || !span_z.is_finite()
        || span_x <= 0.0
        || span_z <= 0.0
    {
        return Err("水笔刷世界范围、落点、半径或强度无效".to_owned());
    }
    Ok(())
}

/// 与地表、植被共用圆刷裁剪；仅水域按行主序把多次落印接成可暂停的连续访问序列。
fn footprints(sample: &WaterMaskSegment) -> impl Iterator<Item = BrushBounds> {
    (1..=sample.dab_count).filter_map(move |i| {
        let position = sample.from.lerp(sample.to, i as f32 / sample.dab_count as f32);
        brush_bounds(position, sample.radius, sample.resolution, sample.world_min, sample.world_max)
    })
}

fn visit_count(bounds: BrushBounds) -> usize {
    (bounds.max_x as usize - bounds.min_x as usize + 1)
        * (bounds.max_z as usize - bounds.min_z as usize + 1)
}

fn progress(
    changed: WaterDabChanges,
    next_cursor: usize,
    total_visits: usize,
    checkpoint_required: bool,
) -> WaterSegmentOutcome {
    WaterSegmentOutcome::Progressed {
        changed,
        next_cursor,
        complete: next_cursor == total_visits,
        checkpoint_required,
    }
}

/// 冻结线段只分帧刷入R8；不访问GLB顶点，避免普通刷水导致地形塌陷。
pub(super) fn paint_segment(
    mask: &mut Arc<Vec<u8>>,
    before: &mut BTreeMap<usize, u8>,
    sample: WaterMaskSegment,
) -> Result<WaterSegmentOutcome, String> {
    validate_sources(mask.len(), &sample)?;
    let total_visits = footprints(&sample).try_fold(0usize, |sum, bounds| sum.checked_add(visit_count(bounds)))
        .ok_or_else(|| "水笔刷线段访问总数溢出".to_owned())?;
    let cursor = sample.cursor;
    if cursor > total_visits {
        return Err(format!(
            "冻结水笔刷游标{cursor}超过线段访问总数{total_visits}"
        ));
    }
    if cursor == total_visits || sample.amount == 0.0 {
        return Ok(progress(
            WaterDabChanges::default(),
            total_visits,
            total_visits,
            false,
        ));
    }
    if Arc::strong_count(mask) > 1 {
        return Ok(WaterSegmentOutcome::Deferred); // 写侧物化仍由场景负责，不能在输入帧复制整图。
    }

    let mask = Arc::make_mut(mask);
    let mut changed = WaterDabChanges::default();
    let mut next_cursor = cursor;
    let mut remaining = MAX_WATER_GRID_VISITS_PER_FRAME;
    let mut absolute_start = 0usize;
    for bounds in footprints(&sample) {
        let span_end = absolute_start + visit_count(bounds);
        let row_width = bounds.max_x as usize - bounds.min_x as usize + 1;
        while next_cursor < span_end {
            if remaining == 0 {
                return Ok(progress(changed, next_cursor, total_visits, false));
            }
            // 严格先核实差分容量再落笔。暂停时保留本次游标，续刷不得漏掉或叠加同一像素。
            let local = next_cursor - absolute_start;
            let x = bounds.min_x as usize + local % row_width;
            let z = bounds.min_z as usize + local / row_width;
            let dx = (x as f32 - bounds.center_x) * bounds.step_x;
            let dz = (z as f32 - bounds.center_z) * bounds.step_z;
            let distance = (dx * dx + dz * dz).sqrt();
            if distance <= sample.radius {
                let index = z * sample.resolution[0] as usize + x;
                let old = mask[index];
                let target = if sample.erase { 0.0 } else { 255.0 };
                let factor = (sample.amount * (1.0 - distance / sample.radius)).clamp(0.0, 1.0);
                let next = (old as f32 + (target - old as f32) * factor).round() as u8;
                if next != old {
                    if before.len() >= MAX_WATER_STROKE_SAMPLES && !before.contains_key(&index) {
                        return Ok(progress(changed, next_cursor, total_visits, true));
                    }
                    before.entry(index).or_insert(old);
                    mask[index] = next;
                    changed.mask_changed = true;
                }
            }
            next_cursor += 1;
            remaining -= 1;
        }
        absolute_start = span_end;
    }
    Ok(progress(changed, next_cursor, total_visits, false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::prelude::Vec3;

    #[test]
    fn clipped_dabs_resume_at_the_same_pixel_and_keep_its_original_value() {
        let mut mask = Arc::new(vec![0; 9]);
        let mut before = BTreeMap::new();
        // 圆心位于地块外半米，只有左边界中点有覆盖。第二次落印须接着第一次混合。
        let point = Vec3::new(-0.5, 0.0, 1.0);
        let segment = |cursor| WaterMaskSegment {
            resolution: [3, 3], world_min: [0.0; 2], world_max: [2.0; 2],
            from: point, to: point, radius: 1.0, erase: false, amount: 1.0, dab_count: 2, cursor,
        };
        let outcome = paint_segment(&mut mask, &mut before, segment(0)).unwrap();
        assert!(matches!(outcome, WaterSegmentOutcome::Progressed { next_cursor: 12, complete: true, .. }));
        assert_eq!(mask.as_slice(), &[0, 0, 0, 192, 0, 0, 0, 0, 0]);
        assert_eq!(before, BTreeMap::from([(3, 0)]));

        // 同一轨迹从第二次落印的开头恢复，不能重复第一段曝光。
        Arc::make_mut(&mut mask)[3] = 128;
        paint_segment(&mut mask, &mut before, segment(6)).unwrap();
        assert_eq!(mask[3], 192);
        assert_eq!(before[&3], 0);
        assert!(paint_segment(&mut mask, &mut before, segment(13)).is_err());
        assert_eq!(mask[3], 192);
    }
}
