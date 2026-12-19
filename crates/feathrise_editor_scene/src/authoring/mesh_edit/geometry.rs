//! 点边面交互使用的世界空间投影工具。

pub(super) use super::mesh_geometry::*;
pub(super) use super::transform_math::rotation_delta;
use super::{selection::MeshSelection, types::MoveConstraint};
use crate::viewport::placement_move::MoveCamera;
use bevy::prelude::*;

pub(super) fn selection_center(vertices: &[Vec3], selected: &MeshSelection) -> Option<Vec3> {
    let mut sum = bevy::math::DVec3::ZERO;
    let mut count = 0;
    for index in selected.iter() {
        sum += vertices.get(index)?.as_dvec3();
        count += 1;
    }
    (count > 0).then(|| (sum / f64::from(count)).as_vec3())
}

pub(super) fn constraint_point(camera: MoveCamera, cursor: Vec2, origin: Vec3, constraint: MoveConstraint) -> Option<Vec3> {
    feathrise_editor_animation_model::gizmo::constraint_point(*camera, cursor, origin, constraint)
}
