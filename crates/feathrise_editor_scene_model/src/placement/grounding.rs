//! 只传姿态和承托身份。场景在采用前按完整输入复核这批记录，失败也不能沿用过期输入。
use super::pose::{placement_rotation, placement_supports_full_rotation, set_placement_rotation};
use crate::terrain_ground::TerrainGroundSnapshot;
use bevy::prelude::*;
use feathrise_scene_content::{
    ScenePlacementHeightMode, ScenePlacementRecord, SceneTerrainBinding, TerrainObjectTransform,
};

/// 承托关系保存完整局部朝向，原本只有 Y 轴的记录保留角度原值。
pub fn binding_pose(record: &ScenePlacementRecord) -> TerrainObjectTransform {
    let pose = TerrainObjectTransform {
        translation: record.translation,
        yaw_degrees: record.yaw_degrees,
        scale: record.scale,
        ..Default::default()
    };
    let rotation = placement_rotation(record);
    if rotation.x == 0.0 && rotation.z == 0.0 {
        pose
    } else {
        pose.with_rotation(rotation)
    }
}

/// 首次绑定和后台重贴地均须在同一份真实承托面中选层，不允许未命中时回退到零平面。
pub fn bind_pose(
    ground: &TerrainGroundSnapshot,
    pose: TerrainObjectTransform,
    reference: Option<f32>,
) -> Result<SceneTerrainBinding, String> {
    let Some((id, _)) =
        ground.support_identity(pose.translation[0], pose.translation[2], reference)?
    else {
        return Err("内容落点没有真实地形承托面".into());
    };
    ground.bind(&id, pose)
}

/// 水域覆盖和模型目录不参与贴地；避免固定记录的大型附属集合进入主线程克隆路径。
#[derive(Clone, PartialEq)]
pub struct PoseInput {
    pub index: usize,
    pub id: String,
    pub pose: TerrainObjectTransform,
    pub mode: ScenePlacementHeightMode,
    pub offset: f32,
    pub binding: Option<SceneTerrainBinding>,
    pub terrain_patch: bool,
}

impl PoseInput {
    pub fn capture(index: usize, record: &ScenePlacementRecord) -> Self {
        Self {
            index,
            id: record.id.clone(),
            pose: binding_pose(record),
            mode: record.height_mode,
            offset: record.terrain_offset,
            binding: record.terrain_binding.clone(),
            terrain_patch: record.terrain_patch.is_some(),
        }
    }

    pub fn matches_record(&self, record: &ScenePlacementRecord) -> bool {
        self.id == record.id
            && self.mode == record.height_mode
            && self.offset == record.terrain_offset
            && self.pose == binding_pose(record)
            && self.binding == record.terrain_binding
            && self.terrain_patch == record.terrain_patch.is_some()
    }
}

pub struct PoseChange {
    pub before: PoseInput,
    pub after: PoseInput,
}

impl PoseChange {
    /// 只写后台负责的姿态字段；其他作者属性不被迟到快照覆盖。
    pub fn apply(self, records: &mut [ScenePlacementRecord]) -> Option<ScenePlacementRecord> {
        if self.before == self.after {
            return None;
        }
        let record = &mut records[self.before.index];
        let rotation = self.after.pose.rotation();
        if self.before.pose.rotation() != rotation {
            if placement_supports_full_rotation() {
                set_placement_rotation(record, rotation).ok()?;
            }
            if !placement_supports_full_rotation()
                || (self.after.pose.pitch_degrees == 0.0 && self.after.pose.roll_degrees == 0.0)
            {
                record.yaw_degrees = self.after.pose.yaw_degrees;
            }
        }
        record.translation = self.after.pose.translation;
        record.scale = self.after.pose.scale;
        record.terrain_offset = self.after.offset;
        record.terrain_binding = self.after.binding;
        Some(record.clone())
    }
}

pub type Changes = Vec<PoseChange>;

/// 只借用本帧预算覆盖的连续记录；后台不得持有场景草稿。
pub struct GroundingFrame<'a> {
    pub terrain: u64,
    pub structure: u64,
    pub content: Option<[u64; 7]>,
    pub start: usize,
    pub records: &'a [ScenePlacementRecord],
    pub ground: &'a std::sync::Arc<TerrainGroundSnapshot>,
}

pub struct GroundingOutput {
    pub scene_id: feathrise_scene_content::SceneId,
    pub terrain: u64,
    pub structure: u64,
    pub content: Option<[u64; 7]>,
    pub start: usize,
    pub inputs: Vec<PoseInput>,
    pub result: Result<(usize, Changes), String>,
}

pub type GroundingWork = bevy::tasks::Task<GroundingOutput>;

#[derive(Resource, Clone, Copy)]
pub struct Grounding(
    pub fn(&mut Option<GroundingWork>, GroundingFrame) -> Option<Result<(usize, Changes), String>>,
);
