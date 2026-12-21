//! 在同一后台槽用摆放插件准备记录，再校验当前地形与建筑，组装唯一场景历史。
use super::types::*;
use crate::authoring::buildings::{BuildingGroundQuery, validate_courtyard_batch};
use crate::authoring::{CourtyardBatchChange, update_follow_offset_from_world_y};
use bevy::prelude::*;
#[cfg(test)]
pub(super) use feathrise_editor_placement::test_support::ghost_records;

#[cfg(test)]
pub(super) fn capture(capture: Capture) -> BatchOutput {
    let source = capture.action.removes_placement().then(|| {
        crate::authoring::placement_deletion::PlacementDeletionIntents::default().source()
    });
    capture_with_deletions(feathrise_editor_placement::BATCH, capture, source)
}

/// 删除元数据和完整历史在同一个后台任务准备。
pub(super) fn capture_with_deletions(
    operations: BatchOperations,
    capture: Capture,
    deletion_source: Option<crate::authoring::placement_deletion::PlacementDeletionSource>,
) -> BatchOutput {
    if capture.action.removes_placement() {
        let deletion = (operations.remove)(capture.records, capture.length).and_then(|batch| {
            let history = CourtyardBatchChange::from_removed(batch);
            let prepared = deletion_source.ok_or("批量删除缺少逻辑票据来源")?.prepare(
                history.removed.iter().map(|(_, record)| record.id.as_str()),
                std::iter::empty::<&str>(),
            );
            let updates = history
                .removed
                .iter()
                .map(|(index, record)| (*index, record.clone(), false))
                .collect();
            Ok((history, updates, prepared))
        });
        return BatchOutput::Deleted(deletion);
    }
    let result = (operations.copy)(ClipboardCapture {
        scene_id: capture.identity.scene_id,
        records: capture.records,
        bounds: capture.bounds,
        source_objects: capture.source_objects,
    });
    BatchOutput::Captured(result, capture.action == PlacementBatchAction::Duplicate)
}

pub(super) fn run_paste(
    operations: BatchOperations,
    mut work: PasteWork,
    base_len: usize,
) -> BatchOutput {
    let input = PasteInput {
        source: &work.source,
        delta: work.delta,
        presets: &work.presets,
        work_plane: work.work_plane,
        has_buildings: work.validator.is_some(),
        patch: work.patch.as_ref(),
        bounds: work.bounds,
    };
    let validation_bounds = match (operations.paste)(input, &mut work.records) {
        Ok(bounds) => bounds,
        Err(error) => return BatchOutput::Paste(Err(error)),
    };
    let prepared = (|| -> Result<bool, String> {
        if let Some(sampler) = work
            .sampler
            .as_ref()
            .filter(|sampler| sampler.is_object_surface())
        {
            for record in work
                .records
                .iter_mut()
                .filter(|record| record.terrain_patch.is_none())
            {
                record.terrain_binding = sampler.bind_pose(
                    feathrise_scene_content::TerrainObjectTransform {
                        translation: record.translation,
                        yaw_degrees: record.yaw_degrees,
                        scale: record.scale,
                        ..Default::default()
                    },
                    Some(record.translation[1] + 0.5),
                )?;
                if record.height_mode.follows_terrain() {
                    record.terrain_offset = 0.0; // 已换目标层；旧偏移不能把后续参考射线推到新地面下方，完整偏移由目标真实高度重新计算。
                }
            } // 在同一后台快照中重新捕获真实目标层；固定高度副本也保留地形整体变换归属。
        }
        if let Some(validator) = work.validator.as_mut() {
            let candidates = work
                .records
                .iter()
                .zip(work.presets.iter())
                .filter(|(record, _)| record.terrain_patch.is_none())
                .map(|(record, preset)| (record.clone(), preset.clone()))
                .collect::<Vec<_>>();
            if !validator.prepare_ground(&candidates, &mut work.query)? {
                return Ok(false);
            }
            work.sampler = validator.sampler.clone();
        } else if let Some(sampler) = work.sampler.as_ref().filter(|sampler| {
            !sampler.is_object_surface() && sampler.clipmap_content_revision().is_some()
        }) {
            let query = work.query.get_or_insert_with(|| {
                BuildingGroundQuery::new(
                    sampler,
                    work.records
                        .iter()
                        .filter(|record| record.height_mode.follows_terrain())
                        .map(|record| Vec2::new(record.translation[0], record.translation[2])),
                )
            });
            let Some(frozen) = query.prepare(sampler)? else {
                work.sampler = None;
                return Ok(false);
            };
            work.sampler = Some(frozen);
            work.query = None;
        }
        for record in &mut work.records {
            if record.building_preset_id.is_none() && record.height_mode.follows_terrain() {
                update_follow_offset_from_world_y(
                    record,
                    work.sampler.as_ref().ok_or("目标场景地形高度尚未就绪")?,
                )?;
            } // 普通资产保持共同三维位移，以偏移表达真实高度；建筑仍使用五点地基。
            record.validated_transform(&work.scene_id, validation_bounds)?;
        }
        if let Some(validator) = &work.validator {
            // 三维地形已按所属源局部范围校验，不能再交给使用容器范围的建筑校验器。
            // 普通成员仍完整经过地基/占地检查，结果回填原槽，保持混合组与整笔历史的顺序。
            let validated = validate_courtyard_batch(
                validator,
                work.records
                    .iter()
                    .zip(work.presets.iter())
                    .filter(|(record, _)| record.terrain_patch.is_none())
                    .map(|(record, preset)| (record.clone(), preset.clone()))
                    .collect(),
                &Default::default(),
            )?;
            for (record, validated) in work
                .records
                .iter_mut()
                .filter(|record| record.terrain_patch.is_none())
                .zip(validated)
            {
                *record = validated;
            }
        }
        Ok(true)
    })();
    match prepared {
        Ok(false) => return BatchOutput::Waiting(Box::new(work)),
        Err(error) => return BatchOutput::Paste(Err(error)),
        Ok(true) => {}
    }
    let prepared = (operations.members)(
        &work.records,
        base_len,
        &work.scene_id,
        validation_bounds,
        work.patch.as_ref(),
    )
    .and_then(|members| {
        let history = CourtyardBatchChange::new(work.records.clone(), Vec::new())?;
        Ok(PreparedPaste {
            apply: work.records,
            history,
            members,
        })
    });
    BatchOutput::Paste(prepared)
}
