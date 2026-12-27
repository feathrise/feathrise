//! 与预览共用 TRS 采样和约束求解器。只替换受驱动属性，原动作和其他轨道保留原插值、切线及扩展。
use super::{AnimationDocument, BAKED};
use crate::{
    data::{Clip, ClipSnapshot, Keyframe, sampled_local, types::RetainedClip},
    rig::{self, RigState},
    types::PoseProperty,
};
use bevy::prelude::Quat;
use serde_json::json;
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};

impl AnimationDocument {
    /// 仅由后台任务调用。与片段复制、裁剪共用 ClipSlot 历史，准备完成后整体插入。
    pub fn bake_rig(&self, position: usize, fps: f32, cancel: &AtomicBool) -> Result<ClipSnapshot, String> {
        if self.read_only { return Err("仅可在可写 GLB 中烘焙骨骼约束".into()); }
        let clip = self.clips.get(position).ok_or("动画片段已改变")?;
        if self.rig_is_baked(position) { return Err("当前片段已经烘焙，请选择原动作".into()); }
        self.check_complete_channels(clip)?;
        let constraints = &self.rig().constraints;
        let colliders = &self.rig().colliders;
        let targets = rig::channels_with_colliders(&self.nodes, constraints, colliders)?;
        if targets.is_empty() { return Err("没有已启用且权重大于零的约束".into()); }
        if targets.iter().any(|(node, _)| !self.can_animate_node(*node)) {
            return Err("受驱动的节点含只读矩阵，无法写入标准变换键".into());
        }

        // 额外时间点会改变弹簧积分步长。无关物体的关键帧不能影响角色运动。
        let required = rig::dependencies_with_colliders(&self.nodes, constraints, colliders, None)?;
        let times = clip.bake_times(0., self.clip_duration(clip), f64::from(fps), |i| required.contains(&i), cancel)?;
        let mut copy = self.copy_clip(position, "-烘焙")?;
        let dest = Arc::make_mut(&mut copy.clip);
        let missing: Vec<_> = targets.iter().copied().filter(|&(node, property)|
            !dest.channels.iter().any(|c| c.node == node && c.path == property.path())).collect();
        dest.channels.extend(self.create_pose_tracks(dest, &missing)?);
        let mut tracks = Vec::with_capacity(targets.len());
        for (node, property) in targets {
            let index = dest.channels.iter().position(|c| c.node == node && c.path == property.path())
                .ok_or("烘焙目标缺少变换轨道")?;
            let channel = &mut dest.channels[index];
            channel.interpolation = "LINEAR".into();
            channel.keys.clear();
            channel.keys.try_reserve_exact(times.len()).map_err(|_| "可用内存不足，无法准备烘焙关键帧")?;
            tracks.push((node, property, index));
        }

        let mut state = RigState::default();
        let mut previous = 0.;
        for time in times {
            check_cancel(cancel)?;
            let mut local = sampled_local(&self.nodes, &clip.channels, time);
            rig::solve(self, constraints, &mut local, &mut state, time - previous)?;
            previous = time;
            for &(node, property, index) in &tracks {
                let keys = &mut dest.channels[index].keys;
                let pose = local[node];
                let value = match property {
                    PoseProperty::Translation => pose.translation.to_array().to_vec(),
                    PoseProperty::Scale => pose.scale.to_array().to_vec(),
                    PoseProperty::Rotation => {
                        let mut q = pose.rotation.normalize();
                        // 同一旋转可由相反的四元数表示。保持相邻键同半球，避免外部播放器绕远。
                        if keys.last().is_some_and(|prev| q.dot(Quat::from_slice(&prev.value)) < 0.) { q = -q; }
                        q.to_array().to_vec()
                    }
                };
                keys.push(Keyframe {time, value, in_tangent: Vec::new(), out_tangent: Vec::new()});
            }
        }
        for (_, _, index) in tracks { dest.channels[index].validate()?; }
        copy.mark_baked()
    }
}

impl ClipSnapshot {
    /// 约束和分层组合都输出标准轨道，预览和重开时不能再次解算文件级约束。
    pub(super) fn mark_baked(mut self) -> Result<Self, String> {
        let dest = &self.clip;
        // 还未保存的新动作没有源 JSON。用空通道基线，让现有写入器追加全部标准轨道。
        let retained = self.retained.get_or_insert_with(|| Arc::new(RetainedClip {
            original: Clip {source_index: dest.source_index, name: dest.name.clone(), channels: Vec::new(), events: Default::default()},
            animation: json!({"name": dest.name, "channels":[], "samplers":[]}),
        }));
        let raw = &mut Arc::make_mut(retained).animation;
        if raw.get("extras").is_some_and(|v| !v.is_object()) {
            return Err("动作 extras 不是对象，无法保留原数据并记录烘焙状态".into());
        }
        raw["extras"][BAKED] = json!(true);
        Ok(self)
    }
}

pub fn check_cancel(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) { Err("已取消动作烘焙".into()) } else { Ok(()) }
}

impl Clip {
    /// 约束烘焙和区间锁脚共用精确端点、整帧及相关 TRS 原键，避免截断帧间停顿。
    pub fn bake_times(&self, start: f32, end: f32, fps: f64, include: impl Fn(usize) -> bool,
        cancel: &AtomicBool) -> Result<Vec<f32>, String> {
        check_cancel(cancel)?;
        if !fps.is_finite() || fps <= 0. { return Err("烘焙帧率必须是有限正数".into()); }
        if !start.is_finite() || !end.is_finite() || start < 0. || start > end {
            return Err("烘焙的起止时间无效".into());
        }
        let first = (f64::from(start) * fps).ceil();
        let last = (f64::from(end) * fps).floor();
        if last - first >= f64::from(u32::MAX) || last >= usize::MAX as f64 {
            return Err("烘焙采样数超出 glTF 访问器范围".into());
        }
        let mut times = vec![start, end];
        times.try_reserve_exact((last as usize).saturating_sub(first as usize).saturating_add(1))
            .map_err(|_| "可用内存不足，无法准备烘焙时间轴")?;
        for frame in first as usize..=last as usize {
            check_cancel(cancel)?;
            times.push((frame as f64 / fps) as f32);
        }
        for channel in self.standard_channels() {
            if include(channel.node) && PoseProperty::from_path(&channel.path).is_some() {
                times.extend(channel.keys.iter().map(|k| k.time).filter(|&t| t > start && t < end));
            }
        }
        times.sort_unstable_by(f32::total_cmp);
        times.dedup();
        Ok(times)
    }
}
