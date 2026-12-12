//! 把公共面板的关键帧命令应用到场景轨道。一次手势占一个后台任务和一笔场景历史。

use super::{Channel, SceneMotionKey, SceneMotionTrack, Workbench};
use bevy::{prelude::*, tasks::{AsyncComputeTaskPool, Task, futures::check_ready}};
use feathrise_editor_animation_model::types::KeySelection;
use feathrise_scene_content::SceneId;
use std::{collections::BTreeMap, sync::Arc};
use crate::{authoring::{AuthoringRetirement, EditorAuthoringSession, EditorCommand}, resources::SceneEditorState};

type Tracks = Arc<Vec<Arc<SceneMotionTrack>>>;
pub(super) type Selection = Arc<BTreeMap<String, KeySelection>>;
type ChannelValues = [Option<[f32; 3]>; Channel::COUNT];
type CopiedKeys = BTreeMap<String, [Vec<SceneMotionKey>; Channel::COUNT]>;

pub(super) enum Operation {
    Insert { base: SceneMotionTrack, time: f32, values: ChannelValues },
    Delete,
    Move(f32),
    Copy,
    Paste { keys: Arc<CopiedKeys>, time: f32 },
}

pub(super) struct Clipboard {
    pub(super) source: Arc<()>,
    pub(super) keys: Arc<CopiedKeys>,
}

struct PasteTargets {
    keys: Arc<CopiedKeys>,
    after: Option<String>,
}

impl PasteTargets {
    /// 剪贴板可能跨片段且包含很多对象。用正式摆放索引分帧核对目标权限，拒绝其中任一失效对象。
    fn advance(&mut self, context: &super::Context, session: &EditorAuthoringSession) -> Result<bool, String> {
        use std::ops::Bound::{Excluded, Unbounded};
        let mut remaining = self.keys.range((self.after.clone().map_or(Unbounded, Excluded), Unbounded));
        let mut last = None;
        for (id, _) in remaining.by_ref().take(32) {
            if !context.placement(session, id).is_some_and(super::Context::can_target) {
                return Err(format!("无法粘贴到隐藏、锁定或已失效的摆放：{id}"));
            }
            last = Some(id);
        }
        if remaining.next().is_none() { return Ok(true); }
        self.after = last.cloned();
        Ok(false)
    }
}

pub(super) struct Pending {
    scene: SceneId,
    clip: String,
    revision: u64,
    source: Arc<()>,
    before: Tracks,
    paste_targets: Option<PasteTargets>,
    pose: Option<(super::Target, f64, ChannelValues)>,
    task: Task<Result<Outcome, String>>,
}

enum Outcome {
    Copied(Arc<CopiedKeys>),
    Edited { after: Tracks, selected: Selection },
}

fn collect_keys(tracks: &Tracks, selected: &Selection) -> Result<CopiedKeys, String> {
    let mut result = BTreeMap::new();
    for (id, ranges) in selected.iter() {
        let Ok(index) = tracks.binary_search_by(|track| track.placement_id.cmp(id)) else { continue; };
        let channels = Channel::ALL.map(|channel| {
            channel.keys(&tracks[index]).iter().filter(|key| ranges.contains(channel.index(), key.time)).copied().collect::<Vec<_>>()
        });
        if channels.iter().any(|keys| !keys.is_empty()) { result.insert(id.clone(), channels); }
    }
    if result.is_empty() { Err("请先选择关键帧".into()) } else { Ok(result) }
}

/// 按时间线性合并两条已排序曲线，并把相邻新键压成闭区间。未移动的键会截断选区。
fn merge_keys(target: &mut Vec<SceneMotionKey>, added: Vec<SceneMotionKey>, selected: &mut KeySelection, channel: Channel) -> Result<(), String> {
    let mut old = std::mem::take(target).into_iter().peekable();
    let mut added = added.into_iter().peekable();
    target.reserve(old.len() + added.len());
    let mut run = None;
    while old.peek().is_some() || added.peek().is_some() {
        let take_new = match (old.peek(), added.peek()) {
            (Some(a), Some(b)) => {
                if a.time == b.time { return Err("目标位置已有关键帧".into()); }
                b.time < a.time
            }
            (_, Some(_)) => true,
            _ => false,
        };
        if take_new {
            let key = added.next().unwrap();
            if target.last().is_some_and(|last| last.time >= key.time) { return Err("所选键在目标帧发生重叠".into()); }
            run.get_or_insert(key.time);
            target.push(key);
        } else {
            if let Some(start) = run.take() { selected.0.push((channel.index(), start, target.last().unwrap().time)); }
            target.push(old.next().unwrap());
        }
    }
    if let Some(start) = run { selected.0.push((channel.index(), start, target.last().unwrap().time)); }
    Ok(())
}

fn transaction(before: Tracks, selection: Selection, op: Operation, duration: f32) -> Result<Outcome, String> {
    // 只在计算池复制轨道指针和改动的通道，场景主线程在身份匹配后直接采用完整结果。
    let mut after = before;
    let mut selected = BTreeMap::new();
    match op {
        Operation::Copy => {
            let mut keys = collect_keys(&after, &selection)?;
            let first = keys.values().flatten().filter_map(|channel| channel.first()).map(|key| key.time).fold(f32::INFINITY, f32::min);
            for key in keys.values_mut().flatten().flatten() { key.time -= first; }
            return Ok(Outcome::Copied(Arc::new(keys)));
        }
        Operation::Insert { base, time, values } => {
            let found = after.binary_search_by(|track| track.placement_id.cmp(&base.placement_id));
            let mut ranges = KeySelection::default();
            let unchanged = Channel::ALL.into_iter().zip(values).all(|(channel, value)| {
                value.is_none_or(|value| found.ok().and_then(|i| {
                    let keys = channel.keys(&after[i]);
                    keys.binary_search_by(|key| key.time.total_cmp(&time)).ok().map(|j| keys[j].value)
                }) == Some(value))
            });
            for (channel, value) in Channel::ALL.into_iter().zip(values) {
                if value.is_some() { ranges.0.push((channel.index(), time, time)); }
            }
            selected.insert(base.placement_id.clone(), ranges);
            if !unchanged {
                let (playback, collider, supports_material) = (base.playback, base.collider, base.supports_material);
                let tracks = Arc::make_mut(&mut after);
                let index = found.unwrap_or_else(|i| { tracks.insert(i, Arc::new(base)); i });
                let track = Arc::make_mut(&mut tracks[index]);
                track.duration_seconds = duration;
                track.playback = playback;
                track.collider = collider;
                track.supports_material = supports_material;
                for (channel, value) in Channel::ALL.into_iter().zip(values) {
                    if let Some(value) = value { SceneMotionTrack::insert_key(channel.keys_mut(track), SceneMotionKey { time, value }); }
                }
                track.validate()?;
            }
        }
        Operation::Paste { keys, time } => {
            for (id, values) in keys.iter() {
                let i = after.binary_search_by(|track| track.placement_id.cmp(id)).map_err(|_| "当前片段缺少目标摆放的轨道")?;
                let track = Arc::make_mut(&mut Arc::make_mut(&mut after)[i]);
                for (channel, values) in Channel::ALL.into_iter().zip(values) {
                    let target = channel.keys_mut(track);
                    if target.is_empty() && !values.is_empty() { return Err("当前片段缺少所复制的轨道".into()); }
                    if values.is_empty() { continue; }
                    let mut added = values.to_vec();
                    for key in &mut added {
                        key.time += time;
                        if !key.time.is_finite() || !(0.0..=duration).contains(&key.time) { return Err("粘贴范围超过场景片段起止帧".into()); }
                    }
                    merge_keys(target, added, selected.entry(id.clone()).or_default(), channel)?;
                }
                track.validate()?;
            }
        }
        Operation::Move(_) | Operation::Delete => {
            let moved = match op { Operation::Move(delta) => Some(delta), _ => None };
            let mut touched = false;
            for (id, ranges) in selection.iter() {
                let Ok(index) = after.binary_search_by(|track| track.placement_id.cmp(id)) else { continue; };
                let track = Arc::make_mut(&mut Arc::make_mut(&mut after)[index]);
                for channel in Channel::ALL {
                    let keys = channel.keys_mut(track);
                    if let Some(delta) = moved {
                        let mut added = Vec::new();
                        keys.retain(|key| {
                            if !ranges.contains(channel.index(), key.time) { return true; }
                            added.push(SceneMotionKey { time: key.time + delta, value: key.value });
                            false
                        });
                        if added.iter().any(|k| !k.time.is_finite() || !(0.0..=duration).contains(&k.time)) {
                            return Err("移动范围须在场景片段起止帧内".into());
                        }
                        if !added.is_empty() {
                            touched = true;
                            merge_keys(keys, added, selected.entry(id.clone()).or_default(), channel)?;
                        }
                    } else {
                        let count = keys.len();
                        keys.retain(|key| !ranges.contains(channel.index(), key.time));
                        touched |= count != keys.len();
                    }
                }
                if track.is_empty() { Arc::make_mut(&mut after).remove(index); }
                else if !track.has_transform_keys() { track.collider = None; }
            }
            if !touched { return Err("请先选择关键帧".into()); }
        }
    }
    Ok(Outcome::Edited { after, selected: Arc::new(selected) })
}

pub(super) fn start(state: &mut Workbench, session: &EditorAuthoringSession, op: Operation) {
    let Some(draft) = &session.draft else { return; };
    let motion = &draft.motion;
    let Some((_, before)) = motion.track_snapshot() else { return; };
    let Some(clip) = motion.active_clip_id() else { return; };
    if state.pending_keys.is_some() { return; }
    let input = before.clone();
    let selected = state.keys.clone();
    let duration = motion.timing().duration_seconds;
    let paste_targets = if let Operation::Paste { keys, .. } = &op { Some(PasteTargets { keys: keys.clone(), after: None }) } else { None };
    let pose = match &op { Operation::Insert { values, .. } => state.target.clone().map(|t| (t, state.seconds, *values)), _ => None };
    state.pending_keys = Some(Pending {
        pose, paste_targets,
        scene: draft.scene_id.clone(), clip: clip.to_owned(), revision: session.revision,
        source: motion.source.clone(), before,
        task: AsyncComputeTaskPool::get().spawn(async move { transaction(input, selected, op, duration) }),
    });
}

pub(super) fn finish(
    context: super::Context, mut state: ResMut<Workbench>, mut editor: ResMut<SceneEditorState>,
    mut session: ResMut<EditorAuthoringSession>, mut retirement: ResMut<AuthoringRetirement>,
    files: Option<Res<crate::ui::file_manager::FileWriteReservations>>,
) {
    let Some(active) = state.pending_keys.as_mut() else { return; };
    if let Some(targets) = active.paste_targets.as_mut() {
        match targets.advance(&context, &session) {
            Ok(false) => return,
            Ok(true) => active.paste_targets = None,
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
    if !current {
        retirement.push((work.before, result));
        editor.status = "场景已变化，关键帧操作已取消".into();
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
        Ok(Outcome::Edited { after, selected }) => {
            if files.as_ref().zip(session.draft.as_ref()).is_some_and(|(files, draft)| files.blocks_main_scene(draft)) {
                retirement.push((work.before, after, selected));
                editor.status = crate::ui::file_manager::BLENDER_FILE_BLOCKER.into();
                return; // 后台候选发起后若主 GLB 归于 Blender，当前动画仍保留原整笔结果。
            }
            let motion = &mut session.draft.as_mut().unwrap().motion;
            let changed = !Arc::ptr_eq(&work.before, &after);
            if changed && let Err(reason) = motion.replace_tracks(&work.clip, &work.before, &after) {
                retirement.push((work.before, after, selected)); editor.status = reason; return;
            }
            let visible = state.scene.as_ref() == Some(&work.scene) && state.clip_id.as_ref() == Some(&work.clip);
            if visible {
                retirement.push(std::mem::replace(&mut state.keys, selected));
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
            session.undo.push(EditorCommand::SceneMotionChanged { clip_id: work.clip, before: work.before, after });
            retirement.push(std::mem::take(&mut session.redo));
            session.mark_changed(&mut editor);
            state.selection_revision = Some(session.revision);
            editor.status = "已更新场景关键帧".into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authoring::scene_motion::SceneMotionPlayback;

    fn fixture(id: &str) -> Arc<SceneMotionTrack> {
        let channel = || [1.0, 2.0, 4.0].map(|time| SceneMotionKey { time, value: [time; 3] }).to_vec();
        Arc::new(SceneMotionTrack { placement_id: id.into(), position: channel(), rotation: channel(),
            scale: Vec::new(), material: default(), supports_material: true,
            duration_seconds: 6.0, playback: SceneMotionPlayback::Once, collider: None })
    }

    #[test]
    fn inserting_unchanged_keys_selects_them_without_creating_history() {
        let tracks = Arc::new(vec![fixture("a")]);
        let op = Operation::Insert { base: (*tracks[0]).clone(), time: 1.0, values: [Some([1.0; 3]), None, None, None, None] };
        let Outcome::Edited { after, selected } = transaction(tracks.clone(), Default::default(), op, 6.0).unwrap() else { panic!() };
        assert!(Arc::ptr_eq(&tracks, &after));
        assert_eq!(selected["a"], KeySelection::single(0, 1.0));
    }

    #[test]
    fn moving_two_objects_is_atomic_and_keeps_interleaved_stationary_keys_unselected() {
        let tracks = Arc::new(vec![fixture("a"), fixture("b")]);
        let selection: Selection = Arc::new(["a", "b"].map(|id| (id.into(), KeySelection(vec![(0, 1.0, 2.0), (1, 2.0, 2.0)]))).into());
        assert!(transaction(tracks.clone(), selection.clone(), Operation::Move(2.0), 6.0).is_err());
        assert_eq!(tracks[0].position[0].time, 1.0);
        let Outcome::Edited { after, selected, .. } = transaction(tracks.clone(), selection, Operation::Move(2.5), 6.0).unwrap() else { panic!() };
        for track in after.iter() {
            assert_eq!(track.position.iter().map(|key| key.time).collect::<Vec<_>>(), [3.5, 4.0, 4.5]);
            let copied = &selected[&track.placement_id];
            assert!(copied.contains(0, 3.5) && copied.contains(0, 4.5) && copied.contains(1, 4.5));
            assert!(!copied.contains(0, 4.0));
        }
        let Outcome::Copied(keys) = transaction(after.clone(), selected, Operation::Copy, 6.0).unwrap() else { panic!() };
        let Outcome::Edited { after: pasted, .. } = transaction(after, Default::default(), Operation::Paste { keys, time: 0.25 }, 6.0).unwrap() else { panic!() };
        assert_eq!(pasted[0].position.len(), 5);
        assert_eq!(pasted[1].rotation[1].time, 1.25);
    }
}
