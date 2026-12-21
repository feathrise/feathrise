//! 传送点控件与场景作者会话共享的数据和调度顺序。
pub mod components;
mod handoff;
pub use handoff::PortalPreviewHandoff;

use bevy::prelude::*;
use feathrise_scene_content::{SceneBoundariesAsset, SceneId, ScenePortalRecord};

#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PortalBadgeSetup;
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PortalPreviewCleanup;

/// 玩法和编辑器共用的世界标签只由当前相机驱动。
#[derive(Resource, Default)]
pub struct PortalViewportVisible(pub bool);

/// 当前会话借出草稿几何，方向派生在同身份完成后原位交换记录，不复制整张草稿。
pub struct PortalGeometry<'a> {
    pub scene: &'a SceneId,
    pub portal_revision: u64,
    pub boundary_revision: u64,
    pub boundaries: Option<&'a SceneBoundariesAsset>,
    pub portals: &'a mut Vec<ScenePortalRecord>,
}

#[derive(Default)]
pub struct PortalDirectionResult {
    pub replaced: bool,
    pub refresh: Vec<ScenePortalRecord>,
}

/// 单飞计算和待发布队列只属于传送点插件。调用方只接收本帧需刷新的预览记录。
#[derive(Resource)]
pub struct PortalDirections(
    pub Box<dyn FnMut(Option<PortalGeometry<'_>>) -> PortalDirectionResult + Send + Sync>,
);

/// 场景先投影当前草稿和目标文档，插件按数量增删行，场景再为实体绑定稳定身份。
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PortalListsPrepared;

#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PortalRowsBound;

#[derive(Resource, Default)]
pub struct PortalLists {
    pub visible: bool,
    pub current_count: usize,
    pub target_count: usize,
    pub current_title: String,
    pub target_title: String,
    pub summary: String,
}

/// 每个真实行只保留短名称；点击时依旧按稳定 ID 查询实时草稿与完整到达坐标。
#[derive(Component, Default)]
pub struct PortalRowCaption {
    pub text: Option<String>,
    pub selected: bool,
}
