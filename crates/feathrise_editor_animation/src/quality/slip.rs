//! 在自动锁脚识别出的支撑段内检查滑步。只读原地片段，按每次落脚报告水平偏移峰值。
use crate::{
    data::{AnimationDocument, check_bake_cancel},
    kinematics::{analyze_gait, frame},
};
use bevy::prelude::*;
use std::sync::atomic::AtomicBool;

#[cfg(test)]
#[path = "slip_tests.rs"]
mod tests;

// 与「主角步幅与脚底接触」一致。这里采样的是原模型空间，无需再乘游戏实例缩放。
const SLIP_METERS: f32 = 0.04;

#[derive(Debug)]
pub(super) struct Slip {
    pub(super) node: usize,
    pub(super) time: f32,
    pub(super) meters: f32,
}

/// 未识别出可靠的交替步态时返回原因，不能把未检查的片段算作零滑移。
pub(super) fn inspect(
    document: &AnimationDocument,
    clip: usize,
    fps: u32,
    cancel: &AtomicBool,
) -> Result<Vec<Slip>, String> {
    let gait = analyze_gait(document, clip, fps, None, cancel)?;
    let mut issues = Vec::new();
    for (leg, contacts) in gait.legs.iter().zip(&gait.contacts) {
        let node = leg[2];
        let ankle = |time| frame(document, gait.clip, time).position(node);
        for span in contacts {
            check_bake_cancel(cancel)?;
            let start = span.start * gait.duration;
            let anchor = ankle(start);
            let mut peak = Slip {
                node,
                time: start,
                meters: 0.,
            };
            // 跨首尾仍是一次支撑，分两段读取真实片段时间。前进距离沿展开相位累积，
            // 不能在零帧重设落脚点，也不能把下一圈的时间写进定位结果。
            for lap in 0..=usize::from(span.end > 1.) {
                let offset = lap as f32;
                let through = (span.end - offset).min(1.) * gait.duration;
                let lo = if lap == 0 { gait.times.partition_point(|&t| t <= start) } else { 0 };
                let hi = gait.times.partition_point(|&t| t <= through);
                for &time in &gait.times[lo..hi] {
                    check_bake_cancel(cancel)?;
                    let elapsed = offset + time / gait.duration - span.start;
                    let drift = ankle(time) - anchor + gait.travel * elapsed;
                    let meters = drift.xz().length();
                    if !meters.is_finite() {
                        return Err("支撑脚的水平位移无效".into());
                    }
                    if meters > peak.meters {
                        peak = Slip { node, time, meters };
                    }
                }
            }
            if peak.meters > SLIP_METERS {
                issues.push(peak);
            }
        }
    }
    Ok(issues)
}
