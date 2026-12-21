//! 串行烘焙相机、模型根与逐网格 GPU 探针，只有整视图探针由分镜共用。

use bevy::prelude::*;
use bevy::render::extract_component::ExtractComponent;
use std::sync::Arc;
pub(super) use feathrise_editor_thumbnails_model::{RenderReceipt, ThumbnailViewProbe};

#[derive(Component)]
pub(super) struct ThumbnailCamera;
#[derive(Component)]
pub struct ThumbnailRoot;

/// 每个网格与任务持有同一票据，旧RenderApp帧无法确认下一张快照。
#[derive(Component, Clone, ExtractComponent)]
#[extract_app(bevy::render::RenderApp)]
pub(super) struct ThumbnailProbe {
    pub camera: Entity,
    pub target: Handle<Image>,
    pub mesh: Handle<Mesh>,
    pub material: Handle<StandardMaterial>,
    pub receipt: Arc<RenderReceipt>,
}
