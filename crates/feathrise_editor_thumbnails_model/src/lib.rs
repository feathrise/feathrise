//! 固定资产栏、文件窗口、预设和分镜共用的缩略图契约。队列与渲染系统由宿主并列安装。

mod components;
mod resources;
mod types;
pub use components::*;
pub use resources::*;
pub use types::*;

use bevy::prelude::*;

#[derive(SystemSet, Debug, Clone, Copy, Hash, PartialEq, Eq)]
pub struct SharedDemandSet;

/// 保存方已核验并替换资产的实际内容，路径相对于当前工程的 assets 目录。
#[derive(Event)]
pub struct ThumbnailSourceChanged(pub String);

#[derive(SystemSet, Debug, Clone, Copy, Hash, PartialEq, Eq)]
pub struct ThumbnailPresentationSet;

pub const CACHE_CAPACITY: usize = 64; // RGBA快照最多16MiB，原始模型和纹理不进入缓存。
pub const TILE_HEIGHT: f32 = 118.0; // 目录完整高度、虚拟窗口与定位共用实际卡片几何。
pub const TILE_GAP: f32 = 5.0;

/// 读取已完成 GPU 烘焙且实际显示在目标卡片上的新图，避免用旧占位图作为验收证据。
#[cfg(feature = "validation")]
pub fn validation_visible_thumbnail(world: &World, row: Entity, path: &str) -> Option<(u64, UVec2)> {
    let state = world.get_resource::<ThumbnailCache>()?;
    let cached = state.get(path)?;
    let source = cached.source.as_ref().ok()?;
    let types::ThumbnailResult::Ready(handle) = &cached.result else { return None; };
    let slot = world.get::<SceneEditorAssetRow>(row)?.slot;
    let images = world.get_resource::<Assets<Image>>()?;
    let texture = images.get(handle)?.texture_descriptor.size;
    world.get::<Children>(row)?.iter().find_map(|child| {
        let marker = world.get::<components::ThumbnailImage>(child)?;
        let image = world.get::<ImageNode>(child)?;
        let node = world.get::<Node>(child)?;
        let size = world.get::<ComputedNode>(child)?.size();
        (marker.0 == slot && &image.image == handle && node.display != Display::None && size.min_element() > 1.0)
            .then_some((source.primary.length, UVec2::new(texture.width, texture.height)))
    })
}

/// 共享缓存只在原串行烘焙完成后发布；文件窗验收还会核对同一Handle实际挂到该行。
#[cfg(feature = "validation")]
pub fn validation_cached_thumbnail(world: &World, path: &str) -> Option<(Handle<Image>, u64, UVec2)> {
    let state = world.get_resource::<ThumbnailCache>()?;
    let cached = state.get(path)?;
    let source = cached.source.as_ref().ok()?;
    let types::ThumbnailResult::Ready(handle) = &cached.result else { return None; };
    let texture = world.get_resource::<Assets<Image>>()?.get(handle)?.texture_descriptor.size;
    Some((handle.clone(), source.primary.length, UVec2::new(texture.width, texture.height)))
}


#[cfg(feature = "validation")]
pub fn validation_lod_progress(world: &World) -> Result<String, String> {
    (world.get_resource::<LodProgress>().ok_or("未安装公共缩略图服务")?.0)(world)
}
