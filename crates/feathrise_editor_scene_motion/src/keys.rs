//! 在线程池执行关键帧编辑、剪贴板和曲线事务，不持有场景会话及选区的可变借用。

use bevy::math::Quat;
use bevy::{prelude::App, tasks::AsyncComputeTaskPool};
use feathrise_editor_animation_model::{data::key_edit::{self, Change}, types::KeySelection};
use feathrise_editor_scene_model::motion::{SceneMotionDocument, SceneMotionKey, SceneMotionTrack, keys::*};
use std::{collections::BTreeMap, sync::Arc};

pub(super) fn install(app: &mut App) {
    app.insert_resource(KeyWorker(|before, selection, op, duration| {
        AsyncComputeTaskPool::get().spawn(async move { transaction(before, selection, op, duration) })
    }));
}

fn stored_key(track: &SceneMotionTrack, channel: Channel) -> impl Fn(usize) -> StoredKey + '_ {
    let curve = track.curve(channel.path());
    let keys = channel.keys(track);
    move |i| StoredKey {
        time: keys[i].time, value: keys[i].value, native: curve.map(|curve| curve.keys[i].clone()),
    }
}

fn edit_channel(track: &mut SceneMotionTrack, channel: Channel, change: Change<'_, StoredKey>, duration: f32,
    selected: &mut KeySelection) -> Result<bool, String> {
    let mut keys = (0..channel.keys(track).len()).map(stored_key(track, channel)).collect();
    if !key_edit::apply(&mut keys, channel.index(), change, Some(duration), selected)? { return Ok(false); }
    replace_keys(track, channel, keys)?;
    Ok(true)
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

fn collect_keys(tracks: &Tracks, selected: &Selection) -> Result<CopiedKeys, String> {
    let mut result = BTreeMap::new();
    for (id, ranges) in selected.iter() {
        let Ok(index) = tracks.binary_search_by(|track| track.placement_id.cmp(id)) else { continue; };
        let channels = Channel::ALL.map(|channel| {
            let track = &tracks[index];
            key_edit::copy(channel.index(), ranges, channel.keys(track).iter().map(|key| key.time), stored_key(track, channel))
        });
        if channels.iter().any(|keys| !keys.is_empty()) { result.insert(id.clone(), channels); }
    }
    let origin = key_edit::origin(result.values().flatten())?;
    Ok(CopiedKeys { channels: result, origin })
}

fn transaction(before: Tracks, selection: Selection, op: Operation, duration: f32) -> Result<Outcome, String> {
    // 只在计算池复制轨道指针和改动的通道，场景主线程在身份匹配后直接采用完整结果。
    let mut after = before;
    let mut selected = BTreeMap::new();
    match op {
        Operation::KeyBatch(tool) => {
            let mut range = key_edit::TimeRange::default();
            for (id, ranges) in selection.iter() {
                let index = after.binary_search_by(|t| t.placement_id.cmp(id)).map_err(|_| "所选对象的轨道已改变")?;
                for channel in Channel::ALL {
                    if ranges.0.iter().any(|&(row, _, _)| row == channel.index()) {
                        range.include(channel.index(), ranges, channel.keys(&after[index]).iter().map(|k| k.time));
                    }
                }
            }
            let original = after.clone();
            for (id, ranges) in selection.iter() {
                let index = after.binary_search_by(|t| t.placement_id.cmp(id)).unwrap();
                let mut track = (*after[index]).clone();
                let mut updated = KeySelection::default();
                for channel in Channel::ALL {
                    if !ranges.0.iter().any(|&(row, _, _)| row == channel.index()) { continue; }
                    track.edit_keys(channel, |curve| {
                        curve.edit_selected(tool, range, channel.index(), ranges, Some(duration), &mut updated)
                    })?;
                }
                if track != *after[index] {
                    track.validate()?;
                    Arc::make_mut(&mut after)[index] = Arc::new(track);
                }
                if !updated.0.is_empty() { selected.insert(id.clone(), updated); }
            }
            if Arc::ptr_eq(&after, &original) { return Err("没有可修改的关键帧；请选择通道中的关键帧或改变姿势".into()); }
        }
        Operation::Trim { source, start, end } => return source.trimmed_clip(start, end).map(Outcome::Trimmed),
        Operation::ScaleDuration(to) => after = SceneMotionDocument::scaled_tracks(&after, duration, to)?,
        Operation::Curve { placement, channel, edit } => {
            let index = after.binary_search_by(|track| track.placement_id.cmp(&placement)).map_err(|_| "当前对象没有动画轨道")?;
            let track = Arc::make_mut(&mut Arc::make_mut(&mut after)[index]);
            if let Some((time, key)) = edit {
                if key.time > duration { return Err("关键帧时间超出片段结束帧".into()); }
                selected.insert(placement, KeySelection::single(channel.index(), key.time));
                // 使用预览中同一枚完整键，保留曲线符号、未编辑分量及用户调整的切线。
                track.edit_keys(channel, |curve| {
                    let i = curve.keys.binary_search_by(|k| k.time.total_cmp(&time)).map_err(|_| "关键帧已不存在")?;
                    let i = curve.move_key(i, key.time)?;
                    curve.keys[i] = key;
                    Ok(())
                })?;
                track.validate()?;
            } else {
                let curve = track.edit_curve(channel.path())?;
                curve.set_interpolation(curve.next_interpolation())?;
                curve.validate()?;
                return Ok(Outcome::Edited { after, selected: selection });
            }
        }
        Operation::Copy => return collect_keys(&after, &selection).map(|keys| Outcome::Copied(Arc::new(keys))),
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
            for (id, values) in &keys.channels {
                let i = after.binary_search_by(|track| track.placement_id.cmp(id)).map_err(|_| "当前片段缺少目标摆放的轨道")?;
                let track = Arc::make_mut(&mut Arc::make_mut(&mut after)[i]);
                for (channel, values) in Channel::ALL.into_iter().zip(values) {
                    if values.is_empty() { continue; }
                    if channel.keys(track).is_empty() { return Err("当前片段缺少所复制的轨道".into()); }
                    let change = Change::Paste { keys: values, origin: keys.origin, at: time };
                    edit_channel(track, channel, change, duration, selected.entry(id.clone()).or_default())?;
                }
                track.validate()?;
            }
        }
        Operation::Move(_) | Operation::SetTime(_) | Operation::Delete => {
            let mut touched = false;
            for (id, ranges) in selection.iter() {
                let Ok(index) = after.binary_search_by(|track| track.placement_id.cmp(id)) else { continue; };
                let track = Arc::make_mut(&mut Arc::make_mut(&mut after)[index]);
                let mut updated = KeySelection::default();
                for channel in Channel::ALL {
                    if !ranges.0.iter().any(|&(row, _, _)| row == channel.index()) { continue; }
                    let change = match op {
                        Operation::Move(delta) => Change::Move(ranges, delta),
                        Operation::SetTime(time) => Change::SetTime(ranges, time),
                        Operation::Delete => Change::Delete(ranges),
                        _ => unreachable!(),
                    };
                    touched |= edit_channel(track, channel, change, duration, &mut updated)?;
                }
                if !updated.0.is_empty() { selected.insert(id.clone(), updated); }
                if track.is_empty() { Arc::make_mut(&mut after).remove(index); }
                else if !track.has_transform_keys() { track.collider = None; }
            }
            if !touched { return Err("请先选择关键帧".into()); }
        }
    }
    Ok(Outcome::Edited { after, selected: Arc::new(selected) })
}
#[cfg(test)]
mod tests {
    use super::*;
    use bevy::prelude::default;
    use feathrise_editor_scene_model::motion::SceneMotionPlayback;

    fn fixture(id: &str) -> Arc<SceneMotionTrack> {
        let channel = || [1.0, 2.0, 4.0].map(|time| SceneMotionKey { time, value: [time; 3] }).to_vec();
        Arc::new(SceneMotionTrack { placement_id: id.into(), position: channel(), rotation: channel(),
            scale: Vec::new(), material: default(), curves: Default::default(), supports_material: true,
            duration_seconds: 6.0, playback: SceneMotionPlayback::Once, collider: None })
    }

    #[test]
    fn curve_batch_rescales_two_objects_against_the_same_anchor_and_updates_rotation_projection() {
        let tracks = Arc::new(vec![fixture("a"), fixture("b")]);
        let sel: Selection = Arc::new([
            ("a".into(), KeySelection(vec![(0, 1., 4.)])),
            ("b".into(), KeySelection(vec![(1, 2., 4.)])),
        ].into());
        let scale = |s| Operation::KeyBatch(key_edit::KeyBatch::Scale(s));
        assert!(transaction(tracks.clone(), sel.clone(), scale(2.), 6.).is_err());
        let Outcome::Edited { after, selected } = transaction(tracks.clone(), sel, scale(0.5), 6.).unwrap() else { panic!() };
        assert!(selected["b"].contains(1, 1.5));
        assert_eq!(after[0].position[2].time, 2.5);
        assert_eq!(after[1].rotation[1].time, 1.5);
        assert_eq!(after[1].curve("rotation").unwrap().keys[1].time, 1.5);
        assert_eq!(after[1].position, tracks[1].position);
        assert_eq!(tracks[1].rotation[1].time, 2.);
    }

    #[test]
    fn unchanged_rotation_does_not_create_a_native_track_or_empty_history() {
        let tracks = Arc::new(vec![fixture("a")]);
        let batch = Operation::KeyBatch;
        let single: Selection = Arc::new([("a".into(), KeySelection::single(1, 1.))].into());
        assert!(transaction(tracks.clone(), single, batch(key_edit::KeyBatch::CloseLoop), 6.).is_err());
        let group: Selection = Arc::new([("a".into(), KeySelection(vec![(0, 1., 4.), (1, 1., 1.)]))].into());
        assert!(transaction(tracks.clone(), group.clone(), batch(key_edit::KeyBatch::Scale(1.)), 6.).is_err());
        let Outcome::Edited { after, .. } = transaction(tracks.clone(), group,
            batch(key_edit::KeyBatch::CloseLoop), 6.).unwrap() else { panic!() };
        assert_eq!(after[0].position[0].value, after[0].position[2].value);
        assert_eq!(after[0].rotation, tracks[0].rotation);
        assert!(after[0].curve("rotation").is_none());
    }

    #[test]
    fn curve_point_on_a_plain_scene_track_changes_time_and_value_without_a_duplicate() {
        let tracks = Arc::new(vec![fixture("a")]);
        let op = |time| Operation::Curve {
            placement: "a".into(), channel: Channel::Position,
            edit: Some((2., SceneMotionTrack::keyframe("translation", SceneMotionKey { time, value: [12.,2.,2.] }))),
        };
        assert!(transaction(tracks.clone(), Default::default(), op(4.), 6.).is_err());
        let Outcome::Edited { after, selected } = transaction(tracks, Default::default(), op(2.5), 6.).unwrap() else { panic!() };
        assert_eq!(after[0].position.len(), 3);
        assert_eq!(after[0].position[1], SceneMotionKey { time: 2.5, value: [12.,2.,2.] });
        assert_eq!(selected["a"], KeySelection::single(0, 2.5));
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
        let curve = |edit| Operation::Curve { placement: "a".into(), channel: Channel::Position, edit };
        let (step, sel) = edit(Arc::new(vec![fixture.clone()]), selection.clone(), curve(None));
        assert_eq!(step[0].curve("translation").unwrap().interpolation, "STEP");
        let (cubic, sel) = edit(step, sel, curve(None));
        let mut key = cubic[0].curve("translation").unwrap().keys[0].clone();
        key.out_tangent[2] = 2.5;
        let (changed, sel) = edit(cubic.clone(), sel, curve(Some((1.0, key))));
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
        assert!(transaction(after.clone(), Default::default(), Operation::Paste { keys: keys.clone(), time: 5.5 }, 6.0).is_err());
        let Outcome::Edited { after: pasted, selected } = transaction(after, Default::default(), Operation::Paste { keys, time: 0.25 }, 6.0).unwrap() else { panic!() };
        assert_eq!(selected["a"], KeySelection(vec![(0, 0.25, 1.25), (1, 1.25, 1.25)]));
        assert_eq!(selected["a"], selected["b"]);
        assert_eq!(pasted[0].position.len(), 5);
        assert_eq!(pasted[1].rotation[1].time, 1.25);
    }
}
