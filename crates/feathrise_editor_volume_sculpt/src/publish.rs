//! 一个完整候选一次发布。所有权和历史由场景在联合采用前后核验，洞口和索引由本域维护。
use bevy::prelude::*;
use feathrise_editor_scene_queries::volume_sculpt::{Adoption, VolumeAuthoringState, VolumeSaveFile};
use feathrise_scene_content::ScenePlacementsAsset;

pub(super) fn publish(
    state: &mut VolumeAuthoringState,
    placements: &mut ScenePlacementsAsset,
    bounds: Rect,
    structure_revision: u64,
    pending: Adoption,
) -> Result<String, String> {
    let records = &mut placements.placements;
    // 完整作者覆盖也要有效；拒绝候选时草稿、文件、预览、历史必须保持同一旧版本。
    let (id, hole) = match &pending.next {
        Some(next) => {
            let hole = next
                .record
                .terrain_cutout(bounds)?
                .ok_or("三维雕刻缺少作者覆盖")?;
            (next.record.id.clone(), Some(hole))
        }
        None => (
            pending
                .expected
                .as_ref()
                .ok_or("缺少三维区域ID")?
                .id
                .clone(),
            None,
        ),
    };
    match &pending.next {
        Some(snapshot) if pending.index == records.len() => records.push(snapshot.record.clone()),
        Some(snapshot) if pending.index < records.len() => {
            records[pending.index] = snapshot.record.clone()
        }
        None if records.len().checked_sub(1) == Some(pending.index) => {
            records.pop();
        }
        _ => return Err("三维历史须保持摆放追加顺序".into()),
    }
    if let Some(pos) = state.files.iter().position(|f| f.placement_id == id) {
        state.retired_files.push(state.files.swap_remove(pos));
    }
    if let Some(snapshot) = &pending.next {
        state.register_source(&snapshot.source);
        if let Some(bytes) = pending.bytes {
            state.files.push(VolumeSaveFile {
                placement_id: id.clone(),
                path: snapshot.record.asset_path.clone(),
                bytes,
            });
        }
    }
    // 仅完整且同代的索引可增量修改。历史回切画布时可能只扫描了一页，必须保留重新扫描的机会。
    if state.index.ready
        && state.index.error.is_none()
        && state
            .index
            .identity
            .as_ref()
            .is_some_and(|(map, revision)| {
                state.scope.as_ref() == Some(map) && *revision == structure_revision
            })
    {
        state.index.records.retain(|(_, r, _)| r.id != id);
        if let Some(snapshot) = &pending.next {
            state
                .index
                .records
                .push((pending.index, snapshot.record.clone(), hole));
        }
        state.index.next = records.len();
    } else {
        state.index = default();
    }
    state.current = pending.next;
    state.current_index = pending.index;
    state.root = Some(pending.root);
    state.unsaved_region = Some(id.clone());
    Ok(id)
}
