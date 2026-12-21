//! 显式受理时冻结原目标；等待、重试和取消只推进同一笔已登记的作者任务。
use crate::resources::{ActiveSave, AnimationSaveQueue, ProjectSaveState};
use bevy::prelude::*;
use feathrise_editor_domain_api::project_save::{
    ProjectCloseSaveAdapters, ProjectCloseSnapshot, ProjectSaveSources, author,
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

/// 显式“保存全部”只登记有限当前队列；即刻返回不表示任何文档已成功。
pub fn request_save_all(world: &mut World) -> Result<(), String> {
    if matches!(
        project_save_progress(world),
        ProjectSaveProgress::Running { .. }
    ) {
        return Err("保存全部仍在执行，请等待或取消后续排队".into());
    }
    let previous = world.get_resource::<ProjectSaveState>();
    let next = prepare_queue(world, previous)?.unwrap_or_else(|| ProjectSaveState {
        progress: ProjectSaveProgress::Running {
            current: ProjectCloseSnapshot::ANIMATION_INVENTORY_PENDING.into(),
        },
        awaiting_animation_inventory: true,
        failed_active: previous.and_then(|state| state.failed_active.clone()),
        ..default()
    });
    world.insert_resource(next);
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
        .filter(|failed| !queue.iter().any(|item| item.target == failed.item.target)
            && !(matches!(&failed.item.target, SaveTarget::Animation(path)
                if animation.as_ref().is_some_and(|queue| queue.drafts.entries.binary_search_by(|(entry, _)| entry.cmp(path)).is_ok()))))
        .map(|mut failed| {
            // 失败后可能已有手工保存/外部换代；复验旧回执不再拥有推进其他标签hash的信用。
            failed.catalog_before = None;
            failed
        });
    Ok(Some(ProjectSaveState {
        progress: ProjectSaveProgress::Running {
            current: "准备保存全部原作者文档".into(),
        },
        queue: queue.into(),
        animation,
        active: retry,
        ..default()
    }))
}

/// 取消不撤回已提交文件，也不drop原任务；只停止后续队列，当前实际工作仍由原所有者收口。
pub fn cancel_project_save(world: &mut World) {
    if let Some(mut state) = world.get_resource_mut::<ProjectSaveState>() {
        state.queue.clear();
        state.animation = None;
        state.awaiting_animation_inventory = false;
        state.cancel_after_active = true;
        // 取消只停止后续队列；写盘后采用失败的真实回执必须保留，供再次关闭与显式重试复验。
        if state.active.is_none() && !matches!(state.progress, ProjectSaveProgress::Failed { .. }) {
            state.progress = ProjectSaveProgress::Idle;
        }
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
}

fn advance(world: &mut World, state: &mut ProjectSaveState) {
    if state.awaiting_animation_inventory {
        match prepare_queue(world, Some(state)) {
            Ok(Some(next)) => *state = next,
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
    if let Some(mut active) = state.active.take() {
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
                state.queue.clear();
                state.animation = None;
                state.progress = ProjectSaveProgress::Failed {
                    detail: format!("{}：{error}", active.item.label),
                };
                state.failed_active = Some(active);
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
                })
            }
            Err(error) => {
                state.queue.clear();
                state.animation = None;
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
