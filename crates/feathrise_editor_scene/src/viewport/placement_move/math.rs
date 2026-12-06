//! 固定三轴和平面的绘制与拾取共用实际编辑相机，不扫描场景。

use super::super::systems::editor_camera_pose;
use super::types::{MoveAxis, MoveHandle, MovePlane};
use crate::resources::{SceneEditorState, SceneEditorViewportState};
use bevy::prelude::*;
use feathrise_editor_animation_model::gizmo::{self, GizmoCamera, plane_corners_along, quad_contains};

const PLANE_INNER_FRACTION: f32 = feathrise_author_tools::AUTHOR_PLANE_INNER_FRACTION;
const PLANE_OUTER_FRACTION: f32 = feathrise_author_tools::AUTHOR_PLANE_OUTER_FRACTION; // 约26逻辑像素的方框，靠近原点但避开两根轴。

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct MoveCamera(GizmoCamera);

impl std::ops::Deref for MoveCamera {
    type Target = GizmoCamera;

    fn deref(&self) -> &GizmoCamera {
        &self.0
    }
}

impl MoveCamera {
    pub(crate) fn from_projection(
        projection: &Projection,
        transform: &GlobalTransform,
        size: Vec2,
        inverse_scale: f32,
    ) -> Option<Self> {
        GizmoCamera::from_projection(projection, transform, size, inverse_scale).map(Self)
    }

    pub(crate) fn new(
        editor: &SceneEditorState,
        viewport: &SceneEditorViewportState,
        inverse_scale: f32,
    ) -> Option<Self> {
        let size = viewport.render_size.as_vec2();
        if !size.is_finite()
            || size.min_element() < 1.0
            || !inverse_scale.is_finite()
            || inverse_scale <= 0.0
        {
            return None;
        }
        let (projection, transform) = editor_camera_pose(editor.orthographic, viewport);
        GizmoCamera::from_view(projection, transform.to_matrix(), size, inverse_scale).map(Self)
    }

    /// 绘制和拾取共用同一四角与退化门；侧着看时不能保留难以点击的细线平面。
    pub(crate) fn plane_quad(self, origin: Vec3, length: f32) -> Option<[Vec2; 4]> {
        self.project_quad(plane_corners(origin, length))
    }

    pub(crate) fn pick_handle(
        self,
        origin: Vec3,
        normalized: Vec2,
        building: bool,
    ) -> Option<MoveHandle> {
        self.pick_move_planes(origin, normalized, building, &[MovePlane::Xz])
    }

    pub(crate) fn pick_mesh_move(self, origin: Vec3, normalized: Vec2, building: bool) -> Option<MoveHandle> {
        let planes = if building { &MovePlane::ALL[..1] } else { &MovePlane::ALL };
        self.pick_move_planes(origin, normalized, building, planes)
    }

    fn pick_move_planes(self, origin: Vec3, normalized: Vec2, building: bool, planes: &[MovePlane]) -> Option<MoveHandle> {
        if !normalized.is_finite() {
            return None;
        }
        let length = self.handle_length(origin)?;
        let cursor = normalized * self.size * self.inverse_scale;
        if let Some(plane) = planes.iter().copied().find(|plane| {
            self.project_quad(move_plane_corners(origin, length, *plane))
                .is_some_and(|quad| quad_contains(quad, cursor))
        }) {
            return Some(MoveHandle::from(plane)); // 实际方框内部优先于邻轴的宽拾取容差。
        }
        gizmo::pick_move_axis(*self, origin, normalized, |axis| !building || axis != MoveAxis::Y)
            .map(MoveHandle::Axis)
    }

    /// 单轴作者对象只拾取实际画出的轴，不能让隐藏的XYZ或XZ平面抢走水位手柄。
    pub(crate) fn picks_axis(self, origin: Vec3, normalized: Vec2, axis: MoveAxis) -> bool {
        gizmo::pick_move_axis(*self, origin, normalized, |allowed| allowed == axis).is_some()
    }
}

pub(crate) fn plane_corners(origin: Vec3, length: f32) -> [Vec3; 4] {
    move_plane_corners(origin, length, MovePlane::Xz)
}

pub(super) fn move_plane_corners(origin: Vec3, length: f32, plane: MovePlane) -> [Vec3; 4] {
    plane_corners_along(origin, plane.axes().map(MoveAxis::direction), length * PLANE_INNER_FRACTION, length * PLANE_OUTER_FRACTION)
}

/// 平面冻结在按下的模型根，交点差只传给两个允许轴。
/// 普通对象的起拖与采样共用投影、两像素容差和坐标吸附。对象类型只解释采样结果。
pub(crate) struct MoveSample {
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
        if self.moved && handle.mode() == crate::viewport::modes::ViewportMode::Move {
            handle_translation_mode(origin, self.point - start_point, handle,
                if snap.active() { snap.step() } else { 0.0 }, snap.mode)
        } else {
            Some(origin)
        }
    }
}

pub(crate) fn handle_point(ray: Ray3d, origin: Vec3, handle: MoveHandle) -> Option<Vec3> {
    match handle {
        MoveHandle::Axis(axis) => gizmo::point_on_axis(ray, origin, axis),
        MoveHandle::XyPlane => plane_point(ray, origin, MoveAxis::Z),
        MoveHandle::XzPlane | MoveHandle::RotationY => plane_point(ray, origin, MoveAxis::Y),
        MoveHandle::YzPlane => plane_point(ray, origin, MoveAxis::X),
        _ => Some(origin), // 通用旋转环和缩放直接处理屏幕光标。
    }
}

fn plane_point(ray: Ray3d, origin: Vec3, normal: MoveAxis) -> Option<Vec3> {
    let index = normal.index();
    let mut point = gizmo::point_on_plane(ray, origin, normal.direction(), 0.0001)?;
    point[index] = origin[index];
    point.is_finite().then_some(point)
}

pub(crate) fn handle_translation(
    origin: Vec3,
    delta: Vec3,
    handle: MoveHandle,
    grid: f32,
) -> Option<Vec3> {
    handle_translation_mode(origin, delta, handle, grid, feathrise_editor_core::EditorSnapMode::WorldGrid)
}

/// 固定步长以按下时原点为相位，网格点以世界零点为相位；容器不裁切有限世界位置。
pub(crate) fn handle_translation_mode(
    origin: Vec3, delta: Vec3, handle: MoveHandle, grid: f32,
    mode: feathrise_editor_core::EditorSnapMode,
) -> Option<Vec3> {
    gizmo::translation_position(origin, delta, |axis| handle.moves_axis(axis), mode, grid)
}

#[cfg(test)]
pub(crate) use feathrise_editor_animation_model::gizmo::axis_scalar;
