//! 原生网格操作共用的图元快照和写入。入口各自核对文件归属与作者配方，
//! 位置、拓扑、派生属性和共享网格的写时复制均由同一结构事务完成。

use bevy::prelude::{Mat3, Vec3};
use feathrise_editor_animation_model::data::{
    GlbStructure, PrimitivePositionEdit, PrimitivePositionTransform, PrimitiveTopologyEdit, VertexSource,
};
use std::sync::{Arc, atomic::AtomicBool};

/// 按原图元身份冻结位置和拓扑，供场景、独立 GLB 使用同一原生网格事务。
#[derive(Clone)]
pub(crate) struct SourcePrimitivePositionEdit {
    pub(crate) primitive: usize,
    pub(crate) expected_positions: Arc<[Vec3]>,
    pub(crate) expected_indices: Arc<[u32]>,
    pub(crate) positions: Arc<[Vec3]>,
    pub(crate) local_linear: Mat3,
    pub(crate) affected: Arc<[u32]>,
    pub(crate) mirrored: Arc<[u32]>,
    pub(crate) weighted: Arc<[(u32, Mat3)]>,
}

impl SourcePrimitivePositionEdit {
    /// 预览和写入必须以同一组局部变换更新法线、切线和形态偏移。
    pub(crate) fn transform(&self) -> PrimitivePositionTransform<'_> {
        PrimitivePositionTransform {
            primitive: self.primitive, local_linear: self.local_linear,
            affected: &self.affected, mirrored: &self.mirrored, weighted: &self.weighted,
        }
    }
}

/// 拓扑结果保留原图元顶点的来源，用于重建 UV、蒙皮和形态键等原生属性。
#[derive(Clone)]
pub(crate) struct SourcePrimitiveTopologyEdit {
    pub(crate) faces: Arc<[feathrise_editor_animation_model::data::EditFace]>,
    pub(crate) primitive: usize,
    pub(crate) expected_positions: Arc<[Vec3]>,
    pub(crate) expected_indices: Arc<[u32]>,
    pub(crate) vertices: Arc<[VertexSource]>,
    pub(crate) positions: Arc<[Vec3]>,
    pub(crate) indices: Arc<[u32]>,
}

pub(crate) fn apply_positions(document: &mut GlbStructure, node: usize, mesh: usize,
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

pub(crate) fn apply_topology(document: &mut GlbStructure, node: usize, mesh: usize,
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
