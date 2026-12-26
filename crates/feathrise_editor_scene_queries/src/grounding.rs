//! 贴地任务在同一地形修订上选择实体绑定，仅借用本帧允许捕获的记录。
use crate::terrain_ground::TerrainGroundSnapshot;
use bevy::prelude::Resource;
use feathrise_editor_scene_model::placement::grounding::{Changes, GroundingWork};
use feathrise_scene_content::{ScenePlacementRecord, SceneTerrainBinding, TerrainObjectTransform};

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

/// 只借用本帧预算覆盖的连续记录；后台不得持有场景草稿。
pub struct GroundingFrame<'a> {
    pub terrain: u64,
    pub structure: u64,
    pub content: Option<[u64; 7]>,
    pub start: usize,
    pub records: &'a [ScenePlacementRecord],
    pub ground: &'a std::sync::Arc<TerrainGroundSnapshot>,
}

#[derive(Resource, Clone, Copy)]
pub struct Grounding(
    pub fn(&mut Option<GroundingWork>, GroundingFrame) -> Option<Result<(usize, Changes), String>>,
);
