//! 曲线图沿用时间轴秒制与 GLB 的真实采样器。角度连续展开只作用于显示，不重写原始四元数。

use super::{Drag, SEGMENTS};
use bevy::prelude::*;
use feathrise_editor_animation_model::data::Channel;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Plot {
    pub start: f32,
    pub span: f32,
    pub low: f32,
    pub high: f32,
}

impl Plot {
    pub fn point(self, time: f32, value: f32) -> Vec2 {
        Vec2::new(
            (time - self.start) / self.span,
            (self.high - value) / (self.high - self.low),
        )
    }
}

pub(super) fn handle(
    channel: &Channel,
    key: usize,
    axis: usize,
    outgoing: bool,
    span: f32,
    xyz: Vec3,
) -> Option<(Vec2, f32)> {
    if channel.interpolation != "CUBICSPLINE" {
        return None;
    }
    let current = channel.keys.get(key)?;
    let neighbor = if outgoing {
        channel.keys.get(key + 1)?
    } else {
        channel.keys.get(key.checked_sub(1)?)?
    };
    // 手柄是梯度示意线。时间距离随相邻键和视区调整，显示长度不写入 glTF。
    let delta = neighbor.time - current.time;
    let dt = delta.signum() * (delta.abs() / 3.0).min(span / 8.0);
    let slope = current.curve_slope(axis, outgoing, channel.path == "rotation")? * slope_sign(channel, axis, xyz);
    Some((Vec2::new(current.time + dt, xyz[axis] + dt * slope), slope))
}

pub(super) fn xyz(channel: &Channel, time: f32) -> Vec3 {
    let value = channel.sample(time);
    if channel.path != "rotation" { return Vec3::from_slice(&value); }
    angles(Quat::from_slice(&value))
}

pub(super) fn angles(q: Quat) -> Vec3 {
    let (x, y, z) = q.to_euler(EulerRot::XYZ);
    Vec3::new(x.to_degrees(), y.to_degrees(), z.to_degrees())
}

/// 同一姿势对应两组 XYZ 欧拉角及其整周偏移。遇到 ±180° 或俯仰跨越 90° 时选择靠近上个样本的一组。
pub(super) fn nearest(v: Vec3, previous: Vec3) -> Vec3 {
    let align = |a: Vec3| a + ((previous - a) / 360.).round() * 360.;
    let a = align(v);
    let b = align(Vec3::new(v.x + 180., 180. - v.y, v.z + 180.));
    let mut value = if b.distance_squared(previous) < a.distance_squared(previous) { b } else { a };
    if value.y.to_radians().cos().abs() < 1e-6 {
        // 俯仰正负 90° 时只有 X±Z 可以分辨。保留真实合角，把差值均分给重合的两轴。
        let sign = value.y.to_radians().sin().signum();
        let delta = value.x - previous.x + sign * (value.z - previous.z);
        let half = (delta - (delta / 360.).round() * 360.) * 0.5;
        value.x = previous.x + half;
        value.z = previous.z + sign * half;
    }
    value
}

pub(super) fn sample_window(start: f32, span: f32, guide: Option<&[(f32, Vec3)]>, mut sample: impl FnMut(f32) -> Vec3)
    -> [Vec3; SEGMENTS + 1] {
    std::array::from_fn(|i| {
        let time = start + span * i as f32 / SEGMENTS as f32;
        let raw = sample(time);
        guide.map_or(raw, |g| super::angles::continuous(g, time, raw))
    })
}

fn slope_sign(channel: &Channel, axis: usize, xyz: Vec3) -> f32 {
    if channel.path == "rotation" && axis == 1 && xyz.y.to_radians().cos() < -1e-5 { -1. } else { 1. }
}

impl Drag {
    pub(super) fn update(&mut self, channel: &Channel, index: usize, axis: usize, cursor: Vec2, end: Option<f32>) {
        // 在数据空间增量定位，单击不写入由像素量化引起的数值偏差。
        let delta = cursor - self.origin;
        // 出入手柄越过控制点或落入近竖直的无效区时恢复原值，不能在释放时提交上一帧的斜率。
        self.edited = self.initial;
        if delta == Vec2::ZERO { return; }
        let desired = self.handle + delta * Vec2::new(self.plot.span, self.plot.low - self.plot.high);
        if !desired.is_finite() { return; }
        if let Some(outgoing) = self.outgoing {
            let dt = desired.x - self.initial.x;
            let slope = (desired.y - self.xyz[axis]) / dt;
            if dt.abs() * self.size.x / self.plot.span >= 1. && (dt > 0.) == outgoing && slope.is_finite() {
                self.edited.y = slope;
            }
        } else {
            // 在两邻键之间拖动，不覆盖或穿过其它键；精确跨键重排仍走原时间轴命令。
            let lo = index.checked_sub(1).map_or(0., |i| channel.keys[i].time.next_up());
            let hi = channel.keys.get(index + 1).map_or(end.unwrap_or(f32::MAX), |k| k.time.next_down());
            if lo <= hi { self.edited = Vec2::new(desired.x.clamp(lo, hi), desired.y); }
        }
    }

    pub(super) fn preview(self, channel: &Channel, index: usize, axis: usize) -> Option<Channel> {
        if self.initial == self.edited { return None; }
        if let Some(outgoing) = self.outgoing {
            let slope = self.edited.y * slope_sign(channel, axis, self.xyz);
            return channel.preview_tangent(index, axis, outgoing, slope);
        }
        let mut preview = channel.key_neighbors(index)?;
        let key = &mut preview.keys[index.min(1)];
        key.time = self.edited.x;
        if self.edited.y != self.initial.y {
            if channel.path == "rotation" {
                let mut angle = self.xyz;
                angle[axis] = self.edited.y;
                let [x,y,z] = angle.to_array().map(|a| (a % 360.).to_radians());
                let mut rotation = Quat::from_euler(EulerRot::XYZ, x, y, z).normalize();
                // 选择最接近原始值的符号；三次样条的值和导数必须在同一半球。
                let old = Quat::from_slice(&key.value).normalize();
                if old.dot(rotation) < 0. { rotation = -rotation; }
                key.value.copy_from_slice(&rotation.to_array());
                let offset = rotation * old.conjugate();
                for tangent in [&mut key.in_tangent, &mut key.out_tangent] {
                    if tangent.len() == 4 { *tangent = (offset * Quat::from_slice(tangent)).to_array().to_vec(); }
                }
            } else { key.value[axis] = self.edited.y; }
        }
        Some(preview)
    }
}
