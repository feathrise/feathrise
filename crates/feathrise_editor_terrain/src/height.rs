//! 稀疏高度只用 SDK 的同一作者会话。文件预取与格点计算分池，全部页就绪后一次归还候选。
use bevy::tasks::{AsyncComputeTaskPool, IoTaskPool, Task};
use feathrise_editor_scene_model::terrain::height::{HeightOutcome, HeightRequest, SparseTerrainTaskSuccess as Success};
use feathrise_scene_content::{SparseTerrainAuthorSession, SparseTerrainBrushKind};
use feathrise_scene_save::SparseHeightSave as _;

fn finish(author: SparseTerrainAuthorSession, result: Result<Success, String>) -> HeightOutcome {
    HeightOutcome { author: Some(author), result }
}

pub(crate) fn start(request: HeightRequest) -> Task<HeightOutcome> {
    use HeightRequest::*;
    match request {
        Load { root, scene, source } => IoTaskPool::get().spawn(async move {
            let loaded = if let Some((id, path)) = source {
                SparseTerrainAuthorSession::load_source(&root, &scene, id.as_ref(), &path)
            } else {
                SparseTerrainAuthorSession::load(&root, &scene)
            };
            match loaded {
                Ok(author) => finish(author, Ok(Success::Loaded)),
                Err(error) => HeightOutcome { author: None, result: Err(error) },
            }
        }),
        Prefetch(mut author, sample) => IoTaskPool::get().spawn(async move {
            // 唯一作者会话在 IO worker 内串行加载至多四块，不把块数量复制回主线程。
            let result = author.prefetch_world_sample_tiles(sample[0], sample[1])
                .map(|_| Success::CursorPrefetched);
            finish(author, result)
        }),
        Save(mut author) => IoTaskPool::get().spawn(async move {
            let result = author.save_dirty().map(|dirty_tiles| Success::Saved { dirty_tiles });
            finish(author, result)
        }),
        Brush(mut author, mut input, footprint) => IoTaskPool::get().spawn(async move {
            let prefetch = author.prefetch_scaled_brush_tiles(input, footprint).and_then(|_| {
                if input.kind == SparseTerrainBrushKind::Flatten && input.flatten_target_meters.is_none() {
                    author.prefetch_world_sample_tiles(input.center_xz[0], input.center_xz[1])?;
                    input.flatten_target_meters = Some(
                        author.sample_world_height(input.center_xz[0], input.center_xz[1])?
                            .ok_or("压平中心高度块预取后仍不可用")?,
                    );
                }
                Ok(())
            });
            if let Err(error) = prefetch {
                return finish(author, Err(error));
            }
            AsyncComputeTaskPool::get().spawn(async move {
                let result = author.apply_scaled_brush_loaded(input, footprint).and_then(|brush| {
                    let tiles = author.tile_snapshots_for_changes(&brush.changes)?;
                    Ok(Success::Brushed {
                        changes: brush.changes,
                        dirty_tiles: brush.dirty_tiles,
                        flatten_target_meters: input.flatten_target_meters,
                        tiles,
                    })
                });
                finish(author, result)
            }).await
        }),
        Replay(mut author, changes, undoing) => IoTaskPool::get().spawn(async move {
            // 完整笔划可以超过一次刷印的工作量，必须先校验所有页，成功后才允许推进历史。
            if let Err(error) = author.verify_source_version()
                .and_then(|()| author.prefetch_change_tiles(&changes))
            {
                return finish(author, Err(error));
            }
            AsyncComputeTaskPool::get().spawn(async move {
                let result = author.prepare_history_changes_loaded(changes, !undoing)
                    .and_then(|edit| author.install_prepared_edit(edit))
                    .map(|applied| Success::Replayed {
                        tiles: applied.live_tiles,
                        rollback: applied.rollback,
                    });
                finish(author, result)
            }).await
        }),
        Building(mut author, changes, undoing) => IoTaskPool::get().spawn(async move {
            // 建筑平台使用自身有限候选预算，不能复用无单刷上限的历史回放。
            if let Err(error) = author.verify_source_version()
                .and_then(|()| author.prefetch_prepared_change_tiles(&changes))
            {
                return finish(author, Err(error));
            }
            AsyncComputeTaskPool::get().spawn(async move {
                let result = author.prepare_changes_loaded(changes, !undoing).map(Success::BuildingReplayed);
                finish(author, result)
            }).await
        }),
        Rollback(mut author, rollback, rejected_tiles) => AsyncComputeTaskPool::get().spawn(async move {
            // 安装和回滚持有同一个私有作者，旧脏集合与修订也随旧页精确恢复。
            let result = author.rollback_prepared_edit(rollback).map(|()| Success::ReplayRolledBack);
            drop(rejected_tiles);
            finish(author, result)
        }),
    }
}

#[cfg(test)]
mod tests;
