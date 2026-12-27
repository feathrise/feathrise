//! 在保留目标平移和舍弃外层旋转前，沿 P14 记录的真实父链采集来源模型空间的运动。

use crate::{
    data::{Channel, Clip, check_bake_cancel, sample_channel},
    types::{PoseProperty, RootMotionSample},
};
use bevy::prelude::*;
use feathrise_editor_animation_model::{
    gizmo::angle_between_on_axis,
    retarget::sdk::{Mapping, RootChain, rotation_of},
};
use std::{collections::HashMap, sync::atomic::AtomicBool};

/// 原地和移动版本共用一条时间轴，暂存未经旋转轨筛选的髋朝向，写回后即可释放。
pub(super) struct Extraction {
    pub has_root_track: bool,
    pub origin: Vec3,
    pub samples: Vec<RootMotionSample>,
    pub rotations: Vec<Quat>,
}

/// 每份片段只索引一次根到髋的变换轨。插值用作者文档，父子顺序只由映射快照提供。
pub(super) struct ChainTracks<'a> {
    tracks: HashMap<usize, Vec<&'a Channel>>,
    rest: &'a [Transform],
}

impl<'a> ChainTracks<'a> {
    pub fn new(clip: &'a Clip, chain: &RootChain, rest: &'a [Transform]) -> Result<Self, String> {
        let mut tracks: HashMap<_, Vec<&Channel>> =
            chain.chain.iter().map(|&i| (i, Vec::new())).collect();
        for channel in &clip.channels {
            let Some(slot) = tracks.get_mut(&channel.node) else {
                continue;
            };
            if PoseProperty::from_path(&channel.path).is_some() {
                if slot.iter().any(|other| other.path == channel.path) {
                    return Err(format!(
                        "根运动节点「{}」有重复的 {} 轨道",
                        channel.node_name, channel.path
                    ));
                }
                channel.validate()?;
                slot.push(channel);
            }
        }
        Ok(Self { tracks, rest })
    }

    pub fn local(&self, node: usize, time: f32) -> Transform {
        let mut local = self.rest[node];
        for channel in &self.tracks[&node] {
            sample_channel(&mut local, channel, time);
        }
        local
    }

    pub fn first_animated(&self, chain: &RootChain) -> usize {
        chain
            .chain
            .iter()
            .copied()
            .find(|i| !self.tracks[i].is_empty())
            .unwrap_or(chain.hips)
    }

    /// 保留各层旋转和缩放，把写入节点移到原点。取样和写键都直接使用到髋的偏移，
    /// 避免在长距离运动中相减两个大坐标而丢失厘米级的局部变化。
    pub fn model_from_driver(
        &self,
        chain: &RootChain,
        driver: usize,
        time: f32,
    ) -> Result<Mat4, String> {
        let mut below_driver = false;
        chain.model_at(|i| {
            let mut local = self.local(i, time);
            if !below_driver {
                local.translation = Vec3::ZERO;
                below_driver = i == driver;
            }
            local
        })
    }
}

pub(super) fn extract(
    clip: &Clip,
    duration: f32,
    mapping: &Mapping,
    fps: f32,
    same_file: bool,
    require_root_track: bool,
    cancel: &AtomicBool,
) -> Result<Extraction, String> {
    let axes = mapping.motion_axes()?;
    let chain = &axes.source;
    let tracks = ChainTracks::new(clip, chain, mapping.source.local())?;
    let channels = || tracks.tracks.values().flatten().copied();
    // 纯上身剑招可用静置根，显式提取根运动仍要求根链自身有键。
    let has_root_track = channels()
        .any(|c| !c.keys.is_empty() && matches!(c.path.as_str(), "translation" | "rotation"));
    if require_root_track && !has_root_track {
        return Err("当前动作的根到髋骨链上没有位移或旋转关键帧".into());
    }
    let mut times = clip.bake_times(
        0.,
        duration,
        f64::from(fps),
        |i| tracks.tracks.contains_key(&i),
        cancel,
    )?;
    let count = times.len();
    for channel in channels().filter(|c| c.interpolation == "STEP") {
        // 输出是线性曲线。保留跳变前的相邻浮点秒值，避免阶梯轨提前移动或转向。
        times.extend(
            channel
                .keys
                .iter()
                .skip(1)
                .filter(|k| k.time > 0. && k.time <= duration)
                .map(|key| key.time.next_down()),
        );
    }
    if times.len() != count {
        times.sort_unstable_by(f32::total_cmp);
        times.dedup();
    }
    // 骨架的局部 +Z 未必是角色正前方。先把静置前向换到髋局部，再随各帧的实际祖先转动。
    let forward = rotation_of(mapping.source.world()[chain.hips])?.inverse() * chain.rest_forward;
    // 单条线性轨恰好转半圈时，两种方向的终点矩阵相同，必须从真实插值读取中点。
    // 多层合转或单条三次旋转还可能超过半圈。
    let turns: Vec<_> = channels()
        .filter(|c| c.path == "rotation" && c.interpolation != "STEP")
        .collect();
    if !turns.is_empty() {
        let driver = tracks.first_animated(chain);
        let probe = |time| -> Result<_, String> {
            let model = tracks.model_from_driver(chain, driver, time)?;
            Ok((rotation_of(model)? * forward, -model.w_axis.truncate()))
        };
        let mut split = Vec::new();
        let mut pending = Vec::new();
        for pair in times.windows(2) {
            pending.push((pair[0], pair[1]));
            while let Some((a, b)) = pending.pop() {
                check_bake_cancel(cancel)?;
                let mid = a.midpoint(b);
                if mid <= a || mid >= b {
                    continue;
                }
                let mut angle = 0.;
                let mut reversal = false;
                for track in &turns {
                    let (travel, back) = turn_distance(track, a, mid, b);
                    angle += travel;
                    reversal |= back;
                }
                // 即使总转角不足半圈，也不能把同一帧内已经测到的往返烘焙成静止。
                if reversal {
                    split.extend([a.midpoint(mid), mid, mid.midpoint(b)]);
                }
                if angle >= std::f32::consts::PI
                    || ((turns.len() > 1 || driver != chain.hips)
                        && needs_chain_split(a, mid, b, axes.scale_ratio, same_file, probe)?)
                {
                    split.push(mid);
                    pending.extend([(a, mid), (mid, b)]);
                }
            }
        }
        if !split.is_empty() {
            times.extend(split);
            times.sort_unstable_by(f32::total_cmp);
            times.dedup();
        }
    }
    let mut first = None;
    let mut previous = None;
    let mut yaw = 0.;
    let mut samples = Vec::with_capacity(times.len());
    let mut rotations = Vec::with_capacity(times.len());
    for time in times {
        check_bake_cancel(cancel)?;
        let model = chain.model_at(|i| tracks.local(i, time))?;
        let rotation = rotation_of(model)?;
        let heading = rotation * forward;
        let position = model.w_axis.truncate();
        let origin = *first.get_or_insert(position);
        // 累加相邻投影的有向角。直接相减两个 atan2 结果会在 ±π 处跳整圈。
        yaw += angle_between_on_axis(Vec3::Y, previous.unwrap_or(heading), heading)
            .ok_or_else(|| format!("髋部在 {time:.4} 秒的前向垂直，无法确定水平朝向"))?;
        previous = Some(heading);
        // model_at 已计入源单位。模型空间的实际身材比和两角色的朝向差只作用一次。
        let translation = axes.facing * (position - origin) * axes.scale_ratio;
        if !translation.is_finite() || !yaw.is_finite() {
            return Err(format!("根运动在 {time:.4} 秒超出可表示范围"));
        }
        samples.push(RootMotionSample {
            time,
            translation,
            yaw,
        });
        rotations.push(rotation);
    }
    Ok(Extraction {
        has_root_track,
        origin: first.ok_or("根运动缺少首帧")?,
        samples,
        rotations,
    })
}

/// 各局部轨都单向时，父子转速不同仍可能在帧内折返。偏心包装层绕髋转动时，
/// 原地补偿也走圆弧。按实际合成姿势核对适配容差 0.1° 和髋锚点容差 0.2 毫米。
fn needs_chain_split(
    a: f32,
    mid: f32,
    b: f32,
    scale: f32,
    same_file: bool,
    probe: impl Fn(f32) -> Result<(Vec3, Vec3), String>,
) -> Result<bool, String> {
    let (start, from) = probe(a)?;
    let relative = |time| {
        let (heading, offset) = probe(time)?;
        let yaw = angle_between_on_axis(Vec3::Y, start, heading)
            .ok_or_else(|| format!("髋部在 {time:.4} 秒的前向垂直，无法确定水平朝向"))?;
        Ok::<_, String>((yaw, offset))
    };
    let (turn, to) = relative(b)?;
    // 大比例模型不能要求小于浮点分辨率的误差，否则舍入噪声会触发无效细分。
    let extent = from.abs().max(to.abs()).max_element();
    let tolerance = (2e-4 / scale).max(8. * f32::EPSILON * extent);
    // 跨角色只保留来源的髋轨迹。同源还要抵消原包装层转动，分别核对两条弧。
    let fixed_end = Quat::from_rotation_y(-turn) * to;
    for time in [a.midpoint(mid), mid, mid.midpoint(b)] {
        let ratio = (time - a) / (b - a);
        let (yaw, offset) = relative(time)?;
        if (yaw - turn * ratio).abs() > 0.1_f32.to_radians()
            || !offset.abs_diff_eq(from.lerp(to, ratio), tolerance)
            || (same_file
                && !(Quat::from_rotation_y(-yaw) * offset)
                    .abs_diff_eq(from.lerp(fixed_end, ratio), tolerance))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 复用作者曲线采样。三次切线可使曲线在两端甚至中点同向时仍有往返，
/// 因此再看两半段的中点。保留四元数符号，避免把长弧折回另一半球。
fn turn_distance(track: &Channel, a: f32, mid: f32, b: f32) -> (f32, bool) {
    let sample = |t| Quat::from_slice(&track.sample(t));
    let mut previous = sample(a);
    if track.interpolation == "LINEAR" {
        return (2. * previous.dot(sample(b)).abs().min(1.).acos(), false);
    }
    let mut angle = 0.;
    let mut direction = Vec3::ZERO;
    let mut reversal = false;
    for t in [a.midpoint(mid), mid, mid.midpoint(b), b] {
        let current = sample(t);
        // 相邻旋转增量的向量部带有方向。中间有相同姿势时仍与上次实际转动比较。
        let delta = (current * previous.conjugate()).xyz();
        if delta != Vec3::ZERO {
            reversal |= direction.dot(delta) < 0.;
            direction = delta;
        }
        angle += 2. * previous.dot(current).clamp(-1., 1.).acos();
        previous = current;
    }
    (angle, reversal)
}
