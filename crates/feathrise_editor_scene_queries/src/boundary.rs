//! 边界预览与校验只借用同一份 SDK 实时覆盖，不为编辑器复制碰撞状态。
use bevy::prelude::*;
use feathrise_editor_scene_model::boundary::BoundaryLiveOverrideState;
use feathrise_scene::DynamicSceneBoundaryOverride;
use feathrise_scene_content::{SceneBoundariesAsset, SceneId};

/// 同一场景文档在撤销、重开、保存时仍沿用自己的驻留身份。
#[derive(Resource)]
pub struct BoundaryOverride(
    pub Box<dyn FnMut(Option<&SceneId>, u64, Option<&SceneBoundariesAsset>, bool,
        ResMut<'_, BoundaryLiveOverrideState>, ResMut<'_, DynamicSceneBoundaryOverride>) + Send + Sync>,
);

/// 非当前玩法场景只核对完整作者文档。已发布的同修订覆盖可直接复用。
pub struct BoundaryCheck<'a> {
    pub scene_id: &'a SceneId,
    pub revision: u64,
    pub bounds: Rect,
    pub document: &'a SceneBoundariesAsset,
    pub source: Option<&'a DynamicSceneBoundaryOverride>,
}

#[derive(Resource)]
pub struct BoundaryValidation(
    pub Box<dyn FnMut(BoundaryCheck<'_>) -> std::task::Poll<Result<(), String>> + Send + Sync>,
);
