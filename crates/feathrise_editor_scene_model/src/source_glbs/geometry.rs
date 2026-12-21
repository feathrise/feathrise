//! 原生网格操作共用的图元快照和写入。入口各自核对文件归属与作者配方，
//! 位置、拓扑、派生属性和共享网格的写时复制均由同一结构事务完成。

use bevy::prelude::Vec3;
use feathrise_editor_animation_model::data::{
    GlbStructure, PrimitivePositionEdit, PrimitiveTopologyEdit, VertexSource,
};
use std::sync::{Arc, atomic::AtomicBool};

pub use feathrise_editor_mesh_model::SourcePrimitivePositionEdit;

/// 拓扑结果保留原图元顶点的来源，用于重建 UV、蒙皮和形态键等原生属性。
#[derive(Clone)]
pub struct SourcePrimitiveTopologyEdit {
    pub faces: Arc<[feathrise_editor_animation_model::data::EditFace]>,
    pub primitive: usize,
    pub expected_positions: Arc<[Vec3]>,
    pub expected_indices: Arc<[u32]>,
    pub vertices: Arc<[VertexSource]>,
    pub positions: Arc<[Vec3]>,
    pub indices: Arc<[u32]>,
}

pub fn apply_positions(document: &mut GlbStructure, node: usize, mesh: usize,
    edits: &[SourcePrimitivePositionEdit], cancel: &AtomicBool) -> Result<bool, String> {
    let positions: Vec<_> = edits.iter().map(|edit| PrimitivePositionEdit {
        primitive: edit.primitive,
        expected_positions: &edit.expected_positions,
        expected_indices: &edit.expected_indices,
        positions: &edit.positions,
    }).collect();
    let transforms: Vec<_> = edits.iter().map(SourcePrimitivePositionEdit::transform).collect();
    document.replace_mesh_positions_transformed_cancellable(node, mesh, &positions, &transforms, cancel)
}

pub fn apply_topology(document: &mut GlbStructure, node: usize, mesh: usize,
    edits: &[SourcePrimitiveTopologyEdit], cancel: &AtomicBool) -> Result<bool, String> {
    let polygons = edits.iter().flat_map(|edit| edit.faces.iter());
    let edits: Vec<_> = edits.iter().map(|edit| PrimitiveTopologyEdit {
        primitive: edit.primitive,
        expected_positions: &edit.expected_positions,
        expected_indices: &edit.expected_indices,
        vertices: &edit.vertices,
        positions: &edit.positions,
        indices: &edit.indices,
    }).collect();
    document.replace_editable_topology_cancellable(node, mesh, &edits, polygons, cancel)
}
