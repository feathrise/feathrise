//! 场景与 GLB 共用的关键帧选区操作。在原编辑任务内处理整组候选，主线程只接收一次历史。

use super::{Keyframe, KeySelection, check_time, merge};
use crate::data::Channel;
use bevy::math::Quat;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum KeyBatch {
    Scale(f32),
    Reverse,
    Simplify(f32),
    CloseLoop,
    Auto,
    Smooth,
}

/// 框选范围可能大于实际键区间。先找全组首末键，避免每条轨道独立缩放造成错位。
#[derive(Clone, Copy, Default)]
pub struct TimeRange(Option<(f32, f32)>);

impl TimeRange {
    pub fn include(&mut self, row: usize, selection: &KeySelection, times: impl Iterator<Item = f32>) {
        for time in times.filter(|&t| selection.contains(row, t)) {
            let (start, end) = self.0.unwrap_or((time, time));
            self.0 = Some((start.min(time), end.max(time)));
        }
    }
}

impl Keyframe {
    /// glTF 切线存每秒导数。反向要交换左右手柄，普通插值暂存的旧切线也随时间轴一起转换。
    pub(in crate::data) fn retime_tangents(&mut self, scale: f64) -> Result<(), String> {
        if scale < 0.0 { std::mem::swap(&mut self.in_tangent, &mut self.out_tangent); }
        for slope in self.in_tangent.iter_mut().chain(&mut self.out_tangent) {
            *slope = (f64::from(*slope) / scale) as f32;
            if !slope.is_finite() { return Err("缩放后的切线超出了 GLB 浮点数范围".into()); }
        }
        Ok(())
    }
}

impl Channel {
    /// 只在后台副本执行。任一轨道超时域、重叠或不支持该操作，调用方整笔丢弃。
    pub fn edit_selected(&mut self, tool: KeyBatch, range: TimeRange, row: usize, selection: &KeySelection,
        end: Option<f32>, selected: &mut KeySelection) -> Result<(), String> {
        let chosen = |k: &Keyframe| selection.contains(row, k.time);
        let Some(first) = self.keys.iter().position(chosen) else { return Ok(()); };
        let last = self.keys.iter().rposition(chosen).unwrap();
        match tool {
            KeyBatch::Scale(_) | KeyBatch::Reverse => {
                let (start, stop) = range.0.ok_or("请先选择关键帧")?;
                if start == stop { return Err("时间变换需要至少两个不同时间的关键帧".into()); }
                let scale = match tool {
                    KeyBatch::Scale(s) if s.is_finite() && s > 0. => f64::from(s),
                    KeyBatch::Reverse => -1.,
                    _ => return Err("选区时长倍率须为正数".into()),
                };
                let (mut moved, mut rest): (Vec<_>, _) = std::mem::take(&mut self.keys).into_iter().partition(chosen);
                if scale < 0.0 { moved.reverse(); }
                for key in &mut moved {
                    let delta = f64::from(key.time) - f64::from(start);
                    let origin = if scale < 0. { stop } else { start };
                    key.time = (f64::from(origin) + delta * scale) as f32;
                    check_time(key.time, end)?;
                    key.retime_tangents(scale)?;
                }
                merge(&mut rest, moved, selected, row)?;
                self.keys = rest;
                return Ok(());
            }
            KeyBatch::CloseLoop if first != last => {
                // 只接合选区两端；优先保持末帧原有的四元数符号，避免相等姿势的三次插值绕远。
                let (left, right) = self.keys.split_at_mut(last);
                let (start, end) = (&left[first], &mut right[0]);
                let sign = hemisphere(&self.path, start, end);
                end.value = start.value.iter().map(|v| sign * v).collect();
                if self.interpolation == "CUBICSPLINE" {
                    end.in_tangent = start.out_tangent.iter().map(|v| sign * v).collect();
                }
            }
            KeyBatch::CloseLoop => {}
            KeyBatch::Auto | KeyBatch::Smooth => {
                if self.interpolation != "CUBICSPLINE" { return Err("请先切换到三次样条再调整切线".into()); }
                for i in first..=last {
                    if chosen(&self.keys[i]) { self.align_tangent(i, tool == KeyBatch::Auto); }
                }
            }
            KeyBatch::Simplify(tolerance) => {
                if !tolerance.is_finite() || tolerance < 0.0 { return Err("精简误差须为非负有限数".into()); }
                let mut keep = vec![true; self.keys.len()];
                let mut start = first;
                // 分散的选区分别精简，保留各段首末键及所有未选键，禁止跨过未选区重新拟合。
                while start < last {
                    let mut stop = start;
                    while stop < last && chosen(&self.keys[stop + 1]) { stop += 1; }
                    self.simplify_segment(start, stop, tolerance, &mut keep);
                    start = stop + 1;
                    while start < last && !chosen(&self.keys[start]) { start += 1; }
                }
                let mut flags = keep.into_iter();
                self.keys.retain(|_| flags.next().unwrap());
            }
        }
        selected.0.extend(selection.0.iter().copied().filter(|&(id, _, _)| id == row));
        Ok(())
    }

    /// 平滑采用跨邻键割线。自动模式在分量极值处压平、在单调区按较缓一侧限幅。
    fn align_tangent(&mut self, i: usize, auto: bool) {
        let key = &self.keys[i];
        let left = &self.keys[i.saturating_sub(1)];
        let right = &self.keys[(i + 1).min(self.keys.len() - 1)];
        if left.time == right.time { return; }
        let a = hemisphere(&self.path, left, key);
        let b = hemisphere(&self.path, right, key);
        let mut slope: Vec<_> = key.value.iter().enumerate().map(|(axis, &v)| {
            let (l, r) = (left.value[axis] * a, right.value[axis] * b);
            let rate = (r - l) / (right.time - left.time);
            if !auto || left.time == key.time || right.time == key.time { return rate; }
            let dl = (v - l) / (key.time - left.time);
            let dr = (r - v) / (right.time - key.time);
            if dl * dr <= 0. { 0. } else { rate.signum() * rate.abs().min(3. * dl.abs().min(dr.abs())) }
        }).collect();
        if self.path == "rotation" {
            // 单位四元数的导数必须与自身正交，不把归一化分量当作角速度。
            let q = Quat::from_slice(&key.value).normalize();
            let dq = Quat::from_slice(&slope);
            slope.copy_from_slice(&(dq - q * q.dot(dq)).to_array());
        }
        let key = &mut self.keys[i];
        key.in_tangent.clone_from(&slope);
        key.out_tangent = slope;
    }

    fn simplify_segment(&self, start: usize, end: usize, tolerance: f32, keep: &mut [bool]) {
        if end <= start + 1 { return; }
        let mut pending = vec![(start, end)];
        let error = |a: &[f32], b: &[f32]| {
            if self.path == "rotation" {
                rotation_error_degrees(Quat::from_slice(a), Quat::from_slice(b))
            } else { a.iter().zip(b).map(|(a,b)| (a-b).abs()).fold(0., f32::max) }
        };
        while let Some((lo, hi)) = pending.pop() {
            if hi <= lo + 1 { continue; }
            let (a,b) = (&self.keys[lo], &self.keys[hi]);
            // 首次超差就二分，避免长阶梯轨或密集同幅抖动每轮只剥掉一个键、反复扫描剩余全段。
            let split = (lo..hi).any(|i| {
                let (p,q) = (&self.keys[i], &self.keys[i + 1]);
                if self.interpolation == "CUBICSPLINE" && self.path != "rotation" {
                    return cubic_exceeds(a, b, p, q, tolerance);
                }
                let exceeds = |time, original: &[f32]| error(original, &self.sample_segment(a, b, time)) > tolerance;
                if i > lo && exceeds(p.time, &p.value) { return true; }
                // 四元数归一化后的角距不是三次多项式，按实际旋转采样器补采。
                if self.path == "rotation" && self.interpolation != "STEP" {
                    for f in [0.25, 0.5, 0.75] {
                        let time = p.time + (q.time - p.time) * f;
                        if exceeds(time, &self.sample_segment(p, q, time)) { return true; }
                    }
                }
                false
            });
            if split {
                let mid = lo + (hi-lo) / 2;
                pending.extend([(lo, mid), (mid, hi)]);
            }
            else { keep[lo + 1..hi].fill(false); }
        }
    }
}

/// 对每个原始小段，原曲线与精简候选之差仍是三次曲线。检查两端和导数零点，
/// 避免只采四分点时漏掉点间峰值，删除了超过作者误差容限的关键帧。
fn cubic_exceeds(a: &Keyframe, b: &Keyframe, p: &Keyframe, q: &Keyframe, tolerance: f32) -> bool {
    use crate::data::curves::hermite;
    let span = b.time - a.time;
    let sample = |key: &Keyframe, slope| hermite(a, b, (key.time - a.time) / span, span, slope);
    let (left, right) = (sample(p, false), sample(q, false));
    let (outgoing, incoming) = (sample(p, true), sample(q, true));
    let dt = f64::from(q.time - p.time);
    let limit = f64::from(tolerance);
    (0..p.value.len()).any(|i| {
        let start = f64::from(p.value[i]) - f64::from(left[i]);
        let end = f64::from(q.value[i]) - f64::from(right[i]);
        if start.abs().max(end.abs()) > limit { return true; }
        let d0 = dt * (f64::from(p.out_tangent[i]) - f64::from(outgoing[i]));
        let d1 = dt * (f64::from(q.in_tangent[i]) - f64::from(incoming[i]));
        ![start, end, d0, d1].into_iter().all(f64::is_finite)
            || cubic_extrema(start, end, d0, d1).any(|(_, value)| value.abs() > limit)
    })
}

/// 精简和动作检查按相同最短角距计量。用弦长避免小角度点积舍入为 1。
pub fn rotation_error_degrees(a: Quat, b: Quat) -> f32 {
    let (a, b) = (a.normalize(), b.normalize());
    let chord = if a.dot(b) < 0. { a + b } else { a - b };
    4. * (0.5 * chord.length()).min(1.).asin().to_degrees()
}

impl Keyframe {
    /// 三次缩放的异常可只出现在两键之间。返回真实秒值与对应分量，沿用精简的导数零点。
    pub fn cubic_extrema(&self, next: &Self, axis: usize) -> impl Iterator<Item = (f32, f32)> {
        let dt = f64::from(next.time - self.time);
        let t0 = f64::from(self.time);
        cubic_extrema(
            f64::from(self.value[axis]), f64::from(next.value[axis]),
            dt * f64::from(self.out_tangent[axis]), dt * f64::from(next.in_tangent[axis]),
        ).map(move |(u, value)| ((t0 + u * dt) as f32, value as f32))
    }
}

fn cubic_extrema(start: f64, end: f64, d0: f64, d1: f64) -> impl Iterator<Item = (f64, f64)> {
    let cubic = d0 + d1 - 2. * (end - start);
    let square = end - start - d0 - cubic;
    // 选取不发生相消的根，另一根用根的乘积恢复。0 是开区间外的占位值。
    let discriminant = square * square - 3. * cubic * d0;
    let roots = if cubic == 0. {
        [if square == 0. { 0. } else { -d0 / (2. * square) }, 0.]
    } else if discriminant < 0. {
        [0., 0.]
    } else {
        let root = -square - discriminant.sqrt().copysign(square);
        [root / (3. * cubic), if root == 0. || discriminant == 0. { 0. } else { d0 / root }]
    };
    roots.into_iter().filter(|&u| u > 0. && u < 1.)
        .map(move |u| (u, ((cubic * u + square) * u + d0) * u + start))
}

fn hemisphere(path: &str, a: &Keyframe, b: &Keyframe) -> f32 {
    if path == "rotation" && Quat::from_slice(&a.value).dot(Quat::from_slice(&b.value)) < 0. { -1. } else { 1. }
}

#[cfg(test)]
mod tests;
