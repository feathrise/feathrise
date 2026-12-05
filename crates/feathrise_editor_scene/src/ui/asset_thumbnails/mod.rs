//! 资产浏览器可切换的静态缩略图：十二槽网格、串行GPU烘焙和有限缓存。
//! 【功能设计】列表身份、选择和大预览不变；只有当前可见缩略图按需生成。
//! 文件检查单飞后台执行，场景分帧隔离/退役，完整GPU回执与文件身份一致才采用。

use crate::SceneEditorSystemSet;
use bevy::{camera::visibility::VisibilitySystems, prelude::*};

mod components;
mod constants;
mod demand;
mod io;
mod jobs;
mod mesh_lods;
#[cfg(feature = "validation")]
pub(crate) use mesh_lods::validation_lod_progress;
mod presentation;
mod render;
mod resources;
mod shared;
mod types;

pub(crate) use presentation::{spawn_thumbnail_nodes, grid_layout};
pub(crate) use constants::{TILE_HEIGHT, TILE_GAP};
pub(crate) use shared::{SharedThumbnailDemand, SharedThumbnails};
pub(in crate::ui) use components::{RenderReceipt, ThumbnailViewProbe, ViewModeButton};

#[derive(SystemSet, Debug, Clone, Copy, Hash, PartialEq, Eq)]
pub(crate) struct SharedDemandSet;

/// 读取已完成 GPU 烘焙且实际显示在目标卡片上的新图，避免用旧占位图作为验收证据。
#[cfg(feature = "validation")]
pub(in crate::ui) fn validation_visible_thumbnail(world: &World, row: Entity, path: &str) -> Option<(u64, UVec2)> {
    let state = world.get_resource::<resources::ThumbnailState>()?;
    let cached = state.cache.get(path)?;
    let source = cached.source.as_ref().ok()?;
    let types::ThumbnailResult::Ready(handle) = &cached.result else { return None; };
    let slot = world.get::<crate::components::SceneEditorAssetRow>(row)?.slot;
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
pub(crate) fn validation_cached_thumbnail(world: &World, path: &str) -> Option<(Handle<Image>, u64, UVec2)> {
    let state = world.get_resource::<resources::ThumbnailState>()?;
    let cached = state.cache.get(path)?;
    let source = cached.source.as_ref().ok()?;
    let types::ThumbnailResult::Ready(handle) = &cached.result else { return None; };
    let texture = world.get_resource::<Assets<Image>>()?.get(handle)?.texture_descriptor.size;
    Some((handle.clone(), source.primary.length, UVec2::new(texture.width, texture.height)))
}

pub(crate) fn install(app: &mut App) {
    super::asset_preview::compatible_texture::install(app); // 独立缩略图夹具与正式编辑器使用相同私有加载器。
    app.init_resource::<resources::ThumbnailState>()
        .init_resource::<SharedThumbnailDemand>()
        .add_systems(
            Update,
            demand::control_view_mode
                .after(
                    super::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard,
                )
                .in_set(SceneEditorSystemSet::Input),
        )
        .add_systems(
            Update,
            (
                demand::sync_demand,
                jobs::poll_reloaded_assets,
                jobs::drive_jobs,
                jobs::retire_nodes,
            )
                .chain()
                .in_set(SharedDemandSet)
                .after(crate::asset_catalog::poll_asset_scan)
                .in_set(SceneEditorSystemSet::Tasks),
        )
        .add_systems(
            Update,
            presentation::sync_presentation
                .after(super::rows::sync_asset_rows)
                .after(super::rows::sync_dynamic_list_layouts)
                .in_set(SceneEditorSystemSet::Presentation),
        )
        .add_systems(
            PostUpdate,
            jobs::advance_scene
                .after(TransformSystems::Propagate)
                // 包围盒未发布时任务会等后续帧，保留本帧隐藏与退役早于可见性传播。
                .before(VisibilitySystems::VisibilityPropagate),
        )
        // 正文换页当帧即可给新卡片绑定已烘焙的图，需求读取的是完成裁剪后的几何。
        .add_systems(PostUpdate, mesh_lods::sync_cards.after(bevy::ui::UiSystems::PostLayout))
        .add_observer(jobs::world_ready);
    render::install(app);
}

#[cfg(test)]
mod tests;

/// 布局夹具只安装原表现系统，不启动缩略图IO、GPU烘焙或增加相机。
#[cfg(test)]
pub(crate) fn install_presentation_test(app: &mut App) {
    app.init_resource::<resources::ThumbnailState>()
        .init_resource::<SharedThumbnailDemand>()
        .add_systems(
            Update,
            presentation::sync_presentation
                .after(super::rows::sync_asset_rows)
                .after(super::rows::sync_dynamic_list_layouts),
        );
}
