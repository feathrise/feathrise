//! 把公共面板的关键帧命令应用到场景轨道。一次手势占一个后台任务和一笔场景历史。

use super::{Channel, SceneMotionKey, SceneMotionTrack, Workbench};
use bevy::{prelude::*, tasks::{AsyncComputeTaskPool, Task, futures::check_ready}};
use feathrise_editor_animation_model::{data::Keyframe, types::KeySelection};
use feathrise_scene_content::SceneId;
use std::{collections::BTreeMap, sync::Arc};
use crate::{authoring::{AuthoringRetirement, EditorAuthoringSession, EditorCommand}, resources::SceneEditorState};
use crate::authoring::scene_motion::{SceneMotionClipChange, SceneMotionDocument};

type Tracks = Arc<Vec<Arc<SceneMotionTrack>>>;
pub(super) type Selection = Arc<BTreeMap<String, KeySelection>>;
type ChannelValues = [Option<[f32; 3]>; Channel::COUNT];
type CopiedKeys = BTreeMap<String, [Vec<StoredKey>; Channel::COUNT]>;

/// 编辑和剪贴板搬运整枚关键帧。时间以投影为准，原始值和切线始终同行，
/// 避免按欧拉角反推四元数而改变三次曲线的符号。
#[derive(Clone)]
pub(super) struct StoredKey {
    time: f32,
    value: [f32; 3],
    native: Option<Keyframe>,
}

fn stored_keys(track: &SceneMotionTrack, channel: Channel) -> impl Iterator<Item = StoredKey> {
    let curve = track.curve(channel.path());
    channel.keys(track).iter().enumerate().map(move |(i, key)| StoredKey {
        time: key.time, value: key.value, native: curve.map(|curve| curve.keys[i].clone()),
    })
}

fn replace_keys(track: &mut SceneMotionTrack, channel: Channel, keys: Vec<StoredKey>) -> Result<(), String> {
    let path = channel.path();
    *channel.keys_mut(track) = keys.iter().map(|key| SceneMotionKey { time: key.time, value: key.value }).collect();
    if keys.iter().any(|key| key.native.is_some()) {
        let curve = track.edit_curve(path)?;
        curve.keys = keys.into_iter().map(|key| {
            let mut native = key.native.unwrap_or_else(|| SceneMotionTrack::keyframe(path, SceneMotionKey { time: key.time, value: key.value }));
            native.time = key.time;
            native
        }).collect();
        // 跨片段粘贴时沿用目标插值，普通键缺失的切线由 GLB 的插值转换统一补齐。
        if curve.interpolation == "CUBICSPLINE" { curve.set_interpolation("CUBICSPLINE")?; }
    } else { track.curves.remove(path); }
    Ok(())
}

pub(super) struct Tangent {
    pub(super) time: f32,
    pub(super) axis: usize,
    pub(super) outgoing: bool,
    pub(super) slope: f32,
}

pub(super) enum Operation {
    Insert { base: SceneMotionTrack, time: f32, values: ChannelValues },
    Curve { placement: String, channel: Channel, tangent: Option<Tangent> },
    Trim { source: SceneMotionDocument, start: f32, end: f32 },
    ScaleDuration(f32),
    Delete,
    Move(f32),
    SetTime(f32),
    Copy,
    Paste { keys: Arc<CopiedKeys>, time: f32 },
}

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
                let mut remaining = keys.range((after.clone().map_or(Unbounded, Excluded), Unbounded));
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

enum Outcome {
    Copied(Arc<CopiedKeys>),
    Trimmed(SceneMotionClipChange),
    Edited { after: Tracks, selected: Selection },
}

fn collect_keys(tracks: &Tracks, selected: &Selection) -> Result<CopiedKeys, String> {
    let mut result = BTreeMap::new();
    for (id, ranges) in selected.iter() {
        let Ok(index) = tracks.binary_search_by(|track| track.placement_id.cmp(id)) else { continue; };
        let channels = Channel::ALL.map(|channel| {
            stored_keys(&tracks[index], channel).filter(|key| ranges.contains(channel.index(), key.time)).collect::<Vec<_>>()
        });
        if channels.iter().any(|keys| !keys.is_empty()) { result.insert(id.clone(), channels); }
    }
    if result.is_empty() { Err("请先选择关键帧".into()) } else { Ok(result) }
}

/// 按时间线性合并两条已排序曲线，并把相邻新键压成闭区间。未移动的键会截断选区。
fn merge_keys(target: &mut Vec<StoredKey>, added: Vec<StoredKey>, selected: &mut KeySelection, channel: Channel) -> Result<(), String> {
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
        Operation::Trim { source, start, end } => return source.trimmed_clip(start, end).map(Outcome::Trimmed),
        Operation::ScaleDuration(to) => after = SceneMotionDocument::scaled_tracks(&after, duration, to)?,
        Operation::Curve { placement, channel, tangent } => {
            let original = after.clone();
            let index = after.binary_search_by(|track| track.placement_id.cmp(&placement)).map_err(|_| "当前对象没有动画轨道")?;
            let track = Arc::make_mut(&mut Arc::make_mut(&mut after)[index]);
            let curve = track.edit_curve(channel.path())?;
            if let Some(Tangent { time, axis, outgoing, slope }) = tangent {
                let key = curve.keys.binary_search_by(|key| key.time.total_cmp(&time)).map_err(|_| "关键帧已不存在")?;
                let preview = curve.preview_tangent(key, axis, outgoing, slope).ok_or("切线编辑目标无效")?;
                // 采用公共手柄预览实际修改的键，原通道的其它关键帧保持不动。
                let edited = preview.keys.into_iter().find(|key| key.time == time).ok_or("切线预览已失效")?;
                if curve.keys[key] == edited { return Ok(Outcome::Edited { after: original, selected: selection }); }
                curve.keys[key] = edited;
            } else {
                curve.set_interpolation(curve.next_interpolation())?;
            }
            curve.validate()?;
            return Ok(Outcome::Edited { after, selected: selection });
        }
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
                    let Some(value) = value else { continue; };
                    let key = SceneMotionKey { time, value };
                    if let Some(native) = track.curves.get_mut(channel.path()) {
                        let curve = Arc::make_mut(native);
                        let mut encoded = SceneMotionTrack::keyframe(channel.path(), key).value;
                        // 以原采样的符号为准，避免写回相同姿态时翻转四元数和邻接曲线。
                        if channel == Channel::Rotation && Quat::from_slice(&encoded).dot(Quat::from_slice(&curve.sample(time))) < 0.0 {
                            for component in &mut encoded { *component = -*component; }
                        }
                        curve.insert_key(time, encoded)?;
                    }
                    SceneMotionTrack::insert_key(channel.keys_mut(track), key);
                }
                track.validate()?;
            }
        }
        Operation::Paste { keys, time } => {
            for (id, values) in keys.iter() {
                let i = after.binary_search_by(|track| track.placement_id.cmp(id)).map_err(|_| "当前片段缺少目标摆放的轨道")?;
                let track = Arc::make_mut(&mut Arc::make_mut(&mut after)[i]);
                for (channel, values) in Channel::ALL.into_iter().zip(values) {
                    if values.is_empty() { continue; }
                    if channel.keys(track).is_empty() { return Err("当前片段缺少所复制的轨道".into()); }
                    let mut target = stored_keys(track, channel).collect();
                    let mut added = values.to_vec();
                    for key in &mut added {
                        key.time += time;
                        if !key.time.is_finite() || !(0.0..=duration).contains(&key.time) { return Err("粘贴范围超过场景片段起止帧".into()); }
                    }
                    merge_keys(&mut target, added, selected.entry(id.clone()).or_default(), channel)?;
                    replace_keys(track, channel, target)?;
                }
                track.validate()?;
            }
        }
        Operation::Move(_) | Operation::SetTime(_) | Operation::Delete => {
            let mut touched = false;
            for (id, ranges) in selection.iter() {
                let Ok(index) = after.binary_search_by(|track| track.placement_id.cmp(id)) else { continue; };
                let track = Arc::make_mut(&mut Arc::make_mut(&mut after)[index]);
                for channel in Channel::ALL {
                    if !ranges.0.iter().any(|&(row, _, _)| row == channel.index()) { continue; }
                    let mut keys: Vec<_> = stored_keys(track, channel).collect();
                    if let Operation::Move(value) | Operation::SetTime(value) = op {
                        let absolute = matches!(op, Operation::SetTime(_));
                        let mut added = Vec::new();
                        keys.retain_mut(|key| {
                            if !ranges.contains(channel.index(), key.time) { return true; }
                            // 精确输入使用目标绝对时间，避免移动到近零帧时两次浮点加减丢失小数。
                            let time = if absolute { value } else { key.time + value };
                            added.push(StoredKey { time, value: key.value, native: key.native.take() });
                            false
                        });
                        if added.iter().any(|k| !k.time.is_finite() || !(0.0..=duration).contains(&k.time)) {
                            return Err("移动范围须在场景片段起止帧内".into());
                        }
                        if !added.is_empty() {
                            touched = true;
                            merge_keys(&mut keys, added, selected.entry(id.clone()).or_default(), channel)?;
                        }
                    } else {
                        let count = keys.len();
                        keys.retain(|key| !ranges.contains(channel.index(), key.time));
                        touched |= count != keys.len();
                    }
                    replace_keys(track, channel, keys)?;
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
    let targets = match &op {
        Operation::Paste { keys, .. } => Some(WriteTargets::Paste { keys: keys.clone(), after: None }),
        Operation::Trim { .. } | Operation::ScaleDuration(_) => Some(WriteTargets::Clip { next: 0 }),
        _ => None,
    };
    let pose = match &op { Operation::Insert { values, .. } => state.target.clone().map(|t| (t, state.seconds, *values)), _ => None };
    state.pending_keys = Some(Pending {
        pose, targets, seek_to: if let Operation::SetTime(time) = &op { Some(*time) } else { None },
        duration: if let Operation::ScaleDuration(to) = &op { Some((duration, *to)) } else { None },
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
        && files.as_ref().zip(session.draft.as_ref()).is_some_and(|(files, draft)| files.blocks_main_scene(draft))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authoring::scene_motion::SceneMotionPlayback;

    fn fixture(id: &str) -> Arc<SceneMotionTrack> {
        let channel = || [1.0, 2.0, 4.0].map(|time| SceneMotionKey { time, value: [time; 3] }).to_vec();
        Arc::new(SceneMotionTrack { placement_id: id.into(), position: channel(), rotation: channel(),
            scale: Vec::new(), material: default(), curves: Default::default(), supports_material: true,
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
    fn interpolation_and_tangents_follow_selected_keys_across_edits() {
        let fixture = fixture("a");
        let selection: Selection = Arc::new([("a".into(), KeySelection::single(0, 1.0))].into());
        let edit = |input, selected, op| {
            let Outcome::Edited { after, selected } = transaction(input, selected, op, 6.0).unwrap() else { panic!() };
            (after, selected)
        };
        let curve = |tangent| Operation::Curve { placement: "a".into(), channel: Channel::Position, tangent };
        let (step, sel) = edit(Arc::new(vec![fixture.clone()]), selection.clone(), curve(None));
        assert_eq!(step[0].curve("translation").unwrap().interpolation, "STEP");
        let (cubic, sel) = edit(step, sel, curve(None));
        let tangent = Tangent { time: 1.0, axis: 2, outgoing: true, slope: 2.5 };
        let (changed, sel) = edit(cubic.clone(), sel, curve(Some(tangent)));
        assert_eq!(selection, sel);
        assert_eq!(cubic[0].curve("translation").unwrap().keys[0].out_tangent[2], 0.0);
        let (moved, sel) = edit(changed, sel, Operation::Move(0.5));
        let Outcome::Copied(copy) = transaction(moved.clone(), sel.clone(), Operation::Copy, 6.0).unwrap() else { panic!() };
        let (deleted, sel) = edit(moved, sel, Operation::Delete);
        let (pasted, sel) = edit(deleted, sel, Operation::Paste { keys: copy, time: 3.0 });
        let (inserted, _) = edit(pasted, sel, Operation::Insert {
            base: (*fixture).clone(), time: 3.0, values: [Some([5.0; 3]), None, None, None, None],
        });
        let native = inserted[0].curve("translation").unwrap();
        assert_eq!(native.keys[1].time, 3.0);
        assert_eq!(native.keys[1].out_tangent[2], 2.5);
        assert_eq!(native.keys[1].value, [5.0; 3]);
        assert_eq!(native.keys.len(), inserted[0].position.len());
    }

    #[test]
    fn precise_key_frame_keeps_the_requested_time_and_rejects_collisions() {
        let tracks = Arc::new(vec![fixture("a")]);
        let selection: Selection = Arc::new([("a".into(), KeySelection::single(0, 4.0))].into());
        for time in [-1.0, 2.0, 7.0] {
            assert!(transaction(tracks.clone(), selection.clone(), Operation::SetTime(time), 6.0).is_err());
        }
        let time = 0.001 / 30.0;
        let Outcome::Edited { after, selected } = transaction(tracks.clone(), selection, Operation::SetTime(time), 6.0).unwrap() else { panic!() };
        assert_eq!(after[0].position[0].time, time);
        assert_eq!(after[0].position[0].value, [4.0; 3]);
        assert_eq!(selected["a"], KeySelection::single(0, time));
        assert_eq!(after[0].rotation, tracks[0].rotation);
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
