//! 在冻结的承托面上批量恢复跟随姿态。遇到缺页只交付已完成前缀，保留首个未完成下标。
use feathrise_editor_scene_model::placement::grounding::*;
use feathrise_editor_scene_queries::{grounding::*, terrain_ground::TerrainGroundSnapshot};
use feathrise_scene::ClipmapGroundHit;

use bevy::tasks::{AsyncComputeTaskPool, futures::check_ready};

pub const GROUNDING: Grounding = Grounding(advance);

/// 旧任务即使换代仍占原槽。未改值和失败的记录也必须复核，避免覆盖在途时刚修改的模式和位置。
fn advance(
    work: &mut Option<GroundingWork>,
    frame: GroundingFrame,
) -> Option<Result<(usize, Changes), String>> {
    let GroundingFrame {
        terrain,
        structure,
        content,
        start,
        records,
        ground,
    } = frame;
    if let Some(completed) = work.as_mut().and_then(check_ready) {
        *work = None;
        if completed.scene_id == ground.scene_id
            && completed.terrain == terrain
            && completed.structure == structure
            && completed.content == content
            && completed.start == start
            && completed.inputs.len() == records.len()
            && completed
                .inputs
                .iter()
                .zip(records)
                .all(|(input, record)| input.matches_record(record))
        {
            return Some(completed.result);
        }
    }
    if work.is_some() {
        return None;
    }
    let inputs: Vec<_> = records
        .iter()
        .enumerate()
        .map(|(offset, record)| PoseInput::capture(start + offset, record))
        .collect();
    let ground = ground.clone();
    *work = Some(AsyncComputeTaskPool::get().spawn(async move {
        let result = resolve_batch(&inputs, &ground, start);
        GroundingOutput {
            scene_id: ground.scene_id.clone(),
            terrain,
            structure,
            content,
            start,
            inputs,
            result,
        }
    }));
    None
}

pub fn resolve_batch(
    inputs: &[PoseInput],
    ground: &TerrainGroundSnapshot,
    start: usize,
) -> Result<(usize, Changes), String> {
    let mut changes = Vec::new();
    let mut next = start;
    for before in inputs {
        let mut after = before.clone();
        if !after.terrain_patch
            && let Some(binding) = after.binding.as_ref()
        {
            after.pose = ground.bindings.resolve(binding)?;
            if let Some(offset) = binding.local_height_offset {
                after.offset = offset
                    * ground
                        .bindings
                        .pose(&binding.terrain_id)
                        .ok_or("关联地形已不存在")?
                        .scale[1];
            }
        }
        if after.mode.follows_terrain() && !after.terrain_patch {
            // 离地偏移不能改变楼层选择；同一GLB包含屋顶和洞底时仍采原承托层。
            let reference = after.pose.translation[1] - after.offset + 0.5;
            let hit = if let Some(binding) = after.binding.as_ref() {
                ground.support_on(
                    &binding.terrain_id,
                    after.pose.translation[0],
                    after.pose.translation[2],
                    reference,
                )
            } else {
                ground.support_status(
                    after.pose.translation[0],
                    after.pose.translation[2],
                    Some(reference),
                )
            };
            let height = match hit {
                ClipmapGroundHit::Hit(point) => point.y,
                ClipmapGroundHit::WaitingForHeight => break,
                _ => {
                    return Err(format!(
                        "实例{}的原承托面已不存在，请移动、解除关联或删除该内容",
                        after.id
                    ));
                }
            };
            after.pose.translation[1] = height + after.offset;
            if !after.pose.translation[1].is_finite() {
                return Err("跟随地形的离地偏移或解析高度无效".into());
            }
            after.binding = if let Some(binding) = after.binding.as_ref() {
                Some(ground.bind(&binding.terrain_id, after.pose)?)
            } else {
                Some(bind_pose(ground, after.pose, Some(reference))?)
            };
            if let Some(binding) = after.binding.as_mut() {
                binding.local_height_offset = Some(
                    after.offset
                        / ground
                            .bindings
                            .pose(&binding.terrain_id)
                            .ok_or("关联地形已不存在")?
                            .scale[1],
                );
            }
        }
        changes.push(PoseChange {
            before: before.clone(),
            after,
        });
        next = before.index + 1;
    }
    Ok((next, changes))
}
