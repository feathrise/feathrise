//! 摆放、骨骼和网格共用缩放几何、拾取顺序和冻结视角的拖动倍率。

use super::{GizmoCamera, MIN_AXIS_PIXELS, MoveAxis, MoveConstraint, PICK_PIXELS, RING_SEGMENTS, constrain_scale_factor, group_scale_factor, plane_corners_along, quad_contains};
use bevy::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MovePlane {
    Xy,
    Xz,
    Yz,
}

impl MovePlane {
    pub const ALL: [Self; 3] = [Self::Xz, Self::Xy, Self::Yz];

    pub fn axes(self) -> [MoveAxis; 2] {
        match self {
            Self::Xy => [MoveAxis::X, MoveAxis::Y],
            Self::Xz => [MoveAxis::X, MoveAxis::Z],
            Self::Yz => [MoveAxis::Y, MoveAxis::Z],
        }
    }

    pub fn normal(self) -> MoveAxis {
        match self {
            Self::Xy => MoveAxis::Z,
            Self::Xz => MoveAxis::Y,
            Self::Yz => MoveAxis::X,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScaleTarget { Axis(MoveAxis), Plane(MovePlane), Uniform }

/// 拖住手柄按实际命中几何计算。自由屏幕位移支持任意起点的 S 与网格拖动中切换的轴约束。
#[derive(Clone, Copy)]
pub enum ScaleGesture { Handle(ScaleTarget), ScreenDelta(MoveConstraint) }

impl From<MoveConstraint> for ScaleTarget {
    fn from(value: MoveConstraint) -> Self { value.world_axis().map_or(Self::Uniform, Self::Axis) }
}

impl ScaleTarget {
    pub fn constraint(self) -> Option<MoveConstraint> {
        match self {
            Self::Axis(axis) => Some(super::constraint(axis)),
            Self::Uniform => Some(MoveConstraint::View),
            Self::Plane(_) => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ScaleMode { Axes, Full, Combined }

pub enum ScaleShape { Center, Line(Vec3, Vec3), Quad([Vec3; 4]) }

pub struct ScaleHandle {
    pub tip: Vec3,
    pub cap: [Vec3; 4],
    pub screen_tip: Vec2,
}

pub struct ScaleGizmo {
    pub axes: [Option<ScaleHandle>; 3],
    pub planes: [Option<[Vec3; 4]>; 3],
    pub outer: Option<[Vec3; RING_SEGMENTS + 1]>,
    screen_center: Vec2,
    origin: Vec3,
    mode: ScaleMode,
}

pub const UNIFORM_SCALE_RADIUS: f32 = 8.0;
const SCALE_RING_LOGICAL_PIXELS: f32 = 105.0;

pub fn center_frame(camera: GizmoCamera, origin: Vec3) -> Option<[Vec3; 4]> {
    camera.screen_square(origin, UNIFORM_SCALE_RADIUS)
}

pub fn pick_center(camera: GizmoCamera, origin: Vec3, cursor: Vec2) -> bool {
    camera.logical_point(origin).is_some_and(|center| center_hit((cursor * camera.size * camera.inverse_scale).distance(center)))
}

fn center_hit(radius: f32) -> bool { radius <= UNIFORM_SCALE_RADIUS }

impl ScaleGizmo {
    pub fn new(camera: GizmoCamera, origin: Vec3, basis: Mat3, mode: ScaleMode) -> Option<Self> {
        let length = camera.handle_length(origin)?;
        let screen_center = camera.logical_point(origin)?;
        // 合并工具保留移动箭头和窄轴末端，缩放方帽及平面放在外侧。
        let (tip_distance, inner, outer) = if mode == ScaleMode::Combined { (1.32, 0.60, 0.86) } else { (1.0, 0.23, 0.53) };
        let axes = MoveAxis::ALL.map(|axis| {
            let tip = origin + basis * axis.direction() * (length * tip_distance);
            let screen_tip = camera.logical_point(tip)?;
            if screen_center.distance(screen_tip) < MIN_AXIS_PIXELS { return None; }
            Some(ScaleHandle { tip, cap: camera.screen_square(tip, 5.0)?, screen_tip })
        });
        let planes = MovePlane::ALL.map(|plane| {
            if mode == ScaleMode::Axes { return None; }
            let directions = plane.axes().map(|axis| basis * axis.direction());
            let corners = plane_corners_along(origin, directions, length * inner, length * outer);
            camera.project_quad(corners).map(|_| corners)
        });
        let outer = if mode != ScaleMode::Full { None } else {
            camera.screen_square(origin, SCALE_RING_LOGICAL_PIXELS).map(|[a, b, _, d]| {
                let horizontal = (b - a) * 0.5;
                let vertical = (d - a) * 0.5;
                std::array::from_fn(|index| {
                    let angle = std::f32::consts::TAU * index as f32 / RING_SEGMENTS as f32;
                    origin + horizontal * angle.cos() + vertical * angle.sin()
                })
            }) // 屏幕同深度的真实世界圆环，透视、正交与 DPI 下均保持固定逻辑尺寸。
        };
        Some(Self { axes, planes, outer, screen_center, origin, mode })
    }

    /// 轴杆、方帽、双轴平面及外环由宿主按自己画布的线宽、填充和颜色提交。
    pub fn shapes(&self, mut emit: impl FnMut(ScaleTarget, ScaleShape)) {
        emit(ScaleTarget::Uniform, ScaleShape::Center);
        if let Some(ring) = &self.outer {
            for pair in ring.windows(2) { emit(ScaleTarget::Uniform, ScaleShape::Line(pair[0], pair[1])); }
        }
        for (axis, handle) in MoveAxis::ALL.into_iter().zip(&self.axes) {
            if let Some(handle) = handle {
                if self.mode != ScaleMode::Combined { emit(ScaleTarget::Axis(axis), ScaleShape::Line(self.origin, handle.tip)); }
                emit(ScaleTarget::Axis(axis), ScaleShape::Quad(handle.cap));
            }
        }
        for (plane, corners) in MovePlane::ALL.into_iter().zip(self.planes) {
            if let Some(corners) = corners { emit(ScaleTarget::Plane(plane), ScaleShape::Quad(corners)); }
        }
    }

    pub fn pick(&self, camera: GizmoCamera, normalized: Vec2) -> Option<ScaleTarget> {
        if !normalized.is_finite() { return None; }
        let cursor = normalized * camera.size * camera.inverse_scale;
        let radius = cursor.distance(self.screen_center);
        if center_hit(radius) {
            return Some(ScaleTarget::Uniform);
        }
        if let Some(axis) = MoveAxis::ALL.into_iter().filter_map(|axis| {
            let point = self.axes[axis.index()].as_ref()?.screen_tip;
            let distance = (cursor - point).abs().max_element();
            (distance <= PICK_PIXELS).then_some((axis, distance))
        }).min_by(|(_, a), (_, b)| a.total_cmp(b)).map(|(axis, _)| axis) {
            return Some(ScaleTarget::Axis(axis));
        }
        for (plane, corners) in MovePlane::ALL.into_iter().zip(self.planes) {
            if corners.and_then(|corners| camera.project_quad(corners)).is_some_and(|quad| quad_contains(quad, cursor)) {
                return Some(ScaleTarget::Plane(plane));
            }
        }
        if self.outer.is_some() && (radius - SCALE_RING_LOGICAL_PIXELS).abs() <= PICK_PIXELS {
            return Some(ScaleTarget::Uniform);
        }
        if self.mode == ScaleMode::Combined { return None; } // 复用移动箭头的主轴拾取区域，只点末端方帽才缩放。
        MoveAxis::ALL.into_iter().filter_map(|axis| {
            let handle = self.axes[axis.index()].as_ref()?;
            let line = handle.screen_tip - self.screen_center;
            let t = (cursor - self.screen_center).dot(line) / line.length_squared();
            let distance = cursor.distance(self.screen_center + line * t);
            ((12.0 / line.length()..=1.0).contains(&t) && distance <= PICK_PIXELS)
                .then_some((ScaleTarget::Axis(axis), distance))
        }).min_by(|(_, a), (_, b)| a.total_cmp(b)).map(|(handle, _)| handle)
    }
}

/// 面对相机的中心等比圆。前景层、骨骼与网格复用相同的线段。
pub fn center_segments(origin: Vec3, right: Vec3, up: Vec3, mut line: impl FnMut(Vec3, Vec3)) {
    let mut last = origin + right;
    for i in 1..=32 {
        let angle = std::f32::consts::TAU * i as f32 / 32.;
        let next = origin + right * angle.cos() + up * angle.sin();
        line(last, next);
        last = next;
    }
}

pub fn drag_factor(
    camera: GizmoCamera, origin: Vec3, basis: Mat3, start: Vec2, cursor: Vec2,
    gesture: ScaleGesture, step: f32, (min, max): (f32, f32),
) -> Option<f32> {
    let size = camera.size * camera.inverse_scale;
    let delta = (cursor - start) * size;
    let target = match gesture {
        ScaleGesture::Handle(target) => target,
        ScaleGesture::ScreenDelta(MoveConstraint::View) => return group_scale_factor(delta, step, min, max),
        ScaleGesture::ScreenDelta(axis) => axis.into(),
    };
    let center = camera.logical_point(origin)?;
    let direction = match target {
        ScaleTarget::Axis(axis) => axis.direction(),
        ScaleTarget::Plane(plane) => plane.axes().map(MoveAxis::direction).into_iter().sum::<Vec3>(),
        ScaleTarget::Uniform => {
            let start_radius = (start * size).distance(center);
            let radial_delta = (cursor * size).distance(center) - start_radius;
            // 同半径转向忽略投影舍入；从圆心发起时以中心圆半径作基准，仍能连续放大。
            if radial_delta.abs() <= 1.0e-4 { return constrain_scale_factor(1.0, 0.0, min, max); }
            return constrain_scale_factor(1.0 + radial_delta / start_radius.max(UNIFORM_SCALE_RADIUS), step, min, max);
        }
    };
    let tip = origin + basis * direction * camera.handle_length(origin)?;
    let projected = camera.logical_point(tip)? - center;
    // 组合方帽位于普通杆长之外。只给无拾取的键盘约束补验可见性，已命中方帽或平面按其方向拖动。
    if matches!(gesture, ScaleGesture::ScreenDelta(_)) && projected.length() < MIN_AXIS_PIXELS { return None; }
    group_scale_factor(Vec2::new(delta.dot(projected.try_normalize()?), 0.0), step, min, max)
}
