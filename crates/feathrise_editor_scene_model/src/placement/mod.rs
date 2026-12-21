//! 摆放与场景会话之间传递实例身份、冻结输入和候选结果。历史栈和草稿留在会话中。
pub mod batch;
pub mod grounding;
pub mod guides;
pub mod instances;
pub mod local_lights;
pub mod pose;
pub mod selection;
pub mod transform;
pub mod wind_zones;

use bevy::prelude::*;
use feathrise_scene_content::ScenePlacementAssetTarget;

/// 场景先核对当前文档、相机与输入归属，再发布当帧点放信息。无命中时仍须清空位置。
#[derive(Resource, Default)]
pub struct BasicShapePreview {
    pub target: Option<ScenePlacementAssetTarget>,
    pub point: Option<Vec3>,
}

#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct SampleBasicShape;
