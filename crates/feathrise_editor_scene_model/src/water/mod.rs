//! 水域会话与静水、河流、瀑布共用的输入和派生操作。每个标签只保存一份水域与掩膜。
use bevy::prelude::{Component, Resource};
use feathrise_scene::{BuiltWaterSurface, WaterSurfaceDescriptor};
use feathrise_scene_content::{SceneId, SceneWaterAsset, SceneWaterEndpoint, SceneWaterLayer};
use std::sync::Arc;

/// 中央视口左上角当前静水体身份徽标；绝对定位且完全穿透鼠标。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorSelectedWaterBadge;

/// 水层静止水位允许的最低世界Y；沿用旧按钮作者域的防损坏边界。
pub const MIN_WATER_LEVEL_METERS: f32 = -10_000.0;
/// 水层静止水位允许的最高世界Y；沿用旧按钮作者域的防损坏边界。
pub const MAX_WATER_LEVEL_METERS: f32 = 10_000.0;
/// 水位输入聚焦时冻结的完整作者目标，防止切换场景、重载或同名层串写。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaterLevelInputTarget {
    /// 输入开始时草稿所属场景；新场景通常都会使用`lake`静水体ID。
    pub scene_id: SceneId,
    /// 场景内稳定层ID，不依赖提交时的当前选择序号。
    pub layer_id: String,
    /// 输入开始时作者修订；任何并发作者修改都会使旧输入明确失效。
    pub authoring_revision: u64,
}

/// 输入框提交给作者域的一次精确水位修改请求。
#[derive(Clone, Debug, PartialEq)]
pub struct WaterLevelSetRequest {
    /// 完整目标身份必须在作者应用时再次核对。
    pub target: WaterLevelInputTarget,
    /// 已通过有限性和编辑器业务范围校验的世界Y米数。
    pub water_level: f32,
}

/// 主世界冻结已解析的材质和同代高度，像素只借用共享快照。后台不查询 ECS。
pub struct WaterPreviewInput {
    pub scene_id: SceneId,
    pub water: Option<SceneWaterAsset>,
    pub layers: Result<Vec<(SceneWaterLayer, Arc<Vec<u8>>, WaterSurfaceDescriptor)>, String>,
    pub heights: Option<Arc<Vec<u16>>>,
    pub terrain_resolution: [u32; 2],
    pub world_min: [f32; 2],
    pub world_max: [f32; 2],
    pub base_height: f32,
    pub height_scale: f32,
}

/// 直接输入、实时拖动、撤销与预览必须采用相同的连接规则，不能各自推导端点。
#[derive(Resource, Clone, Copy)]
pub struct WaterNetwork {
    pub sync: fn(&mut SceneWaterAsset),
    pub validate: fn(&SceneWaterAsset, &SceneId) -> Result<(), String>,
    pub endpoint_height: fn(&SceneWaterAsset, &SceneWaterEndpoint) -> Option<f32>,
    pub set_level: fn(&mut SceneWaterAsset, &WaterLevelSetRequest) -> Result<(String, f32, f32), String>,
    pub build_preview: fn(WaterPreviewInput) -> Result<Vec<BuiltWaterSurface>, String>,
}
