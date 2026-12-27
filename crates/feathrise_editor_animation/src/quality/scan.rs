//! 动画后台按通道读取原键和曲线。报告保留片段、骨骼、通道和秒值，不持有模型副本。
use super::{repair, slip};
use crate::{
    data::{AnimationDocument, Channel, check_bake_cancel, key_edit::rotation_error_degrees},
    resources::{QualityFinding, QualityKind, QualityReport},
    kinematics::frame,
};
use bevy::math::{Mat4, Quat, Vec3};
use std::sync::atomic::AtomicBool;

// 这些是提示作者复核的灵敏度，并非导入、播放或保存限制。帧率切换不能改变同一跳变的性质。
// 按时间轴基础 30 FPS 的单帧观察往返，避免把跨多帧完成的真实转身误报为翻转。
const FLIP_WINDOW: f32 = 1. / 30.;
const FLIP_DEGREES: f32 = 120.;
const RETURN_DEGREES: f32 = 35.;
const SCALE_FACTOR: f32 = 10.;
const SEAM_METERS: f32 = 0.01;
const SEAM_DEGREES: f32 = 1.;
const SEAM_RATIO: f32 = 0.01;

pub(super) fn inspect(
    document: &AnimationDocument,
    report: &mut QualityReport,
    cancel: &AtomicBool,
) -> Result<(), String> {
    check_bake_cancel(cancel)?;
    for (clip, source) in document.clips.iter().enumerate() {
        check_bake_cancel(cancel)?;
        let end = document.clip_duration(source);
        // 回到首帧时以该帧的父空间换算模型米，包含动画父级的缩放。只比较子轨自身的差值，
        // 避免父骨一次跳变让整棵子树重复报警。
        let first = report.loops.then(|| frame(document, source, 0.));
        let mut targets = None;
        for (row, track) in source.channels.iter().enumerate() {
            check_bake_cancel(cancel)?;
            if !matches!(track.path.as_str(), "rotation" | "translation" | "scale") { continue; }
            let node = document.nodes.get(track.node).ok_or("动画通道的目标节点已失效")?;
            let mut record = |time, kind, repair_key| report.items.push(QualityFinding {
                clip, node: track.node, channel: Some(row), time, kind, repair_key,
            });
            match track.path.as_str() {
                "rotation" => rotations(track, report.loops.then_some(end), cancel, |time, degrees| {
                    record(time, QualityKind::Rotation { degrees }, None);
                })?,
                "scale" => scales(track, node.scale, cancel, |time, kind, key| {
                    let key = key.filter(|_| targets.get_or_insert_with(|| repair::scale_targets(document, source))
                        .get(&track.node) == Some(&true));
                    record(time, kind, key);
                })?,
                _ => {}
            }
            if let Some(first) = &first {
                let parent = node.parent.map_or(Mat4::IDENTITY, |p| first.world[p]);
                if let Some(kind) = seam(track, parent) {
                    // 显式结束帧可晚于本通道末键，接缝发生在片段回到零秒的时候。
                    record(end, kind, None);
                }
            }
        }
        match slip::inspect(document, clip, report.fps, cancel) {
            Ok(peaks) => report.items.extend(peaks.into_iter().map(|peak| QualityFinding {
                clip, node: peak.node, channel: None, time: peak.time,
                kind: QualityKind::Slip { meters: peak.meters }, repair_key: None,
            })),
            Err(reason) => {
                check_bake_cancel(cancel)?;
                report.gait_skipped.push((clip, reason));
            }
        }
    }
    check_bake_cancel(cancel)
}

/// 比较最短弧的方向和幅度。0° → 170° → 340° 的邻帧虽接近，两段旋转却同向。
fn reversal(a: Quat, center: Quat, b: Quat) -> Option<f32> {
    let degrees = rotation_error_degrees(a, center).min(rotation_error_degrees(center, b));
    if degrees < FLIP_DEGREES || rotation_error_degrees(a, b) > RETURN_DEGREES {
        return None;
    }
    let short_axis = |from: Quat, to: Quat| {
        let delta = from.normalize().conjugate() * to.normalize();
        if delta.w < 0. { -delta.xyz() } else { delta.xyz() }
    };
    // 两段都是半圈时也按播放插值的方向判断。只凭首尾同姿会把连续转满一圈误报为折返。
    (short_axis(a, center).dot(short_axis(center, b)) < 0.).then_some(degrees)
}

fn rotations(
    track: &Channel,
    loop_end: Option<f32>,
    cancel: &AtomicBool,
    mut report: impl FnMut(f32, f32),
) -> Result<(), String> {
    let at = |t| Quat::from_slice(&track.sample(t));
    let keys = &track.keys;
    for (i, mid) in keys.iter().enumerate() {
        check_bake_cancel(cancel)?;
        let Some(right) = keys.get(i + 1) else { break };
        let center = Quat::from_slice(&mid.value);
        let next = Quat::from_slice(&right.value);
        // 与旋转曲线精简使用相同的段内补采点。端点无跳变时，手柄仍可制造一次折返。
        if track.interpolation == "CUBICSPLINE"
            && mid.out_tangent.iter().chain(&right.in_tangent).any(|v| *v != 0.)
        {
            let peak = [0.25, 0.5, 0.75].into_iter().filter_map(|u| {
                let time = mid.time + (right.time - mid.time) * u;
                let a = at((time - FLIP_WINDOW).max(mid.time));
                let b = at((time + FLIP_WINDOW).min(right.time));
                reversal(a, at(time), b).map(|d| (time, d))
            }).max_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((time, degrees)) = peak { report(time, degrees); }
        }
        // 不越过相邻原键。STEP 恰好在下一帧返回时，加法的一次舍入不能让采样错落到返回之前。
        let until = mid.time + FLIP_WINDOW;
        let b = if right.time <= until.next_up() { next } else { at(until) };
        let a = if i > 0 {
            let left = &keys[i - 1];
            let from = mid.time - FLIP_WINDOW;
            if left.time >= from { Quat::from_slice(&left.value) } else { at(from) }
        } else if let Some(end) = loop_end
            && keys.len() > 2 && mid.time == 0. && keys.last().unwrap().time == end
            && rotation_error_degrees(center, at(end)) <= SEAM_DEGREES
        {
            // 闭合动作的首尾是同一帧，跨接缝仅检查并报告一次。
            at((end - FLIP_WINDOW).max(keys[keys.len() - 2].time))
        } else {
            continue;
        };
        if let Some(degrees) = reversal(a, center, b) { report(mid.time, degrees); }
    }
    Ok(())
}

/// 相对同一轴的参考量级判断，模型单位缩放和稳定镜像不应单独产生报警。
pub(super) fn scale_anomaly(value: f32, reference: f32) -> bool {
    if !value.is_finite() || value == 0. { return true; }
    if !reference.is_finite() || reference == 0. { return false; }
    let ratio = value / reference;
    ratio < 1. / SCALE_FACTOR || ratio > SCALE_FACTOR
}

fn scales(
    track: &Channel,
    rest: [f32; 3],
    cancel: &AtomicBool,
    mut report: impl FnMut(f32, QualityKind, Option<usize>),
) -> Result<(), String> {
    for (i, key) in track.keys.iter().enumerate() {
        check_bake_cancel(cancel)?;
        // 静置量级内也可能有相对两侧的局部尖峰。相邻值有趋势时仍报告，仅等值邻键才允许修复。
        let unusual = |axis: usize| {
            let value = key.value[axis];
            if scale_anomaly(value, rest[axis]) { return true; }
            if i == 0 || i + 1 == track.keys.len() { return false; }
            let a = track.keys[i - 1].value[axis];
            let b = track.keys[i + 1].value[axis];
            // 镜像轴的正常邻键可以同为负值。仅报告局部尖峰，修复仍要求两侧为正。
            a.is_sign_negative() == b.is_sign_negative()
                && !scale_anomaly(a, rest[axis]) && !scale_anomaly(b, rest[axis])
                && (value < a.min(b) || value > a.max(b))
                && scale_anomaly(value, a) && scale_anomaly(value, b)
        };
        if let Some(axis) = (0..3).find(|&axis| unusual(axis)) {
            let repair = repair::repairable(track, i, rest).then_some(i);
            report(key.time, QualityKind::Scale { axis, value: key.value[axis] }, repair);
        }
        if track.interpolation != "CUBICSPLINE" { continue; }
        let Some(next) = track.keys.get(i + 1) else { continue; };
        // 手柄可让两个正常键之间的曲线穿过零或严重过冲。极值不是真实键，不能提交单键修复。
        for (axis, &reference) in rest.iter().enumerate() {
            for (time, value) in key.cubic_extrema(next, axis) {
                if scale_anomaly(value, reference) {
                    report(time, QualityKind::Scale { axis, value }, None);
                }
            }
        }
    }
    Ok(())
}

fn seam(track: &Channel, parent: Mat4) -> Option<QualityKind> {
    let start = &track.keys.first()?.value;
    let end = &track.keys.last()?.value;
    // glTF 首键之前和末键之后保持端点，零秒和显式片尾的取样值即为两端原键。
    match track.path.as_str() {
        "rotation" => {
            let degrees = rotation_error_degrees(Quat::from_slice(start), Quat::from_slice(end));
            (degrees > SEAM_DEGREES).then_some(QualityKind::RotationSeam { degrees })
        }
        "translation" => {
            let meters = parent.transform_vector3(Vec3::from_slice(end) - Vec3::from_slice(start)).length();
            (meters > SEAM_METERS).then_some(QualityKind::TranslationSeam { meters })
        }
        "scale" => {
            let ratio = start.iter().zip(end).map(|(&a, &b)| {
                if a == b { 0. } else { (a - b).abs() / a.abs().max(b.abs()) }
            }).fold(0., f32::max);
            (ratio > SEAM_RATIO).then_some(QualityKind::ScaleSeam { ratio })
        }
        _ => None,
    }
}
