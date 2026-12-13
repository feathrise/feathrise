//! 视口共用的三维手柄。选区只提供中心、缩放基和可用操作，组合工具按实际命中锁定通道。

use super::{*, scale::{ScaleGizmo, ScaleMode, ScaleTarget}};
use feathrise_editor_core::viewport::ViewportMode;
use feathrise_author_tools::{AUTHOR_PLANE_INNER_FRACTION, AUTHOR_PLANE_OUTER_FRACTION};

/// 对象、网格和动画姿势共用手柄。只由选区决定是否能旋转或缩放。
#[derive(Clone, Copy)]
pub struct TransformHandles {
    pub mode: ViewportMode,
    pub rotate: bool,
    pub scale: bool,
}

impl TransformHandles {
    pub fn shows(self, tool: ViewportMode) -> bool {
        self.mode.accepts_transform(tool) && match tool {
            ViewportMode::Rotate => self.rotate,
            ViewportMode::Scale => self.scale,
            _ => true,
        }
    }
}

impl From<ViewportMode> for TransformHandles {
    fn from(mode: ViewportMode) -> Self {
        Self { mode, rotate: true, scale: true }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransformHandle {
    Axis(MoveAxis),
    Plane(MovePlane),
    Rotate(MoveConstraint),
    Scale(ScaleTarget),
}

impl TransformHandle {
    /// 使用按下时的投影和局部缩放基，屏幕位移不足两像素不应意外插帧。
    pub fn drag(self, camera: GizmoCamera, origin: Vec3, basis: Mat3, start: Vec2, cursor: Vec2,
        snapping: EditorSnapSettings, control: bool) -> Option<TransformDelta> {
        if ((cursor - start) * camera.size * camera.inverse_scale).length_squared() <= 4.0 { return None; }
        match self {
            Self::Axis(axis) => drag_delta(MeshEditTool::Move, camera, start, cursor, origin,
                constraint(axis), snapping, control).ok(),
            Self::Plane(plane) => {
                let point = |at| plane_point(camera.ray(at)?, origin, plane.normal());
                let snap = snapping.translation_snap(control, origin.to_array());
                let position = translation_position(origin, point(cursor)? - point(start)?,
                    |axis| axis != plane.normal(), snap.mode, if snap.active() { snap.step() } else { 0.0 })?;
                Some(TransformDelta::Move(position - origin))
            }
            Self::Rotate(axis) => drag_delta(MeshEditTool::Rotate, camera, start, cursor, origin,
                axis, snapping, control).ok(),
            Self::Scale(target) => {
                let step = if snapping.active(control) { snapping.scale_factor } else { 0.0 };
                scale::drag_factor(camera, origin, basis, start, cursor, scale::ScaleGesture::Handle(target),
                    step, (f32::MIN_POSITIVE, f32::MAX)).map(TransformDelta::Scale)
            }
        }
    }

    pub fn mode(self) -> ViewportMode {
        match self {
            Self::Axis(_) | Self::Plane(_) => ViewportMode::Move,
            Self::Rotate(_) => ViewportMode::Rotate,
            Self::Scale(_) => ViewportMode::Scale,
        }
    }
}

impl TransformHandles {
    /// 方帽和外侧缩放平面优先于轴杆，最后拾取旋转环。受限对象由宿主提供单独的偏航环。
    pub fn pick(self, camera: GizmoCamera, origin: Vec3, basis: Mat3, cursor: Vec2,
        horizontal: bool, yaw_only: bool, local: bool) -> Option<TransformHandle> {
        if !horizontal && self.shows(ViewportMode::Scale) {
            let target = if local {
                let mode = if self.mode == ViewportMode::Transform { ScaleMode::Combined } else { ScaleMode::Full };
                ScaleGizmo::new(camera, origin, basis, mode).and_then(|gizmo| gizmo.pick(camera, cursor))
            } else {
                scale::pick_center(camera, origin, cursor).then_some(ScaleTarget::Uniform)
            };
            if let Some(target) = target { return Some(TransformHandle::Scale(target)); }
        }
        if self.shows(ViewportMode::Move)
            && let Some(handle) = pick_move(camera, origin, cursor, horizontal, local)
        {
            return Some(handle);
        }
        if yaw_only || !local || !self.shows(ViewportMode::Rotate) { return None; }
        pick_transform_handle(MeshEditTool::Rotate, camera, origin, cursor).map(TransformHandle::Rotate)
    }
}

pub fn pick_move(camera: GizmoCamera, origin: Vec3, normalized: Vec2, horizontal: bool, local: bool) -> Option<TransformHandle> {
    if !normalized.is_finite() { return None; }
    let length = camera.handle_length(origin)?;
    let cursor = normalized * camera.size * camera.inverse_scale;
    let planes = if horizontal || !local { &MovePlane::ALL[..1] } else { &MovePlane::ALL };
    if let Some(plane) = planes.iter().copied().find(|plane| {
        camera.project_quad(move_plane_corners(origin, length, *plane))
            .is_some_and(|quad| quad_contains(quad, cursor))
    }) {
        return Some(TransformHandle::Plane(plane)); // 方框内部优先于邻轴的拾取容差。
    }
    pick_move_axis(camera, origin, normalized, |axis| !horizontal || axis != MoveAxis::Y)
        .map(TransformHandle::Axis)
}

pub fn move_plane_corners(origin: Vec3, length: f32, plane: MovePlane) -> [Vec3; 4] {
    plane_corners_along(origin, plane.axes().map(MoveAxis::direction),
        length * AUTHOR_PLANE_INNER_FRACTION, length * AUTHOR_PLANE_OUTER_FRACTION)
}

pub fn plane_point(ray: Ray3d, origin: Vec3, normal: MoveAxis) -> Option<Vec3> {
    let index = normal.index();
    let mut point = point_on_plane(ray, origin, normal.direction(), 0.0001)?;
    point[index] = origin[index];
    point.is_finite().then_some(point)
}

pub fn node_scale_basis(parent: Mat4, pose: Transform) -> Mat3 {
    let axis = |direction| parent.transform_vector3(pose.rotation * direction).normalize_or_zero();
    Mat3::from_cols(axis(Vec3::X), axis(Vec3::Y), axis(Vec3::Z))
}
