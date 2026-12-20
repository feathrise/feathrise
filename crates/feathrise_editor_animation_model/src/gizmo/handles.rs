//! 视口变换手柄的身份、命中与按下时冻结的移动约束。场景、网格、动画只解释编辑结果。

use crate::gizmo::{
    self, GizmoCamera, MoveAxis, MoveConstraint, MovePlane, RotationRing,
    angle_between_on_axis, snapped_rotation_delta,
    scale::{self, ScaleGesture, ScaleGizmo, ScaleMode, ScaleTarget},
    transform::{TransformHandle, TransformHandles, move_plane_corners, pick_move, plane_point},
};
use bevy::prelude::*;
use feathrise_editor_core::viewport::ViewportMode;

pub const ROTATION_RADIUS_FRACTION: f32 = 0.75;
const ROTATION_MIN_THICKNESS: f32 = 16.0; // 端视圆环折成一条线时无法可靠求水平角。

/// 光照手柄只共享命中身份，属性值与作者事务仍由场景提供。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LightHandle { Range, Inner, Outer }

impl From<TransformHandle> for MoveHandle {
    fn from(handle: TransformHandle) -> Self {
        match handle {
            TransformHandle::Axis(axis) => Self::Axis(axis),
            TransformHandle::Plane(plane) => plane.into(),
            TransformHandle::Rotate(axis) => Self::AnimationRotation(axis),
            TransformHandle::Scale(target) => target.into(),
        }
    }
}

impl From<MovePlane> for MoveHandle {
    fn from(plane: MovePlane) -> Self {
        match plane {
            MovePlane::Xy => Self::XyPlane,
            MovePlane::Xz => Self::XzPlane,
            MovePlane::Yz => Self::YzPlane,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveHandle {
    Axis(MoveAxis),
    XyPlane,
    XzPlane,
    YzPlane,
    RotationY,
    AnimationRotation(MoveConstraint),
    AxisScale(MoveAxis),
    PlaneScale(MovePlane),
    UniformScale,
    Light(LightHandle),
}

impl MoveHandle {
    pub fn moves_axis(self, axis: MoveAxis) -> bool {
        match self {
            Self::Axis(selected) => axis == selected,
            Self::XyPlane => axis != MoveAxis::Z,
            Self::XzPlane => axis != MoveAxis::Y,
            Self::YzPlane => axis != MoveAxis::X,
            _ => false,
        }
    }

    pub fn scales_axis(self, axis: MoveAxis) -> bool {
        match self {
            Self::AxisScale(selected) => axis == selected,
            Self::PlaneScale(plane) => axis != plane.normal(),
            Self::UniformScale => true,
            _ => false,
        }
    }

    pub fn mode(self) -> ViewportMode {
        match self {
            Self::Axis(_) | Self::XyPlane | Self::XzPlane | Self::YzPlane => ViewportMode::Move,
            Self::RotationY | Self::AnimationRotation(_) => ViewportMode::Rotate,
            Self::AxisScale(_) | Self::PlaneScale(_) | Self::UniformScale => ViewportMode::Scale,
            Self::Light(_) => ViewportMode::Select, // 灯具边界在选择和普通变换工具中均可操作。
        }
    }
}

impl From<ScaleTarget> for MoveHandle {
    fn from(target: ScaleTarget) -> Self {
        match target {
            ScaleTarget::Uniform => Self::UniformScale,
            ScaleTarget::Axis(axis) => Self::AxisScale(axis),
            ScaleTarget::Plane(plane) => Self::PlaneScale(plane),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MoveCamera(pub GizmoCamera);

impl std::ops::Deref for MoveCamera {
    type Target = GizmoCamera;

    fn deref(&self) -> &GizmoCamera {
        &self.0
    }
}

impl MoveCamera {
    pub fn from_projection(
        projection: &Projection,
        transform: &GlobalTransform,
        size: Vec2,
        inverse_scale: f32,
    ) -> Option<Self> {
        GizmoCamera::from_projection(projection, transform, size, inverse_scale).map(Self)
    }

    /// 绘制和拾取共用同一四角与退化门；侧着看时不能保留难以点击的细线平面。
    pub fn plane_quad(self, origin: Vec3, length: f32) -> Option<[Vec2; 4]> {
        self.project_quad(plane_corners(origin, length))
    }

    pub fn pick_handle(
        self,
        origin: Vec3,
        normalized: Vec2,
        building: bool,
    ) -> Option<MoveHandle> {
        pick_move(*self, origin, normalized, building, false).map(MoveHandle::from)
    }

    pub fn pick_mesh_move(self, origin: Vec3, normalized: Vec2, building: bool) -> Option<MoveHandle> {
        pick_move(*self, origin, normalized, building, true).map(MoveHandle::from)
    }

    /// 单轴作者对象只拾取实际画出的轴，不能让隐藏的XYZ或XZ平面抢走水位手柄。
    pub fn picks_axis(self, origin: Vec3, normalized: Vec2, axis: MoveAxis) -> bool {
        gizmo::pick_move_axis(*self, origin, normalized, |allowed| allowed == axis).is_some()
    }
}

pub fn plane_corners(origin: Vec3, length: f32) -> [Vec3; 4] {
    move_plane_corners(origin, length, MovePlane::Xz)
}

/// 平面冻结在按下的模型根，交点差只传给两个允许轴。
/// 普通对象的起拖与采样共用投影、两像素容差和坐标吸附。对象类型只解释采样结果。
pub struct MoveSample {
    pub point: Vec3,
    pub moved: bool,
}

impl MoveSample {
    pub fn new(camera: MoveCamera, origin: Vec3, handle: MoveHandle, start: Vec2, cursor: Vec2) -> Option<Self> {
        Some(Self {
            point: handle_point(camera.ray(cursor)?, origin, handle)?,
            moved: ((cursor - start) * camera.size * camera.inverse_scale).length_squared() > 4.0,
        })
    }

    pub fn translation(&self, origin: Vec3, start_point: Vec3, handle: MoveHandle,
        snap: feathrise_editor_core::EditorTranslationSnap) -> Option<Vec3> {
        if self.moved && handle.mode() == ViewportMode::Move {
            handle_translation_mode(origin, self.point - start_point, handle,
                if snap.active() { snap.step() } else { 0.0 }, snap.mode)
        } else {
            Some(origin)
        }
    }
}

pub fn handle_point(ray: Ray3d, origin: Vec3, handle: MoveHandle) -> Option<Vec3> {
    match handle {
        MoveHandle::Axis(axis) => gizmo::point_on_axis(ray, origin, axis),
        MoveHandle::XyPlane => plane_point(ray, origin, MoveAxis::Z),
        MoveHandle::XzPlane | MoveHandle::RotationY => plane_point(ray, origin, MoveAxis::Y),
        MoveHandle::YzPlane => plane_point(ray, origin, MoveAxis::X),
        _ => Some(origin), // 通用旋转环和缩放直接处理屏幕光标。
    }
}

pub fn handle_translation(
    origin: Vec3,
    delta: Vec3,
    handle: MoveHandle,
    grid: f32,
) -> Option<Vec3> {
    handle_translation_mode(origin, delta, handle, grid, feathrise_editor_core::EditorSnapMode::WorldGrid)
}

/// 固定步长以按下时原点为相位，网格点以世界零点为相位；容器不裁切有限世界位置。
pub fn handle_translation_mode(
    origin: Vec3, delta: Vec3, handle: MoveHandle, grid: f32,
    mode: feathrise_editor_core::EditorSnapMode,
) -> Option<Vec3> {
    gizmo::translation_position(origin, delta, |axis| handle.moves_axis(axis), mode, grid)
}

pub fn scale_gizmo(camera: MoveCamera, origin: Vec3, basis: Mat3, combined: bool) -> Option<ScaleGizmo> {
    ScaleGizmo::new(*camera, origin, basis, if combined { ScaleMode::Combined } else { ScaleMode::Full })
}

pub fn scale_drag_factor(camera: MoveCamera, origin: Vec3, basis: Mat3, start: Vec2, cursor: Vec2,
    handle: MoveHandle, step: f32, bounds: (f32, f32)) -> Option<f32> {
    let target = match handle {
        MoveHandle::UniformScale => ScaleTarget::Uniform,
        MoveHandle::AxisScale(axis) => ScaleTarget::Axis(axis),
        MoveHandle::PlaneScale(plane) => ScaleTarget::Plane(plane),
        _ => return None,
    };
    scale::drag_factor(*camera, origin, basis, start, cursor, ScaleGesture::Handle(target), step, bounds)
}

pub fn rotation_ring(camera: MoveCamera, origin: Vec3) -> Option<RotationRing> {
    let radius = camera.handle_length(origin)? * ROTATION_RADIUS_FRACTION;
    RotationRing::new(*camera, origin, MoveConstraint::Y, radius, ROTATION_MIN_THICKNESS)
}

pub fn pick_rotation(camera: MoveCamera, origin: Vec3, normalized: Vec2) -> bool {
    let Some((ring, center)) = rotation_ring(camera, origin).zip(camera.logical_point(origin)) else { return false; };
    ring.hit_distance(normalized * camera.size * camera.inverse_scale, center).is_some()
}

pub fn rotation_yaw(
    before: f32,
    origin: Vec3,
    grabbed: Vec3,
    current: Vec3,
    step_degrees: f32,
) -> Option<f32> {
    let start = (grabbed - origin).xz();
    let end = (current - origin).xz();
    if !before.is_finite()
        || !start.is_finite()
        || !end.is_finite()
        || start.length_squared() <= f32::EPSILON
        || end.length_squared() <= start.length_squared() * 0.0025
    {
        return None;
    } // 接近轴心时方向不确定，保留上次预览但不准松手采用。
    let delta = angle_between_on_axis(Vec3::Y, grabbed - origin, current - origin)?;
    let yaw = before + snapped_rotation_delta(delta.to_degrees(), before, step_degrees);
    yaw.is_finite().then(|| yaw.rem_euclid(360.0)) // 整圈等价；跨±180°不翻转，也不需要积累任务或历史。
}

pub fn pick_placement_handle(
    handles: impl Into<TransformHandles>, camera: MoveCamera, origin: Vec3, basis: Mat3, cursor: Vec2,
    building: bool, yaw_only: bool, local: bool,
) -> Option<MoveHandle> {
    let handles = handles.into();
    if let Some(handle) = handles.pick(*camera, origin, basis, cursor, building, yaw_only, local) {
        return Some(handle.into());
    }
    ((yaw_only || !local) && handles.shows(ViewportMode::Rotate) && pick_rotation(camera, origin, cursor))
        .then_some(MoveHandle::RotationY)
}
