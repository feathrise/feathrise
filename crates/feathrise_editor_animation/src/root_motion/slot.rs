//! 根运动沿用组合试播的临时片段与烘焙事务。外部来源只提供采样，历史归目标会话。

use crate::{
    data::{AnimationDocument, ClipSnapshot},
    mix,
    resources::{
        AnimationDocumentVersion, AnimationEditorState, MixDraft, PendingAction, RootMotionInput,
        TaskResult,
    },
    types::{BakeTarget, Command},
};
use feathrise_editor_animation_model::retarget::contact::ContactRequest;
use std::{
    path::Path,
    sync::{Arc, atomic::AtomicBool},
};

/// 传入已核对的来源路径、文档快照与片段位置，防止同名文件重开后复用旧行号。
pub(crate) fn preview(
    state: &mut AnimationEditorState,
    source_path: &Path,
    expected: &Arc<AnimationDocument>,
    position: usize,
    moving: bool,
) -> Result<(), String> {
    preview_trial(state, source_path, expected, position, moving, None)
}

pub(crate) fn preview_trial(
    state: &mut AnimationEditorState,
    source_path: &Path,
    expected: &Arc<AnimationDocument>,
    position: usize,
    moving: bool,
    contacts: Option<ContactRequest>,
) -> Result<(), String> {
    if state.busy() || state.mix.is_some() || !state.visible || !state.can_create_clip() {
        return Err("请先打开可写的目标模型并结束当前试播或编辑任务".into());
    }
    if let Some(request) = &contacts {
        state.check_contact_input(request)?;
    }
    let source = state
        .sessions
        .get(source_path)
        .filter(|session| {
            Arc::ptr_eq(&session.document, expected)
                && !session.source_changed
                && session.pose.is_none()
                && state.source_write_blocker(source_path).is_none()
                && expected.clips.get(position).is_some()
        })
        .ok_or("动作来源或片段已改变，请重新选择")?;
    let path = state.active.as_ref().ok_or("未打开目标模型")?;
    let target = state
        .sessions
        .get(path)
        .filter(|session| {
            !session.source_changed
                && session.model_path.is_none()
                && !session.mesh_visual_needs_proof()
        })
        .ok_or("请先在目标模型中完成外部变更核对并解除其他角色绑定")?;
    let input = RootMotionInput {
        contacts,
        source: source_path.to_owned(),
        version: AnimationDocumentVersion::capture(source),
        fps: state.fps,
        generation: state
            .model_generation
            .as_ref()
            .map(|(_, generation)| *generation),
        timeline_was_open: target.timeline_open,
    };
    let version = AnimationDocumentVersion::capture(target);
    let clip = target.clip;
    let path = path.clone();
    // 工程动作的 author_path 指向动作源。冻结来源后返回目标，防止二次重定向或写回源文件。
    state.stop_rig_preview();
    state.current_mut().expect("已确认目标会话").timeline_open = true;
    state.mix = Some(MixDraft {
        motion: Some(input),
        import: None,
        version,
        source: path,
        source_revision: state.source_revision,
        clip,
        layers: Arc::default(),
        index: 0,
        preview: None,
    });
    queue(
        state,
        BakeTarget::PreviewRootMotion {
            source: expected.clone(),
            position,
            moving,
        },
    );
    Ok(())
}

fn queue(state: &mut AnimationEditorState, target: BakeTarget) {
    let session = state.current().expect("已确认目标会话");
    state.pending = Some(PendingAction::Command(Command::Bake {
        expected: session.document.clone(),
        clip: session.clip,
        fps: state.fps,
        target,
        cancel: Arc::new(AtomicBool::new(false)),
    }));
    state.playing = false;
    state.status = if state.mix.as_ref().and_then(|d| d.motion.as_ref()).is_some_and(|m| m.contacts.is_some()) {
        "正在准备接触对照，按 Esc 取消"
    } else { "正在处理根运动，按 Esc 取消" }.into();
    state.changed();
}

/// 只由原单槽后台任务调用。生成、排序和事件索引都在交给视口前完成。
pub(crate) fn prepare(
    source: &AnimationDocument,
    target: &AnimationDocument,
    position: usize,
    moving: bool,
    fps: u32,
    contacts: Option<&ContactRequest>,
    cancel: &AtomicBool,
) -> TaskResult {
    match super::prepare_trial(source, target, position, fps as f32, contacts, cancel) {
        Ok(prepared) => {
            let snapshot = ClipSnapshot::generated(prepared.trial_clip(moving).clone());
            mix::candidate(snapshot, Some(Arc::new(prepared)))
        }
        Err(error) => TaskResult::Copied(Err(error)),
    }
}

/// 两个版本共用时间和事件。切换只更新曲线身份，保持当前播放头。
pub(crate) fn select(state: &mut AnimationEditorState, moving: bool) -> Result<(), String> {
    if state.busy() || state.trial_draft().is_none() {
        return Err("请先完成根运动试播".into());
    }
    let preview = state
        .mix
        .as_mut()
        .and_then(|draft| draft.preview.as_mut())
        .ok_or("试播已失效")?;
    let clips = preview.motion.as_ref().ok_or("当前没有根运动候选")?;
    let selected = clips.trial_clip(moving);
    if !Arc::ptr_eq(&preview.snapshot.clip, selected) {
        preview.snapshot.clip = selected.clone();
        state.status = clips.trial_status(selected);
        state.changed();
    }
    Ok(())
}

/// 播放头以秒定位，连续点击跳过同一时刻的其他末端，到片尾回绕。
pub(crate) fn locate_miss(state: &mut AnimationEditorState) -> Result<(), String> {
    let view = state.trial_draft().and_then(|d| d.preview.as_ref())
        .and_then(|p| p.motion.as_ref()).and_then(|m| m.comparison.as_ref())
        .ok_or("接触试播已失效")?;
    let misses = &view.report.misses;
    let next = misses.partition_point(|miss| miss.time <= state.position());
    let miss = misses.get(next).or_else(|| misses.first()).ok_or("当前片段没有不可达目标")?;
    let time = miss.time;
    let message = format!("{}（节点 {}）在 {:.4} 秒不可达，修正后残差 {:.2} 厘米",
        miss.part, miss.node, time, miss.residual * 100.);
    state.playing = false;
    state.seek(time);
    state.status = message;
    Ok(())
}

pub(crate) fn confirm(state: &mut AnimationEditorState) -> Result<(), String> {
    if state.busy() {
        return Err("请等待当前动画任务完成".into());
    }
    let preview = state
        .trial_draft()
        .and_then(|draft| draft.preview.as_ref())
        .ok_or("试播输入已变更，请重新试播")?;
    let clips = preview.motion.as_ref().ok_or("当前没有根运动候选")?;
    let moving = Arc::ptr_eq(&preview.snapshot.clip, clips.trial_clip(true));
    let target = BakeTarget::ConfirmRootMotion {
        clips: clips.clone(),
        moving,
    };
    queue(state, target);
    Ok(())
}

pub(crate) fn dismiss(state: &mut AnimationEditorState) {
    if !state.busy()
        && state
            .mix
            .as_ref()
            .is_some_and(|draft| draft.motion.is_some())
    {
        mix::dismiss(state);
        state.status = "已关闭试播，原动作保留".into();
    }
}

/// 在原任务的 I/O 阶段复核主文件和冻结外链。会话补出的空材质行不属于磁盘版本。
pub(crate) fn verify_files(
    source_path: &Path,
    source: &AnimationDocument,
    target_path: &Path,
    target: &AnimationDocument,
) -> Result<(), String> {
    if !target.disk_unchanged(target_path)? {
        return Err("目标模型已在磁盘上变化，请重新载入后再试播".into());
    }
    if !std::ptr::eq(source, target) && !source.disk_unchanged(source_path)? {
        return Err("来源动作已在磁盘上变化，请重新载入后再试播".into());
    }
    Ok(())
}
