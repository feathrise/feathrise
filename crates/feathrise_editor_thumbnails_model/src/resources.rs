//! 文件桌面的有界需求入口；所有文件窗与固定栏共用原64张缓存、单IO检查和唯一串行相机。

use super::{CacheEntry, ThumbnailResult, VisibleEntry};
use feathrise_editor_animation_model::media::CompatiblePreviewTexture;
use std::collections::HashMap;
use bevy::{ecs::system::SystemParam, prelude::*};
use feathrise_scene_content::SceneAssetKind;

#[derive(Resource, Default)]
pub struct SharedThumbnailDemand {
    pub revision: u64,
    pub items: Vec<(String, SceneAssetKind)>,
    pub explicit_textures: Vec<String>,
}

impl SharedThumbnailDemand {
    pub const CAPACITY: usize = super::CACHE_CAPACITY;

    pub fn replace(&mut self, mut items: Vec<(String, SceneAssetKind)>, explicit_textures: Vec<String>) {
        // 大窗口可以显示更多条目，排入后台的不同缩略图仍受原缓存预算约束。
        items.truncate(Self::CAPACITY);
        if self.items != items || self.explicit_textures != explicit_textures {
            self.items = items;
            self.explicit_textures = explicit_textures;
            self.revision = self.revision.wrapping_add(1);
        }
    }
}

#[derive(SystemParam)]
pub struct SharedThumbnails<'w> {
    state: Option<Res<'w, ThumbnailCache>>,
}

impl SharedThumbnails<'_> {
    pub fn image(&self, path: &str) -> Option<Handle<Image>> {
        match &self.state.as_ref()?.get(path)?.result {
            ThumbnailResult::Ready(image) => Some(image.clone()),
            _ => None,
        }
    }

    pub fn failed(&self, path: &str) -> bool {
        self.state.as_ref().and_then(|state| state.get(path))
            .is_some_and(|entry| matches!(entry.result, ThumbnailResult::Failed(_)))
    }
}

#[derive(Resource, Default, Deref, DerefMut)]
pub struct ThumbnailCache(pub HashMap<String, CacheEntry>);

/// 只缓存固定行池覆盖的可见窗口。目录、历史、输入门和焦点仍由场景会话维护。
#[derive(Resource, Default)]
pub struct ThumbnailWindow {
    pub open: bool,
    pub available: bool,
    pub enabled: bool,
    pub current_folder: String,
    pub applied_revision: u64,
    pub visible_start: usize,
    pub entries: Vec<VisibleEntry>,
    pub page: Option<Rect>,
    pub column_width: f32,
}

#[derive(Resource, Default)]
pub struct ThumbnailLodOwner(pub Option<(u64, u64)>);

/// 私有图片加载槽由中央预览与缩略图共用，容量重试必须查询同一许可池。
#[derive(Resource)]
pub struct RetryPreview(pub fn(&AssetServer, &Handle<CompatiblePreviewTexture>, &str) -> bool);

#[cfg(feature = "validation")]
#[derive(Resource)]
pub struct LodProgress(pub fn(&World) -> Result<String, String>);
