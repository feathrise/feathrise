//! 工程退出推进；每帧只检查原有任务槽，保存和写盘继续由各作者领域负责。

use super::{components::CloseAction, resources::*};
use bevy::prelude::*;
use feathrise_editor_project_save::{ProjectSaveProgress, cancel_project_save, project_save_progress, request_save_all};
use feathrise_editor_scene::standalone::{
    SavedPlayFeedback, cancel_project_close_exports, prepare_project_close_exports, project_close_snapshot,
    take_scene_source_close_failure,
};

/// 只有当前目标的第二次明确点击才能中断写者。不能把强退翻译成保存成功或丢弃草稿。
pub(crate) fn take_force_exit(world: &mut World) -> bool {
    let mut state = world.resource_mut::<NativeProjectCloseState>();
    if state.confirming_force() && state.choice == Some(CloseAction::ConfirmForce) {
        state.choice = None;
        return true;
    }
    false
}

/// 返回true只是作者部分已经允许关闭；宿主仍须确认自己拥有的游戏和构建全部收口。
pub(crate) fn authorize_exit(world: &mut World, requested: bool) -> bool {
    if requested && !world.resource::<NativeProjectCloseState>().active() {
        prepare_project_close_exports(world);
        let previous_failure = match project_save_progress(world) {
            ProjectSaveProgress::Failed { detail } => Some(detail),
            _ => None,
        };
        let mut state = world.resource_mut::<NativeProjectCloseState>();
        state.stage = CloseStage::Inspecting;
        state.failed = previous_failure;
        state.host_blocked = None;
        state.startup_save_pending = false;
        state.intent = None;
        state.focus_cancel = true;
    }
    let (stage, choice) = {
        let mut state = world.resource_mut::<NativeProjectCloseState>();
        (state.stage, state.choice.take())
    };
    if stage == CloseStage::Idle {
        return false;
    }
    if choice == Some(CloseAction::Cancel) {
        cancel_project_close_exports(world);
        cancel_project_save(world);
        let mut state = world.resource_mut::<NativeProjectCloseState>();
        state.stage = CloseStage::Idle;
        state.intent = None;
        state.failed = None;
        state.host_blocked = None;
        state.startup_save_pending = false;
        state.status.clear();
        let operation = state.target().operation();
        world.write_message(SavedPlayFeedback(
            format!("已取消{operation}，作者草稿和历史保留"),
        ));
        return false;
    }
    // 即使是偏好写入、运行实例清理失败等宿主阻塞，也能查看风险、取消或明确强退。
    // 停在确认页期间不再推进普通退出，后台任务仍可自然完成。
    if choice == Some(CloseAction::Force)
        && world.resource::<NativeProjectCloseState>().action_enabled(CloseAction::Force)
    {
        let mut state = world.resource_mut::<NativeProjectCloseState>();
        state.stage = CloseStage::ConfirmForce;
        state.intent = None;
        state.focus_cancel = true;
        state.status = "强制退出会丢失未保存的修改，正在写入的文件可能不完整。确定强制退出吗？".into();
        return false;
    }
    if stage == CloseStage::ConfirmForce || world.resource::<NativeProjectCloseState>().host_blocked.is_some() {
        return false;
    }
    if stage == CloseStage::Confirm && matches!(choice, Some(CloseAction::Close | CloseAction::Save | CloseAction::Discard)) {
        // Blender 可以在关闭确认层打开后继续保存。授权前再检查一次回执，然后重新收集草稿。
        prepare_project_close_exports(world);
    }
    // 取消后原写者仍会收口；再次关闭可能先等到Running，随后才收到“已写盘但采用失败”。
    // 每次检查都保留原调度器的失败，不能仅靠首次关闭时的快照或已清除的dirty放行退出。
    if let ProjectSaveProgress::Failed { detail } = project_save_progress(world)
        && world.resource::<NativeProjectCloseState>().intent != Some(CloseAction::Discard)
    {
        world.resource_mut::<NativeProjectCloseState>().failed = Some(detail);
    }
    if stage == CloseStage::Saving {
        match project_save_progress(world) {
            ProjectSaveProgress::Running { current } => {
                let mut state = world.resource_mut::<NativeProjectCloseState>();
                state.status = format!("正在保存：{current}。全部成功后{}，可取消后续保存。", state.target().operation());
                return false;
            }
            ProjectSaveProgress::Failed { detail } => {
                let mut state = world.resource_mut::<NativeProjectCloseState>();
                state.failed = Some(detail);
                state.intent = None;
                state.stage = CloseStage::Confirm;
                state.focus_cancel = true;
            }
            ProjectSaveProgress::Succeeded => {
                world.resource_mut::<NativeProjectCloseState>().stage = CloseStage::Inspecting;
            }
            ProjectSaveProgress::Idle => {
                let mut state = world.resource_mut::<NativeProjectCloseState>();
                state.failed = Some("保存事务未完成，原文档保持打开，请重试或返回编辑".into());
                state.intent = None;
                state.stage = CloseStage::Confirm;
            }
        }
    }
    let snapshot = project_close_snapshot(world);
    let source_failure = take_scene_source_close_failure(world);
    let save_progress = project_save_progress(world);
    let mut state = world.resource_mut::<NativeProjectCloseState>();
    let new_animation_drafts = !snapshot.unsaved.same_animation(&state.documents);
    state.documents = snapshot.unsaved;
    if new_animation_drafts && state.intent == Some(CloseAction::Discard) {
        state.intent = None;
        state.focus_cancel = true;
    }
    if let Some(choice @ (CloseAction::Save | CloseAction::Discard)) = choice
        && (choice != CloseAction::Discard || !new_animation_drafts)
    {
        state.intent = Some(choice);
        state.failed = None;
    }
    if choice == Some(CloseAction::Close) && state.stage == CloseStage::Confirm {
        // 干净关闭独立于“放弃”：点击与采用之间若新增草稿或出现保存失败，必须重新选择。
        state.intent = (!state.needs_save_decision()).then_some(CloseAction::Close);
        if state.intent.is_none() {
            state.focus_cancel = true;
        }
    }
    // 新修改出现时当帧撤回旧授权，不能等原任务完成后因脏位再次清零而恢复这笔意图。
    if state.intent == Some(CloseAction::Close) && state.needs_save_decision() {
        state.intent = None;
        state.focus_cancel = true;
    }
    if let Some(reason) = snapshot.blocked {
        if source_failure.is_some() {
            // 已确认源事务在等待关闭时失败，旧关闭授权不能在提示消失后自动继续。
            state.intent = None;
            state.failed = Some(reason.clone());
            state.focus_cancel = true;
        }
        state.stage = CloseStage::Blocked;
        state.status = format!("{reason}。请取消本次操作，回到原控件完成或取消当前操作。");
        return false;
    }
    if let Some(reason) = snapshot.pending {
        state.stage = CloseStage::Waiting;
        state.status = format!("{reason}。完成后继续检查{}，可取消。", state.target().operation());
        return false;
    }
    // 原Tasks可先清除dirty/pending，唯一保存队列到Last才发布正式采用回执。
    // 取消后重关、放弃及宿主收口等待仍须重检，不能在这一个Update窗口退出或drop原写者。
    if let ProjectSaveProgress::Running { current } = save_progress {
        state.stage = CloseStage::Waiting;
        state.status = format!("正在等待原保存队列收口：{current}。收到完整回执后继续{}，可取消。", state.target().operation());
        return false;
    }
    // 弹出确认层只是在请求用户选择；文档为空、后台保存结束都不是关闭授权。
    // 保存关闭必须同时保留本次明确意图与原队列成功回执，不能把旧成功沿用到下一次关闭。
    if state.intent == Some(CloseAction::Discard)
        || state.intent == Some(CloseAction::Close) && !state.needs_save_decision()
        || state.intent == Some(CloseAction::Save)
            && matches!(save_progress, ProjectSaveProgress::Succeeded)
            && state.documents.is_empty()
            && state.failed.is_none()
    {
        state.stage = CloseStage::Draining;
        state.status = format!("正在结束本次工程运行和构建，确认全部结束后{}…", state.target().operation());
        return true;
    }
    if state.intent == Some(CloseAction::Save) {
        drop(state);
        let result = request_save_all(world);
        let mut state = world.resource_mut::<NativeProjectCloseState>();
        match result {
            Ok(()) => {
                state.stage = CloseStage::Saving;
                state.status = "正在按原作者流程保存全部修改…".into();
            }
            Err(error) => {
                state.failed = Some(error);
                state.intent = None;
                state.stage = CloseStage::Confirm;
            }
        }
        return false;
    }
    state.stage = CloseStage::Confirm;
    state.status = state.failed.as_ref().map_or_else(
        || state.target().confirmation(state.documents.len()),
        |error| format!("保存未完成：{error}。当前工程、未保存内容和历史保留。"),
    );
    false
}
