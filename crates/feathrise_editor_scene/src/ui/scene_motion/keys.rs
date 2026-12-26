//! 场景会话负责核对文档身份、摆放权限和历史提交，曲线计算由场景动画插件执行。

use super::Workbench;
use bevy::{prelude::*, tasks::{Task, futures::check_ready}};
use feathrise_scene_content::SceneId;
use std::sync::Arc;
use crate::{authoring::{AuthoringRetirement, EditorAuthoringSession, EditorCommand}, resources::SceneEditorState};
pub(super) use feathrise_editor_scene_model::motion::keys::*;

pub(super) struct Clipboard {
    pub(super) source: Arc<()>,
    pub(super) keys: Arc<CopiedKeys>,
}

enum WriteTargets {
    Paste { keys: Arc<CopiedKeys>, after: Option<String> },
    Clip { next: usize },
}

impl WriteTargets {
    /// 整段变速、裁剪和粘贴可能涉及大量摆放，沿用每帧 32 项的原权限核对预算。
    fn advance(&mut self, context: &super::Context, session: &EditorAuthoringSession, tracks: &Tracks) -> Result<bool, String> {
        use std::ops::Bound::{Excluded, Unbounded};
        const BATCH: usize = 32;
        let check = |id: &str| {
            if context.placement(session, id).is_some_and(super::Context::can_target) { Ok(()) }
            else { Err(format!("目标摆放已隐藏、锁定或失效：{id}")) }
        };
        match self {
            Self::Clip { next } => {
                let end = (*next + BATCH).min(tracks.len());
                for track in &tracks[*next..end] { check(&track.placement_id)?; }
                *next = end;
                Ok(end == tracks.len())
            }
            Self::Paste { keys, after } => {
                let mut remaining = keys.channels.range((after.clone().map_or(Unbounded, Excluded), Unbounded));
                let mut last = None;
                for (id, _) in remaining.by_ref().take(BATCH) {
                    check(id)?;
                    last = Some(id);
                }
                if remaining.next().is_none() { return Ok(true); }
                *after = last.cloned();
                Ok(false)
            }
        }
    }
}

pub(super) struct Pending {
    scene: SceneId,
    clip: String,
    revision: u64,
    source: Arc<()>,
    before: Tracks,
    targets: Option<WriteTargets>,
    duration: Option<(f32, f32)>,
    pose: Option<(super::Target, f64, ChannelValues)>,
    seek_to: Option<f32>,
    task: Task<Result<Outcome, String>>,
}


pub(super) fn start(worker: &KeyWorker, state: &mut Workbench, session: &EditorAuthoringSession, op: Operation) {
    let Some(draft) = &session.draft else { return; };
    let motion = &draft.motion;
    let Some((_, before)) = motion.track_snapshot() else { return; };
    let Some(clip) = motion.active_clip_id() else { return; };
    if state.pending_keys.is_some() { return; }
    let input = before.clone();
    let selected = state.keys.clone();
    let duration = motion.timing().duration_seconds;
    let targets = match &op {
        Operation::Paste { keys, .. } => Some(WriteTargets::Paste { keys: keys.clone(), after: None }),
        Operation::Trim { .. } | Operation::ScaleDuration(_) => Some(WriteTargets::Clip { next: 0 }),
        _ => None,
    };
    let pose = match &op { Operation::Insert { values, .. } => state.target.clone().map(|t| (t, state.seconds, *values)), _ => None };
    state.pending_keys = Some(Pending {
        pose, targets, seek_to: match &op {
            Operation::SetTime(time) => Some(*time),
            Operation::Curve { edit: Some((time, key)), .. } if *time != key.time => Some(key.time),
            _ => None,
        },
        duration: if let Operation::ScaleDuration(to) = &op { Some((duration, *to)) } else { None },
        scene: draft.scene_id.clone(), clip: clip.to_owned(), revision: session.revision,
        source: motion.source.clone(), before,
        task: (worker.0)(input, selected, op, duration),
    });
}

pub(super) fn finish(
    context: super::Context, mut state: ResMut<Workbench>, mut editor: ResMut<SceneEditorState>,
    mut session: ResMut<EditorAuthoringSession>, mut retirement: ResMut<AuthoringRetirement>,
    files: Option<Res<crate::ui::file_manager::FileWriteReservations>>,
) {
    let Some(active) = state.pending_keys.as_mut() else { return; };
    if let Some(targets) = active.targets.as_mut() {
        match targets.advance(&context, &session, &active.before) {
            Ok(false) => return,
            Ok(true) => active.targets = None,
            Err(reason) => {
                retirement.push(state.pending_keys.take());
                editor.status = reason;
                return;
            }
        }
    }
    let Some(result) = check_ready(&mut active.task) else { return; };
    let work = state.pending_keys.take().unwrap();
    let current = session.revision == work.revision && session.draft.as_ref().is_some_and(|draft|
        draft.scene_id == work.scene && Arc::ptr_eq(&draft.motion.source, &work.source));
    let retiming = work.duration.is_some() || matches!(result, Ok(Outcome::Trimmed(_)));
    if !current || retiming && (context.scene(&editor, &session) != Some(&work.scene)
        || state.clip_id.as_ref() != Some(&work.clip) || !state.editing || !state.draft.is_empty()
        || session.draft.as_ref().and_then(|draft| draft.motion.active_clip_id()) != Some(work.clip.as_str()))
    {
        retirement.push((work.before, result));
        editor.status = "场景已变化，关键帧操作已取消".into();
        return;
    }
    if matches!(result, Ok(Outcome::Trimmed(_) | Outcome::Edited { .. }))
        && files.as_ref().zip(session.draft.as_ref()).is_some_and(|(files, draft)| draft.placement_file_locked(files))
    {
        // 后台候选发起后若主 GLB 归于 Blender，当前动画仍保留原整笔结果。
        retirement.push((work.before, result));
        editor.status = crate::ui::file_manager::BLENDER_FILE_BLOCKER.into();
        return;
    }
    match result {
        Err(reason) => editor.status = reason,
        Ok(Outcome::Copied(keys)) => {
            // 切到其他文档或工作区后，迟到的复制不能替换当前作者的剪贴板。
            if context.scene(&editor, &session) != Some(&work.scene) || state.clip_id.as_ref() != Some(&work.clip) {
                retirement.push(keys); return;
            }
            retirement.push(state.clipboard.replace(Clipboard { source: work.source, keys }));
            editor.status = "已复制所选关键帧".into();
        }
        Ok(Outcome::Trimmed(change)) => {
            match session.add_trimmed_scene_motion_clip(change) {
                Ok(id) => {
                    retirement.push(std::mem::take(&mut state.keys));
                    state.open(&work.scene, Some(&id), true);
                    retirement.push(std::mem::take(&mut session.redo));
                    session.mark_changed(&mut editor);
                    editor.status = "已裁剪为新动作".into();
                }
                Err(reason) => editor.status = reason,
            }
        }
        Ok(Outcome::Edited { after, selected }) => {
            let motion = &mut session.draft.as_mut().unwrap().motion;
            let changed = !Arc::ptr_eq(&work.before, &after);
            if changed && let Err(reason) = motion.replace_tracks(&work.clip, &work.before, &after, work.duration) {
                retirement.push((work.before, after, selected)); editor.status = reason; return;
            }
            let visible = state.scene.as_ref() == Some(&work.scene) && state.clip_id.as_ref() == Some(&work.clip);
            if visible {
                retirement.push(std::mem::replace(&mut state.keys, selected));
                if let Some(time) = work.seek_to {
                    state.seek(f64::from(time), motion.timing().duration_seconds);
                }
                if let Some((from, to)) = work.duration {
                    let position = state.seconds * f64::from(to) / f64::from(from);
                    state.seek(position, to);
                }
                if let Some((target, time, values)) = &work.pose
                    && state.target.as_ref() == Some(target) && state.seconds == *time
                {
                    // 只清理这次插入的旧姿势；等待后台期间输入的新数值仍属当前草稿。
                    for (channel, value) in Channel::ALL.into_iter().zip(*values) {
                        if let Some(value) = value { state.draft.clear_keyed_value(channel, value); }
                    }
                }
            } else { retirement.push(selected); }
            if !changed { return; }
            session.undo.push(EditorCommand::SceneMotionChanged { clip_id: work.clip, before: work.before, after, duration: work.duration });
            retirement.push(std::mem::take(&mut session.redo));
            session.mark_changed(&mut editor);
            state.selection_revision = Some(session.revision);
            editor.status = "已更新场景关键帧".into();
        }
    }
}
