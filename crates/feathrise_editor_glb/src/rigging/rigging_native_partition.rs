//! 把新绑骨的宽作者权重交给调权使用的同一个 GLB 分片算法和写出器。

use super::{MeshPart, VertexSkin, active, index_or, list, primitive_indices, reserved};
use crate::weights::skin_partition::{WideRows, glb_parts};
use bevy::{mesh::Indices, prelude::Mat4};
use feathrise_editor_animation_model::data::{GlbSkinPartition, GlbSkinParts, GlbStructure};
use feathrise_editor_glb_model::joint_palette::{PaletteProjection, PrimitiveInput, Topology, partition};
use serde_json::Value;
use std::sync::{Arc, atomic::AtomicBool};

pub(super) struct NewPartition {
    node: usize,
    mesh: usize,
    skin: usize,
    inverse: Vec<Mat4>,
    geometry: PaletteProjection,
    rows: Vec<WideRows>,
}

impl NewPartition {
    pub(super) fn prepare(
        document: &Value,
        binary: &[u8],
        part: &MeshPart,
        skin: usize,
        inverse: Vec<Mat4>,
        weights: &[VertexSkin],
        cancel: &AtomicBool,
    ) -> Result<Self, String> {
        let primitives = list(&document["meshes"][part.mesh], "primitives")?;
        let mut indices = reserved(primitives.len(), "无法分配绑骨分片索引目录")?;
        for primitive in primitives {
            active(cancel)?;
            let decoded = primitive_indices(document, binary, primitive)?.map(|source| {
                let mut data = reserved(source.count, "无法分配绑骨分片原索引")?;
                for entry in 0..source.count {
                    if entry % 4096 == 0 { active(cancel)?; }
                    data.push(source.index_at(entry));
                }
                Ok::<_, String>(Indices::U32(data))
            }).transpose()?;
            indices.push(decoded);
        }
        let mut inputs = reserved(primitives.len(), "无法分配绑骨分片图元")?;
        let mut rows = reserved(primitives.len(), "无法分配绑骨作者权重目录")?;
        for (primitive, (definition, range)) in primitives.iter().zip(&part.primitives).enumerate() {
            active(cancel)?;
            let topology = match index_or(definition, "mode", 4)? {
                4 => Topology::Triangles,
                5 => Topology::TriangleStrip,
                6 => Topology::TriangleFan,
                _ => return Err("绑骨分片需要受检三角形拓扑".into()),
            };
            // 用 GLB 局部索引保持源拓扑和面绕序；求权使用的世界三角可能已经因镜像反转。
            inputs.push(PrimitiveInput { source: primitive, topology, vertex_count: range.len(),
                indices: indices[primitive].as_ref(), restart: None, slots_per_vertex: 4 });
            rows.push(WideRows::encode(primitive, &weights[range.clone()], inverse.len(), cancel)?);
        }
        let geometry = partition(&inputs, inverse.len(), usize::from(u16::MAX) + 1, cancel,
            |primitive, vertex, slot| {
                let row = weights[part.primitives.get(primitive)?.clone()].get(vertex)?;
                Some((row.joints[slot], row.weights[slot]))
            })?;
        Ok(Self { node: part.node, mesh: part.mesh, skin, inverse, geometry, rows })
    }

    pub(super) fn verify_reopened(&self, authored: &GlbSkinParts<'_>, cancel: &AtomicBool) -> Result<(), String> {
        let actual = authored.nodes.get(&self.node).ok_or("正式绑骨 GLB 缺少分片作者节点")?;
        if actual.mesh != self.mesh || actual.skin != self.skin || actual.weights.len() != self.rows.len()
            || actual.parts.len() != self.geometry.draws.len()
        {
            return Err("正式绑骨 GLB 的作者网格、蒙皮或分片目录变化".into());
        }
        // 作者分片已共用标准几何和局部蒙皮核验。再对照冻结交接的原始关节行，防止共同偏移。
        for row in &self.rows {
            active(cancel)?;
            let expected = row.as_glb();
            let result = actual.weights.get(&expected.primitive).ok_or("正式绑骨 GLB 缺少分片作者行")?;
            if result.count != expected.count || result.influence_sets != expected.influence_sets
                || result.bytes.len() != expected.bytes.len()
            {
                return Err("正式绑骨 GLB 的分片作者行长度变化".into());
            }
            for (a, b) in expected.bytes.chunks(64 * 1024).zip(result.bytes.chunks(64 * 1024)) {
                active(cancel)?;
                if a != b {
                    return Err("正式绑骨 GLB 的分片作者权重变化".into());
                }
            }
        }
        Ok(())
    }
}

pub(super) fn write(
    document: Value,
    source: &[u8],
    additions: &[u8],
    partitions: &[NewPartition],
    cancel: &AtomicBool,
) -> Result<(Value, Arc<[u8]>), String> {
    let mut parts = reserved(partitions.len(), "无法分配绑骨分片列表")?;
    let mut rows = reserved(partitions.len(), "无法分配绑骨作者权重列表")?;
    for binding in partitions {
        parts.push(glb_parts(&binding.geometry.draws, cancel)?);
        let mut weights = reserved(binding.rows.len(), "无法分配绑骨权重行映射")?;
        for row in &binding.rows {
            active(cancel)?;
            weights.push(row.as_glb());
        }
        rows.push(weights);
    }
    let mut requests = reserved(partitions.len(), "无法分配绑骨分片请求")?;
    for ((binding, parts), rows) in partitions.iter().zip(&parts).zip(&rows) {
        active(cancel)?;
        requests.push(GlbSkinPartition { node: binding.node, mesh: binding.mesh, skin: binding.skin,
            inverse_bindposes: &binding.inverse, weights: rows, parts });
    }
    GlbStructure::partition_new_embedded_skins(document, source, additions, &requests, cancel)
}
