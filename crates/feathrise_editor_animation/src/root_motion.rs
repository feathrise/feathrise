//! 根运动从原始姿势提取。试播、轨迹及确认写入共用同一批目标曲线和作者事务。

#[cfg(test)]
mod history_tests;
mod sampling;
pub(super) mod slot;
#[cfg(test)]
mod slot_tests;
#[cfg(test)]
mod tests;

use crate::{
    composition,
    data::{AnimationDocument, Clip, ClipSnapshot, Keyframe, check_bake_cancel},
    resources::Edit,
    retarget,
    types::PoseProperty,
};
use bevy::prelude::*;
use feathrise_editor_animation_model::retarget::sdk::{Mapping, rotation_of};
use feathrise_editor_animation_model::retarget::contact::ContactRequest;
use sampling::{ChainTracks, Extraction};
use std::sync::{Arc, atomic::AtomicBool};

pub(super) use crate::types::RootMotionClips as PreparedMotion;

#[cfg(test)]
pub(super) fn prepare(source: &AnimationDocument, target: &AnimationDocument, position: usize, fps: f32,
    cancel: &AtomicBool) -> Result<PreparedMotion, String> {
    prepare_trial(source, target, position, fps, None, cancel)
}

/// 根运动和接触校正同时复用映射、约束烘焙与采样时钟。
pub(crate) fn prepare_trial(
    source: &AnimationDocument,
    target: &AnimationDocument,
    position: usize,
    fps: f32,
    request: Option<&ContactRequest>,
    cancel: &AtomicBool,
) -> Result<PreparedMotion, String> {
    check_bake_cancel(cancel)?;
    if !target.can_create_clip() {
        return Err("请打开可写入新动作的角色 GLB".into());
    }
    let original = source.clips.get(position).ok_or("根运动来源片段已改变")?;
    source.selected_clip(original.source_index)?;
    let duration = source.clip_duration(original);
    let same_file = std::ptr::eq(source, target);
    // 跨文件沿用作者确认的映射。同一文档按自身骨架提取，不套用同名来源的跨文件方案。
    let plan = if same_file {
        retarget::Plan::prepare(source, target, false)
    } else {
        retarget::Plan::read(source, target)
    }?;
    let mapping = plan.mapping()?;
    let axes = mapping.motion_axes()?;
    // 已烘焙片段和普通姿势直接取样。控制骨的积分仍由统一约束烘焙器按原时间轴完成。
    let baked = if !source.rig_is_baked(position) && has_constraints(source) {
        Some(source.bake_rig(position, fps, cancel)?.clip)
    } else {
        None
    };
    let clip = baked.as_deref().unwrap_or(original);
    let extraction = sampling::extract(clip, duration, &mapping, fps, same_file, request.is_none(), cancel)?;
    // 只有实际提取了根轨才豁免旋转贡献。静置根的剑招仍须通过 P14 的片段覆盖检查，
    // 否则仅有形态键的片段也会从静置姿势产生握剑动作。
    let extracted = extraction.has_root_track.then_some(&axes.source);
    let base = if same_file {
        if extracted.is_none() {
            clip.check_rotation_coverage(&mapping)?;
        }
        // 同源按节点身份保留辅助骨、形态键与材质轨，不能丢给只传旋转的跨骨架通道筛选。
        let mut copy = clip.clone();
        copy.source_index = target.new_imported_clip(&original.name).source_index;
        copy
    } else {
        composition::adapted_clip(target, clip, duration, &mapping, extracted, || {
            check_bake_cancel(cancel)
        })?
    };
    let anchor = if same_file {
        extraction.origin
    } else {
        mapping.target.world()[axes.target.hips].w_axis.truncate()
    };
    let (mut moving, mut in_place) = bake(
        target,
        &mapping,
        base,
        &extraction,
        anchor,
        same_file,
        cancel,
    )?;
    moving.name = format!("{}-根运动", original.name);
    in_place.name = format!("{}-原地", original.name);
    check_bake_cancel(cancel)?;
    let mut prepared = PreparedMotion {
        comparison: None,
        moving: Arc::new(moving),
        in_place: Arc::new(in_place),
        target_node: axes.target.hips,
        anchor,
        baked: has_constraints(target) || same_file && source.rig_is_baked(position),
        samples: extraction.samples.into(),
    };
    if let Some(request) = request {
        let input = crate::kinematics::contact::Input {
            source, target, position, plan: &plan, mapping: &mapping, request, cancel,
        };
        let comparison = input.compare(&mut prepared, baked)?;
        prepared.comparison = Some(Arc::new(comparison));
        check_bake_cancel(cancel)?;
    }
    Ok(prepared)
}

fn has_constraints(doc: &AnimationDocument) -> bool {
    doc.rig()
        .constraints
        .iter()
        .any(|c| c.enabled && c.weight > 0.)
}

/// 写在目标链最外侧的实际动画节点上。其上方只有静置变换，下方的辅助骨曲线原样保留。
/// 以髋为运动锚点，即使动画写在偏心的包装根上，应用轨迹也能还原整副姿势。
fn bake(
    target: &AnimationDocument,
    mapping: &Mapping,
    base: Clip,
    extraction: &Extraction,
    anchor: Vec3,
    same_file: bool,
    cancel: &AtomicBool,
) -> Result<(Clip, Clip), String> {
    let axes = mapping.motion_axes()?;
    let chain = &axes.target;
    let tracks = ChainTracks::new(&base, chain, mapping.target.local())?;
    let node = tracks.first_animated(chain);
    if !target.can_animate_node(node) {
        return Err(format!(
            "根运动目标「{}」使用只读矩阵",
            target.nodes[node].name
        ));
    }
    let parent = target.nodes[node]
        .parent
        .map_or(Mat4::IDENTITY, |i| mapping.target.world()[i]);
    let parent_rotation = rotation_of(parent)?;
    let inverse = parent.inverse();
    let rest_offset = mapping
        .pair(axes.source.hips)
        .ok_or("髋部映射已失效")?
        .after;
    let mut moving = RootKeys::default();
    let mut in_place = RootKeys::default();
    for (sample, &source_rotation) in extraction.samples.iter().zip(&extraction.rotations) {
        check_bake_cancel(cancel)?;
        let time = sample.time;
        let driver = tracks.local(node, time);
        let hips = tracks.model_from_driver(chain, node, time)?;
        let hip_rotation = rotation_of(hips)?;
        // 已适配的髋可能已经含部分转向。只把完整来源朝向与当前姿势的差值施给写入节点。
        let correction = if same_file {
            Quat::IDENTITY
        } else {
            (axes.facing * source_rotation * rest_offset * hip_rotation.inverse()).normalize()
        };
        let arm = -hips.w_axis.truncate();
        let rotation = parent_rotation * driver.rotation;
        let local = |turn: Quat, point: Vec3| {
            let position = inverse.transform_point3(point + turn * arm);
            let rotation = (parent_rotation.inverse() * turn * rotation).normalize();
            (position, rotation)
        };
        if !same_file {
            moving.push(time, local(correction, anchor + sample.translation));
        }
        let remove_yaw = Quat::from_rotation_y(-sample.yaw);
        in_place.push(time, local(remove_yaw * correction, anchor));
    }
    let mut original = base;
    let mut stationary = original.clone();
    in_place.apply(&mut stationary, target, node)?;
    if same_file {
        // 带运动的同源副本保留原插值，包括样条切线。显式结束时间由标准轨道承载。
        let end = extraction.samples.last().ok_or("根运动缺少结束帧")?.time;
        if original.duration() < end {
            // 纯上身剑招允许静置根。沿用已有的非空变换轨承载片尾停顿，保留停顿内的事件。
            let track = original.channels.iter_mut()
                .filter(|c| !c.keys.is_empty() && PoseProperty::from_path(&c.path).is_some())
                .min_by_key(|c| c.node != node)
                .ok_or("缺少承载片尾停顿的变换轨道")?;
            track.hold_until(end);
        }
    } else {
        moving.apply(&mut original, target, node)?;
    }
    Ok((original, stationary))
}

#[derive(Default)]
struct RootKeys {
    positions: Vec<Keyframe>,
    rotations: Vec<Keyframe>,
}

impl RootKeys {
    fn push(&mut self, time: f32, (translation, mut rotation): (Vec3, Quat)) {
        // 相邻键使用同半球表示，避免序列化后在 ±π 处按另一个方向插值。
        if self
            .rotations
            .last()
            .is_some_and(|k| rotation.dot(Quat::from_slice(&k.value)) < 0.)
        {
            rotation = -rotation;
        }
        let key = |value| Keyframe {
            time,
            value,
            in_tangent: vec![],
            out_tangent: vec![],
        };
        self.positions.push(key(translation.to_array().into()));
        self.rotations.push(key(rotation.to_array().into()));
    }

    fn apply(self, clip: &mut Clip, target: &AnimationDocument, node: usize) -> Result<(), String> {
        for (property, keys) in [
            (PoseProperty::Translation, self.positions),
            (PoseProperty::Rotation, self.rotations),
        ] {
            let index = clip
                .channels
                .iter()
                .position(|c| c.node == node && c.path == property.path());
            let index = if let Some(index) = index {
                index
            } else {
                // 沿用新增姿势轨的编号规则；材质行没有 glTF 通道序号。
                let tracks = target.create_pose_tracks(clip, &[(node, property)])?;
                clip.channels.extend(tracks);
                clip.channels.len() - 1
            };
            let track = &mut clip.channels[index];
            track.interpolation = "LINEAR".into();
            track.keys = keys;
            track.validate()?;
        }
        Ok(())
    }
}

/// 确认时只提交正在试播的版本，沿用已有命名、稀疏片段编号和撤销记录。
pub(super) fn append(
    prepared: &PreparedMotion,
    target: &AnimationDocument,
    moving: bool,
) -> Result<Edit, String> {
    let selected = prepared.trial_clip(moving);
    if !target.can_create_clip()
        || target.new_imported_clip("").source_index != selected.source_index
    {
        return Err("根运动目标已改变，请重新试播".into());
    }
    let edit = composition::append_clips(target, vec![(**selected).clone()], true);
    if !prepared.baked {
        return Ok(edit);
    }
    // AppendClips 只携带标准曲线。带约束的文件需要原 ClipSlot 的烘焙标记，防止重开再次求解。
    let Edit::AppendClips {
        position, clips, ..
    } = edit
    else {
        unreachable!()
    };
    let snapshot = ClipSnapshot::generated(Arc::new(clips[0].clone())).mark_baked()?;
    Ok(Edit::ClipSlot {
        position,
        snapshot,
        insert_forward: true,
    })
}
