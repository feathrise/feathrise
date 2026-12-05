//! 资产缩略图的固定UI槽位、专用实体与跨渲染帧回执。

use bevy::prelude::*;
use bevy::render::extract_component::ExtractComponent;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU8, Ordering},
};

#[derive(Component, Clone, Default)]
pub(in crate::ui) struct ViewModeButton;
#[derive(Component)]
pub(super) struct ThumbnailImage(pub usize);
#[derive(Component)]
pub(super) struct ThumbnailPlaceholder(pub usize);
#[derive(Component)]
pub(super) struct ThumbnailStatus(pub usize);
#[derive(Component)]
pub(super) struct ThumbnailIcon {
    pub slot: usize,
    pub part: u8,
}
#[derive(Component)]
pub(super) struct ThumbnailCamera;
#[derive(Component)]
pub(super) struct ThumbnailRoot;

#[derive(Default)]
pub(in crate::ui) struct RenderReceipt {
    pub ready: AtomicBool,
    pub failed: AtomicBool,
    pub frames: AtomicU8,
}

impl RenderReceipt {
    pub(super) fn observe(&self, complete: bool) {
        if complete {
            // 连续两次真实提交可以跨过首次入队时仍未刷新的绘制绑定。
            if self.frames.fetch_add(1, Ordering::AcqRel) >= 1 {
                self.ready.store(true, Ordering::Release);
            }
        } else {
            self.frames.store(0, Ordering::Release);
        }
    }
}

/// 分镜以相机完整输出为单位取回执。即使镜头内没有几何，也会输出同一纹理。
#[derive(Component, Clone, ExtractComponent)]
#[extract_app(bevy::render::RenderApp)]
pub(in crate::ui) struct ThumbnailViewProbe {
    pub target: Handle<Image>,
    pub receipt: Arc<RenderReceipt>,
}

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
