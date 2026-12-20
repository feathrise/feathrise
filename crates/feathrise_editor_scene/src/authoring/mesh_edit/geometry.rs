//! 点边面交互使用的世界空间投影工具。

pub(super) use super::mesh_geometry::*;
pub(super) use super::transform_math::rotation_delta;
use super::{selection::MeshSelection, types::MoveConstraint};
use crate::viewport::placement_move::MoveCamera;
use bevy::prelude::*;

#[cfg(test)]
pub(super) fn selection_center(vertices: &[Vec3], selected: &MeshSelection) -> Option<Vec3> {
    selection_center_checked(vertices, selected, &Default::default()).expect("即时支点没有取消来源")
}

pub(super) fn selection_center_checked(vertices: &[Vec3], selected: &MeshSelection, cancel: &std::sync::atomic::AtomicBool)
    -> Result<Option<Vec3>, String> {
    let mut sum = bevy::math::DVec3::ZERO;
    for index in selected.iter() {
        super::jobs::check_cancel(cancel)?;
        let Some(vertex) = vertices.get(index) else { return Ok(None); };
        sum += vertex.as_dvec3();
    }
    Ok((!selected.is_empty()).then(|| (sum / selected.len() as f64).as_vec3()))
}

pub(super) fn constraint_point(camera: MoveCamera, cursor: Vec2, origin: Vec3, constraint: MoveConstraint) -> Option<Vec3> {
    feathrise_editor_animation_model::gizmo::constraint_point(*camera, cursor, origin, constraint)
}
