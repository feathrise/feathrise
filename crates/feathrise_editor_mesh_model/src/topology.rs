//! 拓扑候选同时携带源角和工作网格，不能用位置重建 UV、蒙皮或形态来源。
use crate::{geometry::WorldMesh, selection::MeshSelection};
use bevy::math::Vec3;
use feathrise_editor_animation_model::data::VertexSource;
use std::sync::Arc;

#[derive(Clone)]
pub struct NativePrimitiveTopology {
    pub faces: Vec<feathrise_editor_animation_model::data::EditFace>,
    pub vertices: Vec<VertexSource>,
    pub positions: Vec<Vec3>,
    pub indices: Vec<u32>,
}

pub struct NativeSubdivision {
    pub primitives: Arc<Vec<NativePrimitiveTopology>>,
    pub mesh: Arc<WorldMesh>,
    pub selected: MeshSelection,
}
