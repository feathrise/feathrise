//! 已解析的水面材质和地形快照只进入运行预览，水位编辑仍以作者数据为准。
use bevy::prelude::Resource;
use feathrise_editor_scene_model::water::WaterLevelSetRequest;
use feathrise_scene::{PreparedWaterSurface, WaterSurfaceDescriptor};
use feathrise_scene_content::{SceneId, SceneWaterAsset, SceneWaterEndpoint, SceneWaterLayer};
use std::sync::Arc;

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
    pub build_preview: fn(WaterPreviewInput) -> Result<Vec<PreparedWaterSurface>, String>,
}
