//! 单任务轮询、完整结果复验和候选入队。迟到源统一后台释放，不在主帧析构大网格。
use crate::preview::{self, StagedPreview};
use bevy::{
    prelude::*,
    tasks::{AsyncComputeTaskPool, futures::check_ready},
};
use feathrise_editor_scene_queries::volume_sculpt::*;
use std::sync::Arc;

pub(super) fn poll(
    state: &mut VolumeAuthoringState,
    runtime: &mut VolumeRuntime,
    frame: VolumeFrame,
) -> VolumeUpdate {
    let VolumeRuntime {
        commands,
        request,
        meshes,
        materials,
        material,
        ground,
        time,
        stream,
        owner,
    } = runtime;
    let mut update = VolumeUpdate::default();
    if state.release.as_mut().and_then(check_ready).is_some() {
        state.release = None;
    }
    let map = frame.document.as_ref().map(|d| d.scene_id.clone());
    if state.scope != map {
        state.scope = map.clone();
        state.stroke = None;
        state.spatial_transaction = None;
        state.current = None;
        state.root = None;
        state.unsaved_region = None;
        state.index = default();
        state.saved_sequence = frame.save_sequence;
        let files = std::mem::take(&mut state.files);
        state.retired_files.extend(files);
        if let Some(old) = state.adoption.take() {
            if old.next.is_some() && request.adopted_root() != Some(old.root) {
                commands.entity(old.root).try_despawn();
            }
            let file = old.bytes.map(|bytes| VolumeSaveFile {
                placement_id: String::new(),
                path: String::new(),
                bytes,
            });
            state.retired_files.extend(file);
        }
        request.target = None; // scene在同一场景身份门内恢复或退休旧支撑。
        stream.draft = None;
        stream.focus_override = None;
        stream.focus_anchor = None;
    }
    if state.saved_sequence != frame.save_sequence {
        state.saved_sequence = frame.save_sequence;
        state.unsaved_region = None; // 正式交接另有既有single-flight门，输入不能趁保存成功抢旧预览。
        state.current = None; // 下一笔重开正式摘要文件，不能用保存前的内存源掩盖外部文件变化。
        state.spatial_transaction = None;
        stream.draft = None;
        let files = std::mem::take(&mut state.files);
        state.retired_files.extend(files);
    }
    if let Some(document) = frame.document.as_ref() {
        scan_records(state, document);
    }
    if !stream.retirement_busy && state.work.as_mut().is_some_and(|w| w.task.is_finished()) {
        let mut work = state.work.take().unwrap();
        let result = check_ready(&mut work.task).expect("已完成任务只非阻塞取一次");
        let source_matches = work.opening
            || work.history.is_some()
            || work.source.as_ref().is_none_or(|source| {
                state
                    .current
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(&current.source, source))
            });
        let ground_matches = work.ground.is_none_or(|words| {
            ground
                .as_ref()
                .and_then(|g| g.snapshot.as_ref())
                .is_some_and(|g| g.scene_id == work.scene_id && g.content_revision_words() == words)
        });
        if map.as_ref() != Some(&work.scene_id)
            || frame.revision != work.revision
            || !source_matches
            || !ground_matches
            || !frame.spatial_active
        {
            state.release = Some(AsyncComputeTaskPool::get().spawn(async move {
                drop(result);
                drop(work);
            }));
            state.stroke = None;
            state.spatial_transaction = None;
            update.status = Some("三维雕刻来源已换代，迟到结果已取消；当前完整地形保持不变".into());
        } else {
            match result {
                Ok(JobOutput::Unchanged { at_boundary }) => {
                    state.spatial_transaction = None;
                    if let Some(stroke) = state.stroke.as_mut() {
                        stroke.started = time.elapsed_secs_f64();
                        stroke.seed = None; // 首次平地平滑无改动也须收口，不能每帧重复创建同一空候选。
                    }
                    if at_boundary {
                        // 保护带内没有新改动时保留本笔；移回内部后仍可继续，不能冒充采用失败。
                        update.status = Some(
                            "已触及本块三维区域的保护边界；移动笔刷可继续编辑区域内地形".into(),
                        );
                    }
                }
                Ok(JobOutput::Staged(transaction)) => {
                    // 批次根只在作者域私有状态推进；整条路径完成前，正式源、预览和撤销栈不变。
                    update.status = Some(format!(
                        "空间雕刻处理中：{}/{}个刷印；整条路径完成后采用…",
                        transaction.batches.completed_stamps(),
                        transaction.batches.total_stamps(),
                    ));
                    state.spatial_transaction = Some(*transaction);
                    if let Some(stroke) = state.stroke.as_mut() {
                        stroke.started = time.elapsed_secs_f64();
                    }
                }
                Ok(JobOutput::Opened(snapshot)) => {
                    state.register_source(&snapshot.source);
                    state.current = Some(snapshot);
                    state.current_index = work.index;
                    if work.spatial.is_some()
                        && let Some(stroke) = state.stroke.as_mut()
                    {
                        stroke.started = time.elapsed_secs_f64();
                    }
                }
                Ok(JobOutput::Prepared(prepared)) => {
                    let document = frame.document.as_ref().expect("上方同图草稿证明");
                    let candidate = match (meshes.as_deref(), materials.as_deref_mut()) {
                        (Some(_), Some(materials)) => {
                            if let Err(error) = prepared
                                .fields
                                .validate_storage_limit(stream.gpu_storage_limit)
                            {
                                Err((error, prepared))
                            } else {
                                preview::spawn(
                                    commands,
                                    materials,
                                    material,
                                    work.scene_id,
                                    document.bounds,
                                    owner.as_ref().and_then(|owner| owner.instance()),
                                    prepared,
                                )
                            }
                        }
                        _ => Err(("当前宿主未安装三维网格/材质存储".into(), prepared)),
                    };
                    let StagedPreview {
                        snapshot,
                        bytes,
                        target,
                    } = match candidate {
                        Ok(candidate) => candidate,
                        Err((error, prepared)) => {
                            state.release = Some(
                                AsyncComputeTaskPool::get().spawn(async move { drop(prepared) }),
                            );
                            state.stroke = None;
                            state.spatial_transaction = None;
                            update.status = Some(format!("三维雕刻未采用：{error}"));
                            return update;
                        }
                    };
                    let root = target.entity;
                    update.staged = Some(root);
                    state.register_source(&snapshot.source); // 候选取消后主帧也不成为密度的最后释放者。
                    state.adoption = Some(Adoption {
                        root,
                        revision: work.revision,
                        index: work.index,
                        expected: document.placements.get(work.index).cloned(),
                        next: Some(snapshot),
                        bytes: Some(bytes),
                        previous: request.target.clone(),
                        history: work.history,
                        started: time.elapsed_secs_f64(),
                        spatial: work.spatial,
                    });
                    request.target = Some(target);
                    update.status = Some("三维网格已生成，正在等待洞口与真实碰撞共同采用…".into());
                }
                Err(error) => {
                    state.spatial_transaction = None;
                    if let Some(stroke) = state.stroke.as_mut() {
                        stroke.tail = None;
                        stroke.seed = None;
                        stroke.last = None;
                        stroke.released = true;
                        stroke.first_click_done = true;
                    }
                    update.status = Some(format!("三维雕刻未采用：{error}"));
                }
            }
        }
    }
    if state.work.is_none()
        && state.adoption.is_none()
        && state
            .stroke
            .as_ref()
            .is_some_and(|s| s.revision != frame.revision)
    {
        state.stroke = None; // 通用作者动作的后写优先，不把别人的修订塞进本笔历史。
        state.spatial_transaction = None;
    }
    state.finish_stroke();
    release_idle(state);
    update
}

pub fn scan_records(state: &mut VolumeAuthoringState, document: &VolumeDocument<'_>) {
    let identity = (document.scene_id.clone(), document.structure_revision);
    if state.index.identity.as_ref() != Some(&identity) {
        state.index = RecordIndex {
            identity: Some(identity),
            ..default()
        };
    }
    if state.index.ready {
        return;
    }
    let end = (state.index.next + RECORD_SCAN).min(document.placements.len());
    for (offset, record) in document.placements[state.index.next..end]
        .iter()
        .enumerate()
    {
        if !document.owns(record) {
            continue;
        }
        if state.index.records.len() >= feathrise_scene_content::MAX_TERRAIN_CUTOUTS {
            state.index.error = Some("三维地形超过32个区域，作者索引拒绝扩大".into());
            state.index.ready = true;
            return;
        }
        match record.terrain_cutout(document.bounds) {
            Ok(hole) => state
                .index
                .records
                .push((state.index.next + offset, record.clone(), hole)),
            Err(error) => state.index.error = Some(error),
        }
    }
    state.index.next = end;
    state.index.ready = end == document.placements.len();
}

fn release_idle(state: &mut VolumeAuthoringState) {
    if state.work.is_some() || state.adoption.is_some() || state.release.is_some() {
        return;
    }
    let mut dead = Vec::new();
    let mut i = 0;
    while i < state.holds.len() {
        if Arc::strong_count(&state.holds[i]) == 1 {
            dead.push(state.holds.swap_remove(i));
        } else {
            i += 1;
        }
    }
    let files = std::mem::take(&mut state.retired_files);
    if !dead.is_empty() || !files.is_empty() {
        state.release = Some(AsyncComputeTaskPool::get().spawn(async move {
            drop(dead);
            drop(files);
        }));
    }
}
