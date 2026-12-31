//! 显式受理时冻结原目标；等待、重试和取消只推进同一笔已登记的作者任务。
use crate::resources::{ActiveSave, AnimationSaveQueue, ProjectSaveState};
use bevy::prelude::*;
use feathrise_editor_domain_api::project_save::{
    ProjectCloseSaveAdapters, ProjectCloseSnapshot, ProjectSaveReport, ProjectSaveSources,
    SaveFile, SaveFilesObserved, SaveKind, SaveTargets, author,
    types::{ProjectSaveProgress, SaveStage, SaveTarget},
};

fn catalog_hash(world: &World, target: &SaveTarget) -> Option<String> {
    if let SaveTarget::Domain(domain, id) = *target {
        (author(world, domain).ok()?.catalog_hash)(world, id)
    } else {
        None
    }
}
fn rebase_own_write(world: &mut World, target: &SaveTarget, before: Option<&str>) {
    if let SaveTarget::Domain(domain, id) = *target {
        if let Ok(adapter) = author(world, domain) {
            (adapter.rebase_own_write)(world, id, before);
        }
    }
}

pub fn project_save_progress(world: &World) -> ProjectSaveProgress {
    world
        .get_resource::<ProjectSaveState>()
        .map_or(ProjectSaveProgress::Idle, |state| state.progress.clone())
}

/// 场景只投递公共消息。队列在本帧轮询前关联原投影，不倒查最近一笔成功或匹配错误文案。
pub(super) fn observe_files(
    world: &mut World,
    mut cursor: Local<bevy::ecs::message::MessageCursor<SaveFilesObserved>>,
) {
    let Some(messages) = world.get_resource::<Messages<SaveFilesObserved>>() else { return; };
    if cursor.is_empty(messages) { return; }
    world.resource_scope(|world, mut state: Mut<ProjectSaveState>| {
        let state = state.bypass_change_detection();
        let messages = world.resource::<Messages<SaveFilesObserved>>();
        // 失败槽只跟进原请求的迟到采用。失败后手动保存同一文件不能补签旧队列。
        let dispatched = state.active.is_some();
        let active = state.active.as_mut().or_else(|| state.failed_active.as_mut().map(|(save, _)| save));
        let Some(active) = active else { cursor.clear(messages); return; };
        for event in cursor.read(messages) {
            if let Some(original) = &mut active.file_request {
                if original.request == event.request { *original = event.clone(); }
            } else if dispatched && event.request == event.observation && matches!(active.stage, SaveStage::Submitted { .. })
                && matches_issue(world, &active.item.target, state.current_files.rows(), event)
            {
                active.file_request = Some(event.clone());
            }
        }
    });
}

fn matches_issue(world: &World, target: &SaveTarget, planned: &[SaveFile], event: &SaveFilesObserved) -> bool {
    fn primary(rows: &[SaveFile]) -> Option<&SaveFile> {
        let first = rows.first()?;
        if first.document.kind == SaveKind::Global { rows.get(1).or(Some(first)) } else { Some(first) }
    }
    let (Some(expected), Some(actual)) = (primary(planned), primary(&event.files)) else { return false; };
    // 同一扩展作者能有多个实例，须同时匹配冻结的文档身份及该作者自己的回执。
    expected.document.kind == actual.document.kind
        && expected.document.key == actual.document.key
        && expected.document.owner == actual.document.owner
        // 场景联合计划按清单排序，实际发布时可能主模型在前。
        && (expected.document.kind == SaveKind::Scene || expected.path == actual.path)
        && match target {
            SaveTarget::Domain(domain, _) => author(world, domain).ok().and_then(|author| author.files)
                .and_then(|files| (files.latest)(world))
                .is_some_and(|rows| std::sync::Arc::ptr_eq(rows, &event.files)),
            _ => true,
        }
}

/// 显式“保存全部”只登记有限当前队列；即刻返回不表示任何文档已成功。
pub fn request_save_all(world: &mut World) -> Result<(), String> {
    if matches!(
        project_save_progress(world),
        ProjectSaveProgress::Running { .. }
    ) {
        return Err("保存全部仍在执行，请等待或取消后续排队".into());
    }
    let previous = world.get_resource::<ProjectSaveState>();
    let mut next = prepare_queue(world, previous)?.unwrap_or_else(|| ProjectSaveState {
        progress: ProjectSaveProgress::Running {
            current: ProjectCloseSnapshot::ANIMATION_INVENTORY_PENDING.into(),
        },
        awaiting_animation_inventory: true,
        failed_active: previous.and_then(|state| state.failed_active.clone()),
        ..default()
    });
    freeze_targets(world, &mut next);
    let preparing = next.awaiting_animation_inventory || next.preparing_files;
    world.insert_resource(next);
    world.init_resource::<ProjectSaveReport>();
    let mut report = world.resource_mut::<ProjectSaveReport>();
    report.begin_project();
    report.set_preparing(preparing);
    Ok(())
}

fn prepare_queue(
    world: &World,
    previous: Option<&ProjectSaveState>,
) -> Result<Option<ProjectSaveState>, String> {
    let sources = world
        .get_resource::<ProjectSaveSources>()
        .ok_or("工程保存来源尚未安装，全部草稿保留")?;
    let (snapshot, queue) = (sources.collect)(world);
    if let Some(reason) = snapshot.blocked.or(snapshot.pending) {
        return Err(reason);
    }
    if snapshot.animation_inventory_pending {
        return Ok(None);
    }
    for item in &queue {
        match item.target {
            SaveTarget::Domain(domain, _) => {
                author(world, domain)?;
            }
            SaveTarget::Surface(_) if !world.contains_resource::<ProjectCloseSaveAdapters>() => {
                return Err("地表作者保存适配未安装，已保留全部草稿".into());
            }
            _ => (),
        }
    }
    // 已写盘但正式采用失败时dirty可能已清；重试仍必须重验原回执，不能用空队列冒充成功。
    let animation = snapshot
        .unsaved
        .animation()
        .map(|entries| AnimationSaveQueue {
            before: snapshot.animation_queue_at,
            index: 0,
            drafts: entries.clone(),
        });
    let retry = previous.and_then(|state| state.failed_active.clone())
        .filter(|(failed, _)| !queue.iter().any(|item| item.target == failed.item.target)
            && !(matches!(&failed.item.target, SaveTarget::Animation(path)
                if animation.as_ref().is_some_and(|queue| queue.drafts.entries.binary_search_by(|(entry, _)| entry.cmp(path)).is_ok()))))
        .map(|(mut failed, detail)| {
            // 失败后可能已有手工保存/外部换代；复验旧回执不再拥有推进其他标签hash的信用。
            failed.catalog_before = None;
            (failed, detail)
        });
    Ok(Some(ProjectSaveState {
        progress: ProjectSaveProgress::Running {
            current: "准备保存全部原作者文档".into(),
        },
        queue: queue.into(),
        animation,
        // 清单异步核对可被取消或拒绝。尚未重验的写盘回执仍由原失败槽持有。
        failed_active: retry,
        ..default()
    }))
}

/// 受理即捕获原目标，与详情是否打开无关。后台比对摆放、画布与来源完成前不派发第一项。
fn freeze_targets(world: &mut World, state: &mut ProjectSaveState) {
    if state.awaiting_animation_inventory { return; }
    let sources = *world.resource::<ProjectSaveSources>();
    let maps = state.queue.iter().filter_map(|item| match &item.target {
        SaveTarget::Scene(map) => Some(map.clone()),
        _ => None,
    }).collect::<Vec<_>>();
    if !maps.is_empty() {
        (sources.request_plans)(world, &maps);
        state.preparing_files = (sources.poll_plans)(world);
    }
    let mut global = false;
    state.files = state.queue.iter().map(|item|
        SaveTargets::new((sources.planned)(world, &item.target), &mut global)).collect();
}

/// 尚未重验原作者就取消时，不能让已写盘但未采用的文档因为没有脏标记而直接关闭。
fn cancelled_progress(world: &mut World, state: &mut ProjectSaveState) {
    if let Some((failed, detail)) = &state.failed_active {
        state.failed_request = failed.file_request.as_ref().map(|event| event.request);
        if let Some(event) = &failed.file_request {
            world.resource_mut::<ProjectSaveReport>().resume_request(event);
        }
        state.progress = ProjectSaveProgress::Failed { detail: detail.clone() };
    } else {
        state.progress = ProjectSaveProgress::Idle;
    }
}

/// 取消不撤回已提交文件，也不drop原任务；只停止后续队列，当前实际工作仍由原所有者收口。
pub fn cancel_project_save(world: &mut World) {
    if !world.contains_resource::<ProjectSaveState>() { return; }
    world.resource_scope(|world, mut state: Mut<ProjectSaveState>| {
        if state.preparing_files {
            state.cancel_after_active = true;
            return;
        }
        skip_pending(world, &mut state);
        state.awaiting_animation_inventory = false;
        state.cancel_after_active = true;
        // 取消只停止后续队列；写盘后采用失败的真实回执必须保留，供再次关闭与显式重试复验。
        if state.active.is_none() && !matches!(state.progress, ProjectSaveProgress::Failed { .. }) {
            cancelled_progress(world, &mut state);
        }
    });
    finish_report(world);
}

/// 只记录尚未派发的原请求。场景恢复期间尚未取得写入许可，取消也不能把它报作已保存。
fn skip_pending(world: &mut World, state: &mut ProjectSaveState) {
    if state.active.as_ref().is_some_and(|a| matches!(a.stage, SaveStage::SelectingScene)) {
        state.files.push_front(std::mem::take(&mut state.current_files));
    }
    let rows = std::mem::take(&mut state.files);
    let animation = state.animation.take().map(|queue| (queue.drafts, queue.index));
    if (!rows.is_empty() || animation.is_some())
        && let Some(mut report) = world.get_resource_mut::<ProjectSaveReport>()
    {
        report.skip_remaining(rows, animation);
    }
    state.queue.clear();
}

fn finish_report(world: &mut World) {
    if !matches!(project_save_progress(world), ProjectSaveProgress::Running { .. })
        && let Some(mut report) = world.get_resource_mut::<ProjectSaveReport>()
    {
        report.finish_project();
    }
}

pub fn advance_project_save(world: &mut World) {
    if !matches!(
        project_save_progress(world),
        ProjectSaveProgress::Running { .. }
    ) {
        return;
    }
    world.resource_scope(|world, mut state: Mut<ProjectSaveState>| advance(world, &mut state));
    finish_report(world);
}

fn advance(world: &mut World, state: &mut ProjectSaveState) {
    if state.awaiting_animation_inventory {
        match prepare_queue(world, Some(state)) {
            Ok(Some(mut next)) => {
                freeze_targets(world, &mut next);
                world.resource_mut::<ProjectSaveReport>().set_preparing(next.preparing_files);
                *state = next;
            }
            Ok(None) => (),
            Err(detail) => {
                state.awaiting_animation_inventory = false;
                state.progress = ProjectSaveProgress::Failed { detail };
            }
        }
        return;
    }
    let Some(sources) = world.get_resource::<ProjectSaveSources>().copied() else {
        state.progress = ProjectSaveProgress::Failed {
            detail: "工程保存来源已失效，全部草稿保留".into(),
        };
        return;
    };
    if state.preparing_files {
        if (sources.poll_plans)(world) { return; }
        state.preparing_files = false;
        world.resource_mut::<ProjectSaveReport>().set_preparing(false);
        for (item, rows) in state.queue.iter().zip(&mut state.files) {
            if !matches!(item.target, SaveTarget::Scene(_)) { continue; }
            let completed = (sources.planned)(world, &item.target);
            // 原会话或冻结修订已变时，不能把新草稿的清单签给旧请求。
            if !rows.complete_scene(completed) {
                state.cancel_after_active = true;
                state.progress = ProjectSaveProgress::Failed { detail: "场景已变化，请重新核对保存清单".into() };
            }
        }
        if state.cancel_after_active {
            skip_pending(world, state);
            if !matches!(state.progress, ProjectSaveProgress::Failed { .. }) {
                cancelled_progress(world, state);
            }
            return;
        }
    }
    if let Some(mut active) = state.active.take().or_else(|| {
        let (retry, _) = state.failed_active.take()?;
        if let Some(event) = &retry.file_request {
            world.resource_mut::<ProjectSaveReport>().resume_request(event);
        }
        Some(retry)
    }) {
        let result = match active.stage {
            SaveStage::SelectingScene => match &active.item.target {
                SaveTarget::Scene(map) => (sources.selected)(world, map).and_then(|ready| {
                    // 原切换场景一经受理仍须完整收口，但取消后不能再为恢复的场景启动新的文件写入。
                    if ready && state.cancel_after_active {
                        return Ok(true);
                    }
                    if ready {
                        active.stage = (sources.start)(world, &active.item)?;
                    }
                    Ok(false)
                }),
                _ => Err("场景恢复队列身份不匹配，作者草稿保留".into()),
            },
            SaveStage::Submitted { ref scene } => {
                (sources.poll)(world, &active.item.target, scene.as_ref())
            }
        };
        match result {
            Ok(false) => {
                state.active = Some(active);
                return;
            }
            Err(error) => {
                if matches!(active.stage, SaveStage::SelectingScene) {
                    state.files.push_front(std::mem::take(&mut state.current_files));
                }
                skip_pending(world, state);
                let detail = format!("{}：{error}", active.item.label);
                state.progress = ProjectSaveProgress::Failed { detail: detail.clone() };
                state.failed_request = active.file_request.as_ref().map(|event| event.request);
                state.failed_active = Some((active, detail));
                return; // 不自动重试、不继续保存其他文档，已成功文件保持，失败草稿仍在原所有者。
            }
            Ok(true) => {
                rebase_own_write(world, &active.item.target, active.catalog_before.as_deref())
            }
        }
    }
    if state.cancel_after_active {
        (sources.cancelled)(world);
        state.progress = ProjectSaveProgress::Idle;
        return;
    }
    if let Some(item) = state.next_item() {
        state.progress = ProjectSaveProgress::Running {
            current: item.label.clone(),
        };
        let before = catalog_hash(world, &item.target);
        match (sources.start)(world, &item) {
            Ok(stage) => {
                state.active = Some(ActiveSave {
                    item,
                    stage,
                    catalog_before: before,
                    file_request: None,
                })
            }
            Err(error) => {
                state.files.push_front(std::mem::take(&mut state.current_files));
                skip_pending(world, state);
                state.progress = ProjectSaveProgress::Failed {
                    detail: format!("{}：{error}", item.label),
                };
            }
        }
        return;
    }
    // 队列已结束还要重查全部原所有者：新脏内容、部分失败或未覆盖owner绝不冒充成功。
    let (mut snapshot, _) = (sources.collect)(world);
    snapshot.wait_for_inventory();
    if let Some(reason) = snapshot.blocked {
        state.progress = ProjectSaveProgress::Failed { detail: reason };
    } else if let Some(reason) = snapshot.pending {
        state.progress = ProjectSaveProgress::Running { current: reason };
    } else if !snapshot.unsaved.is_empty() {
        state.progress = ProjectSaveProgress::Failed {
            detail: format!(
                "仍有 {} 个未保存的作者文档，工程和历史保留：{}",
                snapshot.unsaved.len(),
                snapshot
                    .unsaved
                    .iter()
                    .take(16)
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join("；")
            ),
        };
    } else {
        state.progress = ProjectSaveProgress::Succeeded;
    }
}
