//! 以单一工作槽调度鼠标段、三维字段和确认式空间路径，所有版本都经共同采用门。
use super::jobs;
use bevy::{prelude::*, tasks::IoTaskPool};
use feathrise_editor_scene_queries::volume_sculpt::*;
use feathrise_scene_content::ScenePlacementRecord;
use feathrise_terrain::volume::sparse::{SPARSE_CHUNK_CELLS, VolumeSource};

pub(super) fn start(
    state: &mut VolumeAuthoringState,
    context: SegmentInput<'_>,
    next_id: &mut dyn FnMut() -> String,
) -> Result<(), String> {
    if state.stroke.as_ref().is_some_and(|s| s.spatial.is_some()) {
        return super::spatial::start_or_advance(state, context, next_id);
    }
    let Some(stroke) = state.stroke.as_ref() else {
        return Ok(());
    };
    let SegmentInput {
        scene_id: map,
        revision,
        terrain_id,
        folder,
        bounds,
        next_index,
        ground,
        physics,
        lods,
        ..
    } = context;
    // 缺页重试保留首次区域和笔刷，不因鼠标移动悄悄更换基础高度源。
    if let Some((record, step, brush)) = stroke.seed.clone() {
        let hole = record.terrain_cutout(bounds)?.ok_or("缺少自动替换区域")?;
        if !ground
            .request_authoritative_rect(Vec2::from_array(hole.min), Vec2::from_array(hole.max))?
        {
            return Ok(());
        }
        let index = stroke.index;
        state.reserve_source()?;
        let snapshot = ground.clone();
        let budget = state.budget.clone();
        let origin = Vec3::from_array(record.translation);
        state.work = Some(Work {
            task: IoTaskPool::get().spawn(async move {
                super::streamed::initial(
                    snapshot, origin, step, record, brush, folder, bounds, budget, physics, lods,
                )
                .await
            }),
            scene_id: map,
            revision,
            source: None,
            index,
            history: None,
            ground: Some(ground.content_revision_words()),
            opening: false,
            spatial: None,
        });
        return Ok(());
    }
    let Some((point, mut brush)) = stroke.tail else {
        return Ok(());
    };
    let found = choose_layer(&state.index, point.xz(), bounds).cloned();
    if let Some((index, record, _)) = found {
        if !record
            .terrain_patch
            .as_ref()
            .is_some_and(|p| p.sculpted_volume)
        {
            return Err("该区域为外部GLB地形；三维雕刻原型不能覆盖其作者源".into());
        }
        if state
            .unsaved_region
            .as_ref()
            .is_some_and(|id| *id != record.id)
        {
            return Err("请先保存当前三维区域，再切换另一块区域".into());
        }
        if state.current.as_ref().is_none_or(|s| s.record != record) {
            if !record
                .asset_path
                .starts_with(&format!("{folder}/volume_sculpt/"))
            {
                return Err("三维雕刻作者源不属于当前场景私有volume_sculpt目录".into());
            }
            state.reserve_source()?;
            state.current_index = index;
            let opening_record = record.clone();
            let budget = state.budget.clone();
            state.work = Some(Work {
                task: IoTaskPool::get().spawn(jobs::open(opening_record, budget)),
                scene_id: map,
                revision,
                source: None,
                index,
                history: None,
                ground: None,
                opening: true,
                spatial: None,
            });
            return Ok(());
        }
        let current = state.current.as_ref().unwrap().clone();
        state.reserve_source()?;
        let origin = Vec3::from_array(record.translation);
        brush = brush.translated(-origin);
        if let Some((mut field, ray_origin, ray_direction)) =
            state.stroke.as_ref().and_then(|s| s.field.clone())
        {
            field.from = (Vec3::from_array(field.from) - origin).to_array();
            field.to = (point - origin).to_array();
            let stroke = state.stroke.as_mut().unwrap();
            if stroke.before.is_none() {
                stroke.before = Some(current.clone());
                stroke.index = index;
            }
            stroke.tail = None;
            stroke.last = Some(point);
            let snapshot = ground.clone();
            let source = Some(current.source.clone());
            state.work = Some(Work {
                task: IoTaskPool::get().spawn(super::streamed::paint(
                    current,
                    field,
                    (ray_origin, ray_direction),
                    snapshot,
                    folder,
                    physics,
                    lods,
                )),
                scene_id: map,
                revision,
                source,
                index,
                history: None,
                ground: Some(ground.content_revision_words()),
                opening: false,
                spatial: None,
            });
            return Ok(());
        }
        let step = match current.source.as_ref() {
            VolumeSource::Dense(data) => data.cell_size,
            VolumeSource::Sparse(data) => data.cell_size(),
            VolumeSource::Paged(data) => data.cell_size,
        };
        // 新列必须先有完整作者高度页；等待期间不消费尾段，也不改变本笔起点。
        let extent = SPARSE_CHUNK_CELLS as f32 * step;
        let halo = (brush.sample_half_extents(step) + Vec3::splat(step)).xz();
        let from = Vec3::from_array(brush.from).xz();
        let to = Vec3::from_array(brush.to).xz();
        let min = ((from.min(to) - halo) / extent).floor() * extent + origin.xz();
        let max = (((from.max(to) + halo) / extent).floor() + Vec2::ONE) * extent + origin.xz();
        if min.cmplt(bounds.min).any() || max.cmpgt(bounds.max).any() {
            return Err("三维笔刷已经到达场景边界，请向场景内移动落点".into());
        }
        if !ground.request_authoritative_rect(min, max)? {
            return Ok(());
        }
        let mut forbidden = Vec::new();
        for (_, other, _) in &state.index.records {
            if other.id != record.id {
                forbidden.extend(other.terrain_cutouts(bounds)?);
            }
        }
        let snapshot = ground.clone();
        let budget = state.budget.clone();
        let stroke = state.stroke.as_mut().unwrap();
        if stroke.before.is_none() && !stroke.new_region {
            stroke.before = Some(current.clone());
            stroke.index = index;
        }
        stroke.tail = None;
        stroke.last = Some(point);
        let source = Some(current.source.clone());
        state.work = Some(Work {
            task: IoTaskPool::get().spawn(async move {
                super::streamed::edit(
                    current, brush, folder, snapshot, bounds, budget, forbidden, physics, lods,
                )
                .await
            }),
            scene_id: map,
            revision,
            source,
            index,
            history: None,
            ground: Some(ground.content_revision_words()),
            opening: false,
            spatial: None,
        });
        return Ok(());
    }
    if state.unsaved_region.is_some() {
        return Err("请先保存当前三维区域；这次落笔已经越出它的范围".into());
    }
    if state.stroke.as_ref().is_some_and(|s| s.field.is_some()) {
        return Err("请在已经雕刻的三维表面涂绘".into());
    }
    if state.index.records.len() >= feathrise_scene_content::MAX_TERRAIN_CUTOUTS {
        return Err("三维地形已达到32个区域预算".into());
    }
    let (origin, step, hole) = jobs::brush_region(ground, brush, bounds)?;
    if state.index.records.iter().any(|(_, _, other)| {
        other.is_some_and(|h| h.intersects(Vec2::from_array(hole.min), Vec2::from_array(hole.max)))
    }) {
        return Err("新的三维区域会与既有地形重叠；请在已有三维表面继续雕刻".into());
    }
    let index = next_index;
    let id = next_id();
    let local_min = Vec2::from_array(hole.min) - origin.xz();
    let local_max = Vec2::from_array(hole.max) - origin.xz();
    let record: ScenePlacementRecord = serde_json::from_value(serde_json::json!({
        "id": id, "asset_path": format!("{folder}/volume_sculpt/pending.glb"), "translation": origin.to_array(), "yaw_degrees":0, "scale":[1,1,1],
        "terrain_patch":{"terrain_id":terrain_id,"sculpted_volume":true,"cutouts":[{"min":local_min.to_array(),"max":local_max.to_array()}]}
    })).map_err(|e| e.to_string())?;
    brush.from = point.to_array();
    brush.to = brush.from;
    brush = brush.translated(-origin);
    let stroke = state.stroke.as_mut().unwrap();
    stroke.index = index;
    stroke.new_region = true;
    stroke.seed = Some((record, step, brush));
    stroke.last = Some(point);
    stroke.tail = None;
    // 首次区域需求先提交；下一帧仍由同一个种子决定能否启动后台。
    ground.request_authoritative_rect(Vec2::from_array(hole.min), Vec2::from_array(hole.max))?;
    Ok(())
}

/// 首先命中真实覆盖矩形；未覆盖位置沿用同一体积层，断开的列之间仍保留Clipmap地表。
pub(super) fn choose_layer(
    index: &RecordIndex,
    point: Vec2,
    bounds: Rect,
) -> Option<&(
    usize,
    ScenePlacementRecord,
    Option<feathrise_scene_content::SceneTerrainCutout>,
)> {
    index
        .records
        .iter()
        .find(|(_, record, _)| {
            record
                .terrain_cutouts(bounds)
                .is_ok_and(|holes| holes.iter().any(|h| h.contains(point)))
        })
        .or_else(|| {
            index.records.iter().find(|(_, record, _)| {
                record
                    .terrain_patch
                    .as_ref()
                    .is_some_and(|p| p.sculpted_volume && !p.cutouts.is_empty())
            })
        })
        .or_else(|| {
            index.records.iter().find(|(_, record, _)| {
                record
                    .terrain_patch
                    .as_ref()
                    .is_some_and(|p| p.sculpted_volume)
            })
        })
}

#[cfg(test)]
#[path = "segment_tests.rs"]
mod tests;
