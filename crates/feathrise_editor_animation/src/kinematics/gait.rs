//! 在动画后台按真实双脚接地段消除滑步。只修改腿骨旋转，原地动作的前进位移始终由角色移动提供。
use super::{FootGoal, frame, lock_frame};
use crate::{
    data::{
        AnimationDocument, Clip, check_bake_cancel,
        stride::{self, Contact},
    },
    retarget::{Plan, RestFrame},
    types::PoseDraft,
};
use bevy::prelude::*;
use std::{collections::HashSet, sync::atomic::AtomicBool};
#[cfg(test)]
mod tests;

pub(super) struct Plant {
    pub(super) interval: Contact,
    pub(super) center: Transform,
    enter: Transform,
    leave: Transform,
}

impl Plant {
    /// 支撑中点保留作者落脚位置。角色每前进一米，脚踝相对模型就需要后移一米。
    fn target(&self, phase: f32, travel: Vec3) -> Transform {
        let mid = (self.interval.start + self.interval.end) * 0.5;
        Transform {
            translation: self.center.translation + travel * (mid - phase),
            ..self.center
        }
    }

    pub(super) fn new(interval: Contact, travel: Vec3, foot: impl Fn(f32) -> Transform) -> Self {
        let center = foot((interval.start + interval.end) * 0.5);
        let mut plant = Self {
            interval,
            center,
            enter: Transform::IDENTITY,
            leave: Transform::IDENTITY,
        };
        let adjustment = |phase| {
            let goal = plant.target(phase, travel);
            let current = foot(phase);
            Transform::from_translation(goal.translation - current.translation)
                .with_rotation((goal.rotation * current.rotation.inverse()).normalize())
        };
        let deltas = [interval.start, interval.end].map(adjustment);
        [plant.enter, plant.leave] = deltas;
        plant
    }

    /// 新的支撑高度同时作用于两侧衔接偏移，摆动期保留原有抬脚曲线。
    pub(super) fn set_height(&mut self, height: f32) {
        let shift = height - self.center.translation.y;
        self.center.translation.y = height;
        self.enter.translation.y += shift;
        self.leave.translation.y += shift;
    }
}

pub(super) fn foot_target(plants: &[Plant], phase: f32, travel: Vec3, original: Transform) -> FootGoal {
    // 接缝附近的采样统一展开到上一支撑段之后，首尾两帧使用同一条支撑直线。
    let i = plants.partition_point(|p| p.interval.start <= phase);
    let (p, phase) = if i == 0 {
        (&plants[plants.len() - 1], phase + 1.)
    } else {
        (&plants[i - 1], phase)
    };
    if phase <= p.interval.end {
        return FootGoal::Contact(p.target(phase, travel));
    }
    let next = &plants[i % plants.len()];
    let start = next.interval.start + if i == 0 || i == plants.len() { 1. } else { 0. };
    // 摆动期只平滑衔接离地与下次触地的修正量，保留原动作的抬脚弧线和鞋尖转动。
    let t = ((phase - p.interval.end) / (start - p.interval.end)).clamp(0., 1.);
    let weight = t * t * (3. - 2. * t);
    FootGoal::Swing(Transform {
        translation: original.translation
            + p.leave.translation.lerp(next.enter.translation, weight),
        rotation: (p.leave.rotation.slerp(next.enter.rotation, weight) * original.rotation)
            .normalize(),
        ..original
    })
}

pub(super) const UNRELIABLE: &str = "未测得可靠的双脚步幅，请选择首尾连续的原地行走或奔跑动作";

/// 自动锁脚与跨角色校正共用采样格、交替判据和边界细化。无步态的剑招仍可单独求握把。
pub(super) fn analyze(
    duration: f32, positions: [[Vec3; 3]; 2], times: &[f32], cancel: &AtomicBool,
    feet: impl Fn(f32) -> [Vec3; 2],
) -> Result<Option<stride::Gait>, String> {
    let mut samples = [[Vec3::ZERO; 2]; stride::STEPS + 1];
    for (i, sample) in samples.iter_mut().enumerate() {
        check_bake_cancel(cancel)?;
        *sample = feet(duration * (i as f32 / stride::STEPS as f32));
    }
    let Some(mut gait) = stride::measure(&samples, positions) else { return Ok(None); };
    if gait.steps().is_none() { return Ok(None); }
    for (side, spans) in gait.contacts.iter_mut().enumerate() {
        // 测量格的脚高容差可能包含刚腾空的脚。在边界这一格内回看原键及烘焙帧，
        // 只收紧单调抬升或落下的边缘，不延长接地，也不根据 IK 能否够到来缩短支撑。
        let edge = |phase: f32, entering: bool| -> Result<f32, String> {
            let n = stride::STEPS;
            let i = (phase * n as f32).round() as usize;
            let (inside, outside) = if entering { (i + 1, i + n - 1) } else { (i - 1, i + 1) };
            let height = |j: usize| samples[j % n][side].y;
            let mut low = height(i);
            if height(inside) >= low || height(outside) <= low {
                return Ok(phase);
            }
            let cell = inside.min(i);
            let first = (cell % n) as f32;
            let [lo, hi] = [first, first + 1.].map(|v| duration * (v / n as f32));
            let mut result = phase;
            for &time in times[times.partition_point(|&t| t <= lo)..].iter().take_while(|&&t| t < hi) {
                check_bake_cancel(cancel)?;
                let y = feet(time)[side].y;
                if y < low {
                    low = y;
                    result = (cell / n) as f32 + time / duration;
                }
            }
            Ok(result)
        };
        for span in spans {
            check_bake_cancel(cancel)?;
            span.start = edge(span.start, true)?;
            span.end = edge(span.end, false)?;
            if span.start >= span.end { return Ok(None); }
        }
    }
    Ok(gait.steps().map(|_| gait))
}

/// 原地动作的同一份支撑判定供自动锁脚和只读质量检查使用。接缝处保持展开的相位。
pub(crate) struct GaitAnalysis<'a> {
    pub(crate) clip: &'a Clip,
    pub(crate) duration: f32,
    pub(crate) legs: [[usize; 3]; 2],
    pub(crate) times: Vec<f32>,
    pub(crate) contacts: [Vec<Contact>; 2],
    pub(crate) travel: Vec3,
    measured: f32,
    target: f32,
}

pub(crate) fn analyze_gait<'a>(
    document: &'a AnimationDocument,
    index: usize,
    fps: u32,
    stride: Option<f32>,
    cancel: &AtomicBool,
) -> Result<GaitAnalysis<'a>, String> {
    check_bake_cancel(cancel)?;
    let clip = document.clips.get(index).ok_or("动画片段已改变")?;
    let duration = document.clip_duration(clip);
    if !duration.is_finite() || duration <= 0. {
        return Err("请选择有时长的动画片段".into());
    }
    if stride.is_some_and(|step| !step.is_finite() || step <= 0.) {
        return Err("目标步幅必须是大于零的有限数".into());
    }
    let plan = Plan::definition(document, true)?;
    let joints = plan.defined_joints(document)?;
    let legs = ["Left", "Right"]
        .map(|side| ["UpLeg", "Leg", "Foot"].map(|part| joints[format!("{side}{part}").as_str()]));
    let mut ancestors = HashSet::new();
    for leg in legs {
        let mut node = Some(leg[2]);
        while let Some(i) = node {
            if !ancestors.insert(i) {
                break;
            }
            node = document.nodes[i].parent;
        }
    }
    if !document.rig_is_baked(index)
        && feathrise_editor_animation_model::rig::channels_with_colliders(
            &document.nodes,
            &document.rig().constraints,
            &document.rig().colliders,
        )?
        .iter()
        .any(|(node, _)| ancestors.contains(node))
    {
        return Err("请先将腿部与祖先的骨骼约束烘焙到动作中".into());
    }
    let rest = RestFrame::new(&document.nodes);
    let positions = legs.map(|leg| leg.map(|node| rest.position(node)));
    let mut times = clip.bake_times(
        0.,
        duration,
        f64::from(fps),
        |node| ancestors.contains(&node),
        cancel,
    )?;
    let gait = analyze(duration, positions, &times, cancel, |time| {
        let pose = frame(document, clip, time);
        legs.map(|leg| pose.position(leg[2]))
    })?.ok_or(UNRELIABLE)?;
    // 导入的片段可包含多轮步态。步幅按相邻异侧脚落地的距离计，SDK 测得的是整段移动距离。
    let measured = gait.step_distance().ok_or(UNRELIABLE)?;
    let target = stride.unwrap_or(measured);
    let travel = gait.front * (target * gait.steps().ok_or(UNRELIABLE)? as f32);
    if !travel.is_finite() {
        return Err("IK 目标超出浮点范围".into());
    }
    for span in gait.contacts.iter().flatten() {
        times.extend([span.start * duration, span.end.fract() * duration]);
    }
    times.sort_unstable_by(f32::total_cmp);
    times.dedup();
    Ok(GaitAnalysis {
        clip, duration, legs, times, contacts: gait.contacts, travel, measured, target,
    })
}

pub(crate) fn auto_lock(
    document: &AnimationDocument,
    index: usize,
    fps: u32,
    stride: Option<f32>,
    cancel: &AtomicBool,
) -> Result<(Vec<(f32, PoseDraft)>, String), String> {
    let GaitAnalysis { clip, duration, legs, times, contacts, travel, measured, target } =
        analyze_gait(document, index, fps, stride, cancel)?;
    let mut plants = [Vec::new(), Vec::new()];
    let mut ranges = Vec::new();
    // 与工具行采用相同精度，省去无意义的尾零，左右脚标识紧跟对应区间。
    let compact = |n| feathrise_editor_ui::round_to_decimals(n, 3);
    for (side, leg) in legs.iter().enumerate() {
        for &interval in &contacts[side] {
            check_bake_cancel(cancel)?;
            let start = interval.start * duration;
            let end = interval.end * duration;
            ranges.push(format!("{}{}–{}s", ["L", "R"][side], compact(start), compact(end)));
            plants[side].push(Plant::new(interval, travel, |phase| {
                let pose = frame(document, clip, phase.fract() * duration);
                Transform::from_matrix(pose.world[leg[2]])
            }));
        }
    }
    let mut keys = Vec::new();
    keys.try_reserve_exact(times.len())
        .map_err(|_| "可用内存不足，无法准备烘焙关键帧")?;
    for time in times {
        check_bake_cancel(cancel)?;
        let pose = frame(document, clip, time);
        let mut draft = PoseDraft::default();
        for (side, &leg) in legs.iter().enumerate() {
            let original = Transform::from_matrix(pose.world[leg[2]]);
            let goal = foot_target(&plants[side], (time / duration).fract(), travel, original);
            lock_frame(document, &pose, leg, goal, time, &mut draft)?;
        }
        keys.push((time, draft));
    }
    let count = ranges.len();
    let ranges = ranges.join(" / ");
    let [measured, target] = [measured, target].map(compact);
    Ok((
        keys,
        format!(
            "自动锁脚，实测 {measured} → 目标 {target} 米/步，接地 {count} 段（{ranges}），Ctrl+Z 撤销"
        ),
    ))
}
