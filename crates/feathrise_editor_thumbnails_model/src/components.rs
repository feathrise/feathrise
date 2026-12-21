//! 资产缩略图的固定UI槽位、专用实体与跨渲染帧回执。

use bevy::prelude::*;
use bevy::render::extract_component::ExtractComponent;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU8},
};

#[derive(Component, Clone, Default)]
pub struct ViewModeButton;
#[derive(Component)]
pub struct ThumbnailImage(pub usize);
#[derive(Component)]
pub struct ThumbnailPlaceholder(pub usize);
#[derive(Component)]
pub struct ThumbnailStatus(pub usize);
#[derive(Component)]
pub struct ThumbnailIcon {
    pub slot: usize,
    pub part: u8,
}
#[derive(Default)]
pub struct RenderReceipt {
    pub ready: AtomicBool,
    pub failed: AtomicBool,
    pub frames: AtomicU8,
}

/// 分镜以相机完整输出为单位取回执。即使镜头内没有几何，也会输出同一纹理。
#[derive(Component, Clone, ExtractComponent)]
#[extract_app(bevy::render::RenderApp)]
pub struct ThumbnailViewProbe {
    pub target: Handle<Image>,
    pub receipt: Arc<RenderReceipt>,
}

/// 右侧资产列表动态内容容器。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorAssetList;

/// 资产目录动态行。
#[derive(Component)]
pub struct SceneEditorAssetRow {
    /// 固定行池槽位。
    pub slot: usize,
    /// 全目录绝对索引；连续滚动时只换绑可见窗口。
    pub entry_index: Option<usize>,
}

/// 资产行的子文本实体。
#[derive(Component)]
pub struct SceneEditorAssetRowText;

/// 预设详细编辑页；仅活动标签为预设时参与布局。
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct PresetWorkspaceEditorPage;

#[derive(Component)]
pub struct PresetLodThumbnail(pub usize);

/// 每轮装配都附着在插件分配的隐藏根。退役移除标记，旧根的部件无法投递到后一轮任务。
#[derive(Component)]
pub struct ThumbnailAssembly {
    pub key: feathrise_editor_animation_model::media::EmbeddedModelKey,
    pub step: Option<Result<crate::LodPart, String>>,
}
