//! 控制骨和约束共用 GLB 文档及动作历史。只在原作者会话可写时接收控制面板请求。
use super::{
    data::{AnimationDocument, RigEdit},
    preview::PreviewRuntime,
    resources::{AnimationEditorState, PendingAction, Session},
    types::{BakeTarget, Command},
};
use bevy::prelude::*;
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};

pub(super) fn writable(state: &AnimationEditorState) -> Result<&Session, &'static str> {
    writable_clip(state, false)
}

/// 约束烘焙产物是独立旋转轨道，允许在其上锁脚，但不能再编辑原控制器。
fn writable_clip(state: &AnimationEditorState, allow_baked: bool) -> Result<&Session, &'static str> {
    if state.busy() || state.playing || !state.editable() || state.retargeting() || state.in_place_rig_preview() {
        return Err("请在当前 GLB 的动作编辑中暂停播放，等待操作完成");
    }
    let session = state.current().ok_or("未打开动画片段")?;
    if session.source_changed || session.document.read_only || session.pose.is_some()
        || session.document.clips.get(session.clip).is_none() || !allow_baked && session.document.rig_is_baked(session.clip)
    {
        return Err("请先处理文件变更和临时姿势，再选择可写的原动作");
    }
    Ok(session)
}

pub(super) fn controller_position(state: &AnimationEditorState, runtime: &PreviewRuntime) -> Option<Vec3> {
    let pose = runtime.published_pose.as_ref().filter(|pose| pose.can_start_edit(state))?;
    let node = state.current()?.selected_node?;
    let world = pose.world.get(node)?.w_axis.truncate();
    let local = pose.rig.root.inverse().transform_point3(world);
    local.is_finite().then_some(local)
}

pub(super) fn request(state: &mut AnimationEditorState, edit: RigEdit) -> Result<(), String> {
    let document = writable(state)?.document.clone();
    let path = state.author_path().ok_or("缺少动画源文件")?.to_owned();
    state.queue_structure_edit_from(&path, &document, move |draft| draft.edit_rig(edit).map(|_| ()))
}

/// 新控制器是独立的模型空间节点。只有对应结构候选入栈后，才允许视口和轨道转向它。
pub(super) fn after_structure(session: &mut Session, previous: &AnimationDocument) {
    // 单行提交成功后再翻到新增行。撤销、删除或换代后不沿用上份文档的临时端点。
    let count = session.document.rig().colliders.len();
    let controls = &mut session.rig_controls;
    controls.collider_draft = None;
    controls.collider_index = if count > previous.rig().colliders.len() {
        count - 1
    } else {
        controls.collider_index.min(count.saturating_sub(1))
    };
    let nodes = &session.document.rig().controllers;
    if nodes.len() > previous.rig().controllers.len() && let Some(&node) = nodes.last() {
        session.select_node(node);
    } else {
        // 保存后源身份可能继续沿用。结构事务变化以已采用的新文档重建表单，避免旧索引改写新约束。
        session.rig_controls.draft = None;
        session.rig_controls.new_constraint_edited = false;
    }
}

pub(super) fn bake(state: &mut AnimationEditorState, target: BakeTarget) -> Result<(), String> {
    let (allow_baked, notice) = match &target {
        BakeTarget::InspectQuality(_) => (true, "正在检查全部动作，按 Esc 取消"),
        BakeTarget::RepairScale { .. } => (true, "正在创建修复副本，按 Esc 取消"),
        BakeTarget::AutoFootLock { .. } => (true, "正在检测双脚接地并匹配步幅，按 Esc 取消"),
        _ => (false, "正在烘焙约束到新动作，按 Esc 取消"),
    };
    let session = writable_clip(state, allow_baked)?;
    let command = Command::Bake {
        target,
        expected: session.document.clone(), clip: session.clip, fps: state.fps,
        cancel: Arc::new(AtomicBool::new(false)),
    };
    state.pending = Some(PendingAction::Command(command));
    state.status = notice.into();
    Ok(())
}

pub(super) fn cancel_notice(target: &BakeTarget) -> &'static str {
    match target {
        BakeTarget::Rig => "已取消约束烘焙",
        BakeTarget::AutoFootLock { .. } => "已取消自动锁脚",
        BakeTarget::PreviewMix(_) | BakeTarget::ConfirmMix(_) => "已取消动作组合",
        BakeTarget::PreviewRootMotion { .. } | BakeTarget::ConfirmRootMotion { .. } => "已取消根运动处理",
        BakeTarget::InspectQuality(_) => "已取消动作检查",
        BakeTarget::RepairScale { .. } => "已取消缩放修复",
    }
}

/// 后台工作真正退出前仍占用原单飞槽。即使完成与取消在同一帧到达，也不能采用过期片段。
pub(super) fn poll_bake(state: &mut AnimationEditorState, escape: bool) {
    // 检查、修复或根运动请求刚排队时还没有票据。Esc 先撤销请求，不再启动注定丢弃的任务。
    if escape && let Some(PendingAction::Command(Command::Bake { target, .. })) = &state.pending
        && matches!(target, BakeTarget::InspectQuality(_) | BakeTarget::RepairScale { .. }
            | BakeTarget::PreviewRootMotion { .. } | BakeTarget::ConfirmRootMotion { .. })
    {
        state.status = cancel_notice(target).into();
        state.pending = None;
        state.changed();
    }
    let Some(ticket) = &state.rig_bake else { return; };
    let permitted = if ticket.root_motion {
        state.trial_draft().is_some_and(|draft| draft.motion.is_some())
    } else { state.editable() };
    if escape || state.composition_ticket.is_none() || !state.visible || !permitted
        || state.current().is_none_or(|s| !ticket.version.matches(s) || ticket.clip != s.clip || s.source_changed)
    {
        ticket.cancel.store(true, Ordering::Release);
    }
}
