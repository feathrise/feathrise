//! 框选、移动、复制和姿势插帧的后台事务；整组冲突检查通过后才发布一份新文档。

pub(super) use super::types::{Clipboard, Command};
pub(super) use super::composition::{clip_import_plan, prepare_clip_preview};
use super::{data::*, resources::Edit, types::{KeySelection, PoseDraft, PoseProperty}};
use bevy::prelude::*;
use std::{collections::HashSet, path::PathBuf, sync::{Arc, atomic::AtomicBool}};

pub fn copy(
    document: &AnimationDocument,
    clip: usize,
    selection: &KeySelection,
    source: PathBuf,
) -> Result<Arc<Clipboard>, String> {
    let clip = document.clips.get(clip).ok_or("动作已改变")?;
    let keys: Vec<_> = clip
        .channels
        .iter()
        .enumerate()
        .filter_map(|(i, c)| {
            let keys = key_edit::copy(i, selection, c.keys.iter().map(|k| k.time), |j| c.keys[j].clone());
            (!keys.is_empty()).then(|| (c.node, c.path.clone(), keys))
        })
        .collect();
    let origin = key_edit::origin(keys.iter().map(|(_, _, keys)| keys))?;
    Ok(Arc::new(Clipboard {
        source,
        source_identity: document.source_identity.clone(),
        origin,
        keys,
    }))
}

#[cfg(test)]
pub(super) fn build(document: &AnimationDocument, command: Command) -> Result<Edit, String> {
    build_with_selection(document, command, &mut KeySelection::default(), &mut None)
}

pub(super) fn build_with_selection(document: &AnimationDocument, command: Command, selected: &mut KeySelection,
    feedback: &mut Option<String>) -> Result<Edit, String> {
    use key_edit::Change;
    let clip_position = |id| document.clip_position(id).ok_or_else(|| "动画片段已改变，请重新选择".to_owned());
    let clip = match &command {
        Command::Bake { expected, clip, fps, cancel, target } => {
            use super::types::BakeTarget;
            if !std::ptr::eq(expected.as_ref(), document) { return Err("骨架文档已变化，请重新烘焙".into()); }
            let snapshot = match target {
                BakeTarget::RepairScale { channel, key } => {
                    let copy = super::quality::repair::repaired_copy(document, *clip, *channel, *key, cancel)?;
                    *feedback = Some("已新增缩放修复副本，原片段已保留".into());
                    copy
                }
                BakeTarget::AutoFootLock { stride } => {
                    let (samples, message) = super::kinematics::auto_lock(document, *clip, *fps, *stride, cancel)?;
                    // 只替换当前动作的六条腿部旋转曲线。后台合并完成前不发布任何一只脚。
                    let edit = pose_edit(document, *clip, &samples, cancel)?;
                    *feedback = Some(message);
                    return Ok(edit);
                }
                BakeTarget::Rig => document.bake_rig(*clip, *fps as f32, cancel)?,
                BakeTarget::PreviewMix(layers) => document.bake_mix(layers, *fps as f32, cancel)?,
                BakeTarget::ConfirmMix(snapshot) => snapshot.clone(),
                BakeTarget::InspectQuality(_) => return Err("动作检查不能生成编辑记录".into()),
                BakeTarget::PreviewRootMotion { .. } => return Err("根运动试播不能作为文档编辑提交".into()),
                BakeTarget::ConfirmRootMotion { clips, moving } => {
                    check_bake_cancel(cancel)?;
                    return super::root_motion::append(clips, document, *moving);
                }
            };
            return Ok(Edit::ClipSlot { position: document.clips.len(), snapshot, insert_forward: true });
        }
        Command::ImportClips { source, rows, adapt, ticket, plan, prepared } => {
            // 跨文件预检已经解析过冻结选区。同文件普通粘贴仍在该后台命令中解析一次。
            let local = plan.is_none().then(|| source.tree_rows_checked(rows, || ticket.strong_count() == 0)).transpose()?;
            let rows = local.as_deref().unwrap_or(rows.as_ref());
            return super::composition::import_with_plan(document, source, rows, *adapt, ticket, plan.as_deref(), prepared.as_ref());
        }
        Command::GenerateMotions { expected, request } => {
            if !std::ptr::eq(expected.as_ref(), document) { return Err("模型已换代，请重新打开动作生成面板".into()); }
            return super::motion::generate(document, *request);
        }
        Command::CreateClip => return Ok(Edit::AppendClip(Arc::new(document.create_clip()?))),
        Command::CreateMorphTrack { clip, node } => {
            let original = document.clips.get(*clip).ok_or("动作已改变")?;
            let mut appended = vec![document.create_morph_track(original, *node)?];
            document.prepare_material_channels(&original.channels, &mut appended);
            // 轨道创建走普通通道历史，撤销后可重做，保存时保留源文件的其他动画。
            return Ok(Edit::Channels {
                clip: *clip,
                duration: None,
                preserve_pose_bone: false,
                values: Default::default(),
                appended: appended.into(),
                first_appended: original.channels.len(),
            });
        }
        Command::RenameClip { id, name } => {
            let clip = clip_position(*id)?;
            let before = document.clips[clip].name.clone();
            let after = document.renamed_clip_name(*id, name)?;
            if before == after {
                return Err("动画名称没有改变".into());
            }
            return Ok(Edit::RenameClip { clip, id: *id, before, after });
        }
        Command::DuplicateClip { id } => {
            let snapshot = document.duplicate_clip(clip_position(*id)?)?;
            return Ok(Edit::ClipSlot { position: document.clips.len(), snapshot, insert_forward: true });
        }
        Command::DeleteClip { id } => {
            let position = clip_position(*id)?;
            let snapshot = document.snapshot_clip(position)?;
            return Ok(Edit::ClipSlot { position, snapshot, insert_forward: false });
        }
        Command::TrimClip { id, start, end } => {
            let snapshot = document.trim_clip(clip_position(*id)?, *start, *end)?;
            return Ok(Edit::ClipSlot { position: document.clips.len(), snapshot, insert_forward: true });
        }
        Command::SetClipEnd { id, duration } => {
            let clip = clip_position(*id)?;
            let original = &document.clips[clip];
            // 结束帧只写片段元数据，历史无需复制任何曲线。
            return Ok(Edit::Channels {
                clip,
                duration: Some(document.end_change(original, *duration)?),
                preserve_pose_bone: false,
                values: Default::default(),
                appended: Default::default(),
                first_appended: original.channels.len(),
            });
        }
        Command::ScaleClipDuration { id, .. } => clip_position(*id)?,
        Command::Pose { clip, time, draft } => return pose_edit(document, *clip, &[(*time, draft.clone())], &AtomicBool::new(false)),
        Command::LimitPose { clip, time, node } => {
            let source = document.clips.get(*clip).ok_or("动作已改变")?;
            if document.joint_limit(*node).is_none() { return Err("请先设置关节旋转限制".into()); }
            let mut value = document.nodes[*node].rest_transform();
            if let Some(track) = source.channels.iter().find(|c| c.node == *node && c.path == "rotation") {
                super::preview::sample_channel(&mut value, track, *time);
            }
            let mut draft = PoseDraft::default();
            draft.set(*node, value, PoseProperty::Rotation);
            return pose_edit(document, *clip, &[(*time, draft)], &AtomicBool::new(false));
        }
        Command::ApplyStoredPose { clip, time, pose } => {
            let draft = document.restore_pose(pose)?;
            return pose_edit(document, *clip, &[(*time, draft)], &AtomicBool::new(false));
        }
        Command::MirrorPose { clip, time, draft } => {
            let original = document.clips.get(*clip).ok_or("动作已改变")?;
            let mirrored = super::kinematics::mirror(document, original, *time, draft.as_ref())?;
            return pose_edit(document, *clip, &[(*time, mirrored)], &AtomicBool::new(false));
        }
        Command::LockFoot { clip, anchor, end, fps } => {
            let keys = super::kinematics::lock(document, *clip, anchor, *end, *fps)?;
            return pose_edit(document, *clip, &keys, &AtomicBool::new(false));
        }
        Command::Copy { clip, .. }
        | Command::KeyBatch { clip, .. }
        | Command::Move { clip, .. }
        | Command::Delete { clip, .. }
        | Command::Paste { clip, .. }
        | Command::InsertKeys { clip, .. } => *clip,
    };
    let original = document.clips.get(clip).ok_or("动作已改变")?;
    let duration = match &command {
        Command::ScaleClipDuration { duration, .. } => Some(document.duration_change(original, *duration)?),
        _ => None,
    };
    if let Command::Paste { source, clipboard, .. } = &command {
        if *source != clipboard.source {
            return Err("剪贴板只支持同一动画文件的动作，避免误写不同骨架".into());
        }
        // 同路径重导出也可能重新编号骨骼；后台入口独立拒绝旧命令，不能仅靠清空UI剪贴板。
        if !Arc::ptr_eq(&document.source_identity, &clipboard.source_identity) {
            return Err("动画来源已重新载入，请重新复制关键帧后再粘贴".into());
        }
        if clipboard.keys.iter().any(|(node, path, _)| {
            !original
                .channels
                .iter()
                .any(|c| c.node == *node && c.path == *path)
        }) {
            return Err("当前动作缺少剪贴板中的通道，粘贴已取消".into());
        }
    }
    let mut range = key_edit::TimeRange::default();
    if let Command::KeyBatch { selection, .. } = &command {
        for (row, channel) in original.channels.iter().enumerate() {
            if selection.0.iter().any(|&(i, _, _)| i == row) {
                range.include(row, selection, channel.keys.iter().map(|key| key.time));
            }
        }
    }
    let mut values = Vec::new();
    for (index, channel) in original.channels.iter().enumerate() {
        if let Command::InsertKeys { tracks, .. } = &command && !tracks.contains(&index) { continue; }
        if let Command::KeyBatch { selection, .. } = &command
            && !selection.0.iter().any(|&(i, _, _)| i == index) { continue; }
        // 剪贴板按源节点和属性寻址；返回选区始终使用目标动作的真实通道索引。
        let change = match &command {
            Command::Move { selection, delta, .. } => Some(Change::Move(selection, *delta)),
            Command::Delete { selection, .. } => Some(Change::Delete(selection)),
            Command::Paste { clipboard, at, .. } => {
                let Some((_, _, keys)) = clipboard.keys.iter()
                    .find(|(node, path, _)| *node == channel.node && *path == channel.path) else { continue; };
                Some(Change::Paste { keys, origin: clipboard.origin, at: *at })
            }
            _ => None,
        };
        if let Some(Change::Move(selection, _) | Change::Delete(selection)) = &change
            && !selection.0.iter().any(|&(row, _, _)| row == index) { continue; }
        let mut after = channel.clone();
        if let Some(change) = change {
            if !key_edit::apply(&mut after.keys, index, change, None, selected)? { continue; }
            // 跨片段粘贴时沿用目标插值，补齐来自普通曲线的空切线。
            if matches!(command, Command::Paste { .. }) && after.interpolation == "CUBICSPLINE" {
                after.set_interpolation("CUBICSPLINE")?;
            }
        }
        match &command {
            Command::KeyBatch { selection, tool, .. } => {
                after.edit_selected(*tool, range, index, selection, None, selected)?;
            }
            Command::ScaleClipDuration { .. } => {
                let change = duration.as_ref().expect("时长已核对");
                after.scale_times(change.before, change.after)?;
            }
            Command::InsertKeys { time, whole_pose, .. } => {
                // 空材质行从原始材质取值，已有曲线沿用原插值和切线。
                after.insert_key(*time, document.channel_value(channel, *time))?;
                if !whole_pose { selected.0.push((index, *time, *time)); }
            }
            _ => {}
        }
        if after.keys != channel.keys {
            after.validate()?;
            values.push((index, channel.keys.clone(), after.keys));
        }
    }
    let preserve_pose_bone = matches!(command, Command::InsertKeys { whole_pose: true, .. });
    if values.is_empty() && duration.is_none() {
        return Err("没有可修改的关键帧；请选择通道中的关键帧或改变姿势".into());
    }
    Ok(Edit::Channels {
        clip,
        duration,
        preserve_pose_bone,
        values: Arc::new(values),
        appended: Default::default(),
        first_appended: original.channels.len(),
    })
}

/// 普通姿势、镜像和锁脚都在后台一次核对整组同构姿势，合并已存在的通道并补齐缺轨。
/// 每条曲线只复制一次，全部关键帧采用一个 Edit，原插值、用户切线和精确秒值按共同规则保留。
fn pose_edit(document: &AnimationDocument, clip: usize, samples: &[(f32, PoseDraft)], cancel: &AtomicBool) -> Result<Edit, String> {
    let original = document.clips.get(clip).ok_or("动作已改变")?;
    let (_, draft) = samples.first().ok_or("没有要插入的姿势")?;
    if draft.iter().any(|(node, _)| !document.can_animate_node(node)) {
        return Err("目标骨骼的变换不可写入动画，整组姿势未插入".into());
    }
    let mut existing = HashSet::new();
    let mut values = Vec::new();

    for (index, channel) in original.channels.iter().enumerate() {
        let Some(property) = PoseProperty::from_path(&channel.path) else { continue; };
        if !draft.get(channel.node).is_some_and(|pose| pose.contains(property)) { continue; }
        existing.insert((channel.node, property));
        let mut after = channel.clone();
        insert_poses(document, &mut after, property, samples, PoseInput::Authored, cancel)?;
        if after.keys != channel.keys { values.push((index, channel.keys.clone(), after.keys)); }
    }
    let mut appended = new_pose_tracks(document, original, samples, &existing, PoseInput::Authored, cancel)?;
    document.prepare_material_channels(&original.channels, &mut appended);
    if values.is_empty() && appended.is_empty() {
        return Err("没有可修改的关键帧；请选择通道中的关键帧或改变姿势".into());
    }
    Ok(Edit::Channels { clip, duration: None, preserve_pose_bone: true, values: Arc::new(values),
        appended: appended.into(), first_appended: original.channels.len() })
}

/// 作者输入需要限位。求解器先限位再混合权重，写入已解姿势时必须保留混合结果。
#[derive(Clone, Copy)]
pub(super) enum PoseInput {
    Authored,
    Solved,
}

/// 手工插帧、镜像、锁脚和接触烘焙共用通道编号、四元数半球及采样器校验。
pub(super) fn new_pose_tracks(document: &AnimationDocument, original: &Clip, samples: &[(f32, PoseDraft)],
    existing: &HashSet<(usize,PoseProperty)>, input: PoseInput, cancel: &AtomicBool) -> Result<Vec<Channel>,String> {
    let (_,draft) = samples.first().ok_or("没有要插入的姿势")?;
    let new_tracks: Vec<_> = draft.iter().flat_map(|(node, pose)| {
        PoseProperty::ALL.into_iter().filter(move |&property| pose.contains(property)).map(move |property| (node, property))
    }).filter(|target| !existing.contains(target)).collect();
    let mut appended = document.create_pose_tracks(original, &new_tracks)?;
    for (channel, (_, property)) in appended.iter_mut().zip(new_tracks) { insert_poses(document, channel, property, samples, input, cancel)?; }
    Ok(appended)
}

fn insert_poses(document: &AnimationDocument, channel: &mut Channel, property: PoseProperty,
    samples: &[(f32, PoseDraft)], input: PoseInput, cancel: &AtomicBool) -> Result<(), String> {
    for (time, draft) in samples {
        check_bake_cancel(cancel)?;
        let mut transform = draft.get(channel.node).ok_or("动作中缺少目标关节")?.transform;
        if property == PoseProperty::Rotation && matches!(input, PoseInput::Authored) {
            transform.rotation = document.constrain_rotation(channel.node, transform.rotation);
        }
        channel.insert_key(*time, pose_key(channel, transform, property, *time))?;
    }
    channel.validate()
}

fn pose_key(channel: &Channel, transform: Transform, property: PoseProperty, time: f32) -> Vec<f32> {
    match property {
        PoseProperty::Translation => transform.translation.to_array().to_vec(),
        PoseProperty::Scale => transform.scale.to_array().to_vec(),
        PoseProperty::Rotation => {
            let value = transform.rotation.normalize();
            let reference = channel.sample(time);
            let reference = Quat::from_array(reference.as_slice().try_into().expect("旋转通道固定四维"));
            // 等价四元数也保持原取值的半球，避免三次样条在写键后反向绕行。
            (if value.dot(reference) < 0.0 { -value } else { value }).to_array().to_vec()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn curve_batch_keeps_common_anchor_across_tracks_and_roundtrips_as_one_history_entry() {
        use crate::data::tests::{TemporaryDirectory, test_document};
        let temp = TemporaryDirectory::new();
        let path = temp.0.join("批量变速.glb");
        std::fs::write(&path, test_document().encode().unwrap()).unwrap();
        let mut doc = AnimationDocument::load(&path).unwrap();
        doc.clips[0].channels[1].insert_key(1., vec![1.,2.,3.]).unwrap();
        let original = doc.clips[0].channels.clone();
        let mut selected = KeySelection::default();
        let edit = build_with_selection(&doc, Command::KeyBatch {
            clip: 0, selection: KeySelection(vec![(0, 0., 2.), (1, 1., 2.)]),
            tool: key_edit::KeyBatch::Scale(0.5),
        }, &mut selected, &mut None).unwrap();
        edit.apply(&mut doc, true).unwrap();
        assert!(selected.contains(0, 0.) && selected.contains(1, 0.5) && !selected.contains(1, 0.));
        let edited = doc.clips[0].channels.clone();
        assert_eq!(edited[1].keys.iter().map(|k| k.time).collect::<Vec<_>>(), [0., 0.5, 1.]);
        let mut saved = doc.save_rebased(&path).unwrap();
        assert_eq!(AnimationDocument::load(&path).unwrap().clips[0].channels, edited);
        edit.apply(&mut saved, false).unwrap();
        assert_eq!(saved.clips[0].channels, original);
        edit.apply(&mut saved, true).unwrap();
        assert_eq!(saved.clips[0].channels, edited);
    }

    #[test]
    fn clip_timing_commands_create_a_copy_and_resize_it_in_one_reversible_edit() {
        let mut doc = super::super::data::tests::test_document();
        let source = doc.clips[1].clone();
        let trim = build(&doc, Command::TrimClip { id: source.source_index, start: 0.5, end: 1.5 }).unwrap();
        trim.apply(&mut doc, true).unwrap();
        let copy = doc.clips[2].clone();
        assert_eq!((copy.name.as_str(), copy.duration()), ("待机-裁剪", 1.0));
        assert_eq!(copy.channels[0].keys[0].value, source.channels[0].sample(0.5));
        let scale = build(&doc, Command::ScaleClipDuration { id: copy.source_index, duration: 4.0 }).unwrap();
        scale.apply(&mut doc, true).unwrap();
        assert_eq!(doc.clips[2].duration(), 4.0);
        assert_eq!(doc.clips[2].channels[0].sample(2.0), source.channels[0].sample(1.0));
        assert_eq!(doc.clips[1].channels, source.channels);
        scale.apply(&mut doc, false).unwrap();
        assert_eq!(doc.clips[2].channels, copy.channels);
        trim.apply(&mut doc, false).unwrap();
        assert_eq!(doc.clips.len(), 2);
        trim.apply(&mut doc, true).unwrap();
        scale.apply(&mut doc, true).unwrap();
        assert_eq!((doc.clips[2].source_index, doc.clips[2].duration()), (copy.source_index, 4.0));

        let track = &mut doc.clips[2].channels[0];
        track.insert_key(1.0, track.sample(1.0)).unwrap();
        let before = doc.clips[2].clone();
        let error = build(&doc, Command::ScaleClipDuration { id: copy.source_index, duration: f32::from_bits(1) })
            .err().expect("不同关键帧被缩放到相同 FLOAT 时间时须放弃整笔修改");
        assert!(error.contains("严格递增"));
        assert_eq!(doc.clips[2].channels, before.channels);
    }

    #[test]
    fn clip_end_holds_the_last_pose_across_save_copy_scale_and_undo() {
        use crate::data::tests::{TemporaryDirectory, test_document};
        let temp = TemporaryDirectory::new();
        let path = temp.0.join("结束帧.glb");
        std::fs::write(&path, test_document().encode().unwrap()).unwrap();
        let mut doc = AnimationDocument::load(&path).unwrap();
        let original = doc.clips[1].channels.clone();
        assert!(build(&doc, Command::SetClipEnd { id: 1, duration: 1.0 }).is_err());
        let end = build(&doc, Command::SetClipEnd { id: 1, duration: 3.0 }).unwrap();
        end.apply(&mut doc, true).unwrap();
        assert_eq!(doc.clips[1].channels, original);

        // 未保存的新片段没有可复制的原 JSON，副本必须继承草稿中的时长。
        for command in [
            Command::CreateClip,
            Command::SetClipEnd { id: 2, duration: 4.0 },
            Command::DuplicateClip { id: 2 },
            Command::ScaleClipDuration { id: 3, duration: 8.0 },
        ] {
            build(&doc, command).unwrap().apply(&mut doc, true).unwrap();
        }
        let mut saved = doc.save_rebased(&path).unwrap();
        let reopened = AnimationDocument::load(&path).unwrap();
        for (index, duration, last) in [(1, 3.0, 2.0), (2, 4.0, 1.0), (3, 8.0, 2.0)] {
            assert_eq!(reopened.clip_duration(&reopened.clips[index]), duration);
            assert_eq!(reopened.clips[index].duration(), last);
        }
        assert_eq!(reopened.clips[1].channels, original);
        end.apply(&mut saved, false).unwrap();
        let mut restored = saved.save_rebased(&path).unwrap();
        assert!(AnimationDocument::load(&path).unwrap().clip_extra(1, "feathrise_duration").is_none());
        end.apply(&mut restored, true).unwrap();
        assert_eq!(restored.clip_duration(&restored.clips[1]), 3.0);
        assert_eq!(restored.clips[1].channels, original);
    }

    #[test]
    fn adjacent_keys_move_as_one_transaction_and_undo_restores_tangents() {
        let mut doc = super::super::data::tests::test_document();
        doc.clips[0].channels[0]
            .set_interpolation("CUBICSPLINE")
            .unwrap();
        let before = doc.clips[0].channels[0].keys.clone();
        let edit = build(
            &doc,
            Command::Move {
                clip: 0,
                selection: KeySelection(vec![(0, 0.0, 100.0)]),
                delta: 2.0,
            },
        )
        .unwrap();
        edit.apply(&mut doc, true).unwrap();
        for (a, b) in before.iter().zip(&doc.clips[0].channels[0].keys) {
            assert_eq!(a.time + 2.0, b.time);
            assert_eq!(a.in_tangent, b.in_tangent);
        }
        edit.apply(&mut doc, false).unwrap();
        assert_eq!(doc.clips[0].channels[0].keys, before);
    }

    #[test]
    fn move_and_paste_restore_only_the_keys_actually_changed_and_original_tangents_on_undo() {
        let mut doc = super::super::data::tests::test_document();
        let channel = &mut doc.clips[0].channels[0];
        channel.insert_key(1.0, vec![1.0; 3]).unwrap();
        channel.set_interpolation("CUBICSPLINE").unwrap();
        channel.keys[0].out_tangent[0] = 4.0;
        let before = channel.keys.clone();
        let selection = KeySelection(vec![(0, 0.0, 1.0)]);
        let source = PathBuf::from("a.glb");
        let clipboard = copy(&doc, 0, &selection, source.clone()).unwrap();
        for command in [
            Command::Move { clip: 0, selection, delta: 1.5 },
            Command::Paste { clip: 0, source, clipboard, at: 1.5 },
        ] {
            let mut updated = KeySelection::default();
            let edit = build_with_selection(&doc, command, &mut updated, &mut None).unwrap();
            assert_eq!(updated, KeySelection(vec![(0, 1.5, 1.5), (0, 2.5, 2.5)]));
            edit.apply(&mut doc, true).unwrap();
            let keys = &doc.clips[0].channels[0].keys;
            assert_eq!(keys.iter().find(|k| k.time == 1.5).unwrap().out_tangent[0], 4.0);
            assert_eq!(keys.iter().find(|k| k.time == 2.0).unwrap(), &before[2]);
            edit.apply(&mut doc, false).unwrap();
            assert_eq!(doc.clips[0].channels[0].keys, before);
        }
    }

    #[test]
    fn copy_into_reordered_cubic_track_preserves_nearby_times_and_rejects_true_overlap() {
        let mut doc = super::super::data::tests::test_document();
        let source = PathBuf::from("a.glb");
        let clipboard = copy(&doc, 1, &KeySelection::single(0, 0.0), source.clone()).unwrap();
        doc.clips[0].channels.swap(0, 1);
        doc.clips[0].channels[1].set_interpolation("CUBICSPLINE").unwrap();
        let at = 0.000_000_5;
        let paste = || Command::Paste { clip: 0, source: source.clone(), clipboard: clipboard.clone(), at };
        let mut updated = KeySelection::default();
        let edit = build_with_selection(&doc, paste(), &mut updated, &mut None).unwrap();
        assert_eq!(updated, KeySelection::single(1, at));
        edit.apply(&mut doc, true).unwrap();
        let keys = &doc.clips[0].channels[1].keys;
        assert_eq!((keys[0].time, keys[1].time), (0.0, at));
        assert_eq!(keys[1].in_tangent, [0.0; 3]);
        assert!(build(&doc, paste()).is_err());
        assert!(build(&doc, Command::Move { clip: 0, selection: KeySelection(vec![(1, 0.0, at)]), delta: 100.0 }).is_err());
        let moved = build(&doc, Command::Move { clip: 0, selection: updated, delta: -at / 2.0 }).unwrap();
        moved.apply(&mut doc, true).unwrap();
        assert_eq!(doc.clips[0].channels[1].keys[1].time, at / 2.0);
    }

    #[test]
    fn move_collision_and_negative_time_preserve_document() {
        let doc = super::super::data::tests::test_document();
        let keys = &doc.clips[0].channels[0].keys;
        assert!(
            build(
                &doc,
                Command::Move {
                    clip: 0,
                    selection: KeySelection::single(0, keys[0].time),
                    delta: keys[1].time - keys[0].time
                }
            )
            .is_err()
        );
        assert!(
            build(
                &doc,
                Command::Move {
                    clip: 0,
                    selection: KeySelection::single(0, 0.0),
                    delta: -1.0
                }
            )
            .is_err()
        );
    }
    #[test]
    fn reloaded_source_rejects_clipboard_when_node_indices_now_name_other_bones() {
        let original = super::super::data::tests::clipboard_document(false);
        let clipboard = copy(
            &original,
            0,
            &KeySelection::single(0, 0.0),
            PathBuf::from("a.glb"),
        )
        .unwrap();
        let reloaded = super::super::data::tests::clipboard_document(true);
        let wrong_target = reloaded.clips[0]
            .channels
            .iter()
            .find(|channel| channel.node == 0 && channel.path == "translation")
            .unwrap();
        assert_ne!(wrong_target.node_name, original.clips[0].channels[0].node_name);
        let error = build(
            &reloaded,
            Command::Paste {
                clip: 0,
                at: 5.0,
                source: PathBuf::from("a.glb"),
                clipboard,
            },
        )
        .err()
        .expect("同路径但节点已重排，后台必须拒绝旧剪贴板");
        assert!(error.contains("重新复制"));
    }

    #[test]
    fn clipboard_remains_valid_after_an_edit_and_pastes_into_another_clip() {
        let original = super::super::data::tests::test_document();
        let clipboard = copy(
            &original,
            0,
            &KeySelection::single(0, 0.0),
            PathBuf::from("a.glb"),
        )
        .unwrap();
        let copied_value = original.clips[0].channels[0].keys[0].value.clone();
        let mut draft = original.clone();
        draft.clips[0].channels[0].keys[0].value[0] = 19.0;
        let before = draft.clips[1].channels[0].clone();
        let edit = build(
            &draft,
            Command::Paste {
                clip: 1,
                at: 5.0,
                source: PathBuf::from("a.glb"),
                clipboard,
            },
        )
        .expect("普通编辑不改变骨骼身份，同源跨动作复制应继续有效");
        edit.apply(&mut draft, true).unwrap();
        let key = draft.clips[1].channels[0].keys.last().unwrap();
        assert_eq!(key.time, 5.0);
        assert_eq!(key.value, copied_value);
        assert_eq!(draft.clips[0].channels[0].keys[0].value[0], 19.0);
        edit.apply(&mut draft, false).unwrap();
        assert_eq!(draft.clips[1].channels[0], before);
    }

    #[test]
    fn pose_updates_the_exact_key_without_overwriting_a_nearby_time() {
        use super::super::types::PoseDraft;
        let mut doc = super::super::data::tests::test_document();
        let near_end = 0.000_000_5;
        let channel = &mut doc.clips[0].channels[0];
        let node = channel.node;
        channel.insert_key(near_end, vec![2.0, 3.0, 4.0]).unwrap();
        let original = channel.clone();
        let mut draft = PoseDraft::default();
        draft.set(node, Transform::from_xyz(5.0, 6.0, 7.0), PoseProperty::Translation);
        let edit = build(
            &doc,
            Command::Pose {
                clip: 0,
                time: near_end,
                draft,
            },
        ).unwrap();

        edit.apply(&mut doc, true).unwrap();
        let channel = &doc.clips[0].channels[0];
        assert_eq!(channel.keys.len(), original.keys.len());
        assert_eq!(channel.keys[0], original.keys[0]);
        assert_eq!(channel.keys[1].time, near_end);
        assert_eq!(channel.keys[1].value, vec![5.0, 6.0, 7.0]);
        assert_eq!(channel.keys[2], original.keys[2]);
        edit.apply(&mut doc, false).unwrap();
        assert_eq!(doc.clips[0].channels[0], original);
    }

    #[test]
    fn clipboard_offsets_and_pose_upsert_preserve_untouched_keys() {
        use super::super::types::PoseDraft;
        let mut doc = super::super::data::tests::test_document();
        let clip = copy(
            &doc,
            0,
            &KeySelection::single(0, 0.0),
            PathBuf::from("a.glb"),
        )
        .unwrap();
        let edit = build(
            &doc,
            Command::Paste {
                clip: 0,
                at: 5.0,
                source: PathBuf::from("a.glb"),
                clipboard: clip.clone(),
            },
        )
        .unwrap();
        edit.apply(&mut doc, true).unwrap();
        assert_eq!(doc.clips[0].channels[0].keys.last().unwrap().time, 5.0);
        assert!(
            build(
                &doc,
                Command::Paste {
                    clip: 0,
                    at: 6.0,
                    source: PathBuf::from("other.glb"),
                    clipboard: clip
                }
            )
            .is_err()
        );
        let node = doc.clips[0].channels[0].node;
        let len = doc.clips[0].channels[0].keys.len();
        let mut draft = PoseDraft::default();
        draft.set(node, Transform::from_xyz(3., 4., 5.), PoseProperty::Translation);
        let edit = build(
            &doc,
            Command::Pose {
                clip: 0,
                time: 0.0,
                draft,
            },
        )
        .unwrap();
        edit.apply(&mut doc, true).unwrap();
        assert_eq!(doc.clips[0].channels[0].keys.len(), len);
        assert_eq!(doc.clips[0].channels[0].keys[0].value, vec![3., 4., 5.]);
    }
}
