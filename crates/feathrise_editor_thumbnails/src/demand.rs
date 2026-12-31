//! 统一固定栏、浮窗和显式纹理的需求。后台检查只允许一个在途任务，迟到结果按代号丢弃。

use super::{constants::*, io::inspect_page, resources::ThumbnailState, types::*};
use bevy::prelude::*;
use bevy::tasks::{IoTaskPool, futures::check_ready};
use feathrise_scene_content::SceneAssetKind;
use feathrise_editor_thumbnails_model::{SharedThumbnailDemand, ThumbnailCache, ThumbnailLodOwner, ThumbnailWindow};

/// 原子替换可以保持原长度和修改时间。收到确切的写回回执时不能仅依赖下一次文件戳检查。
pub(super) fn source_changed(
    event: On<feathrise_editor_thumbnails_model::ThumbnailSourceChanged>,
    mut state: ResMut<ThumbnailState>,
    mut cache: ResMut<ThumbnailCache>,
) {
    let path = &event.event().0;
    cache.remove(path);
    if state.paths.contains(path) {
        // 先使在途检查与 GPU 任务失效，旧结果不能在同帧或重开卡片后重新发布。
        state.epoch = state.epoch.wrapping_add(1);
        state.inspect_after = 0.0;
        state.reload_paths.insert(path.clone());
    }
}

pub fn sync_demand(
    catalog: Res<ThumbnailWindow>,
    time: Res<Time<Real>>,
    mut state: ResMut<ThumbnailState>,
    mut cache: ResMut<ThumbnailCache>,
    shared: Option<Res<SharedThumbnailDemand>>,
    owner: Option<Res<ThumbnailLodOwner>>,
) {
    state.lods.set_owner(owner.and_then(|owner| owner.0));
    let enabled = catalog.enabled;
    let start = catalog.visible_start;
    let count = catalog.entries.len();
    let shared_items = shared.as_ref().map(|shared| shared.items.as_slice()).unwrap_or(&[]);
    let explicit_textures = shared.as_ref().map(|shared| shared.explicit_textures.as_slice()).unwrap_or(&[]);
    let identity = (enabled || !shared_items.is_empty()).then(|| WindowKey {
        folder: if shared_items.is_empty() { catalog.current_folder.clone() }
            else { format!("<files:{}>{}", shared.as_ref().unwrap().revision, catalog.current_folder) },
        start, count,
        revision: catalog.applied_revision,
    });
    if identity != state.identity {
        state.epoch = state.epoch.wrapping_add(1); // 关闭、换页和目录换代都撤销旧检查及GPU任务。
        state.inspect_after = 0.0;
        state.paths.clear();
        state.explicit_textures.clear();
        if let Some(key) = &identity {
            // 作者槽位始终进入需求，资产栏的可见卡片达到缓存上限时也保留槽位预览。
            state.explicit_textures.extend_from_slice(explicit_textures);
            state.paths.extend_from_slice(explicit_textures);
            let refresh = state
                .last_catalog
                .as_ref()
                .is_some_and(|old| old.folder == key.folder && old.revision != key.revision);
            state.paths.extend(catalog
                .entries
                .iter()
                .filter(|entry| {
                    enabled && !entry.is_directory
                        && matches!(entry.kind, SceneAssetKind::Scene | SceneAssetKind::Texture)
                        && !explicit_textures.contains(&entry.asset_path)
                })
                .map(|entry| entry.asset_path.clone()));
            for (path, _) in shared_items {
                if state.paths.len() >= CACHE_CAPACITY { break; }
                if !state.paths.contains(path) { state.paths.push(path.clone()); }
            }
            if refresh {
                let paths = state.paths.clone();
                for path in paths {
                    if let Some(entry) = cache.get_mut(&path)
                        && entry.source.is_ok()
                        && matches!(entry.result, ThumbnailResult::Failed(_))
                    {
                        entry.result = ThumbnailResult::Queued;
                        state.reload_paths.insert(path); // 显式刷新可重试已知源的加载失败/超时。
                    }
                }
            }
            state.used = state.used.wrapping_add(1);
            let used = state.used;
            for path in state.paths.clone() {
                if let Some(entry) = cache.get_mut(&path) {
                    entry.used = used;
                }
            }
            state.last_catalog = Some(key.clone());
        }
        state.identity = identity;
    }
    if let Some(result) = state.inspection.as_mut().and_then(check_ready) {
        state.inspection = None; // 旧任务真正结束才释放单飞槽，不假定取消句柄能抢占IO。
        if state.identity.is_some() && result.epoch == state.epoch {
            adopt_inspection(&mut state, &mut cache, result);
        }
    }
    let now = time.elapsed_secs_f64();
    if state.identity.is_none()
        || state.inspection.is_some()
        || now < state.inspect_after
        || state.paths.is_empty()
    {
        return;
    }
    let mut inputs: Vec<_> = catalog
        .entries
        .iter()
        .filter(|entry| enabled && state.paths.contains(&entry.asset_path))
        .map(|entry| InspectionInput {
            path: entry.asset_path.clone(),
            kind: entry.kind,
            explicit_texture: explicit_textures.contains(&entry.asset_path),
            previous: cache
                .get(&entry.asset_path)
                .and_then(|entry| entry.source.as_ref().ok())
                .cloned(),
        })
        .collect();
    for (path, kind) in shared_items {
        if state.paths.contains(path) && !inputs.iter().any(|input| &input.path == path) {
            inputs.push(InspectionInput { path: path.clone(), kind: *kind,
                explicit_texture: explicit_textures.contains(path),
                previous: cache.get(path).and_then(|entry| entry.source.as_ref().ok()).cloned() });
        }
    }
    let root = feathrise_editor_core::workspace_asset_root(); // 缩略图检查与AssetServer加载必须读取同一工程。
    let epoch = state.epoch;
    state.inspection =
        Some(IoTaskPool::get().spawn(async move { inspect_page(root, epoch, inputs) }));
    state.inspect_after = now + RECHECK_SECONDS;
}

pub(super) fn adopt_inspection(state: &mut ThumbnailState, cache: &mut ThumbnailCache, result: InspectionResult) {
    if result.epoch != state.epoch || state.identity.is_none() {
        return;
    }
    for (path, source) in result.sources {
        if !state.paths.contains(&path)
            || cache
                .get(&path)
                .is_some_and(|entry| entry.source == source)
        {
            continue;
        }
        if !state.make_room(cache, &path) { continue; } // 当前超大视口也不能突破64张快照预算，其他卡片保留类型占位。
        if source.is_ok() && cache.contains_key(&path) {
            state.reload_paths.insert(path.clone());
        }
        let outcome = match &source {
            Ok(_) => ThumbnailResult::Queued,
            Err(error) => ThumbnailResult::Failed(error.clone()),
        };
        state.used = state.used.wrapping_add(1);
        let used = state.used;
        cache.insert(
            path,
            CacheEntry {
                source,
                result: outcome,
                used,
            },
        );
    }
}
