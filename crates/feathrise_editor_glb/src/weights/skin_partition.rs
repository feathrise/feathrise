//! 调权草稿与公共 GLB 分片编码之间的薄适配。

use super::{asset::Document, influences::checked};
use crate::files::active;
use feathrise_editor_animation_model::data::{
    GlbAuthorSkinParts, GlbSkinPart, GlbSkinPartition, GlbStructure, GlbWideWeights,
};
use feathrise_editor_glb_model::{
    joint_palette::{PaletteDraw, PaletteProjection, PrimitiveInput, Topology, partition, partition_preserving},
    weights::{Skin, VertexWeights},
};
use std::{collections::BTreeMap, sync::{Arc, atomic::AtomicBool}};

pub(crate) struct WideRows {
    primitive: usize,
    count: usize,
    bytes: Vec<u8>,
}

impl WideRows {
    pub(crate) fn encode(primitive: usize, weights: &[VertexWeights], joint_count: usize, cancel: &AtomicBool) -> Result<Self, String> {
        let size = weights.len().checked_mul(32).ok_or("全部作者权重长度溢出")?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(size).map_err(|_| "无法分配全部作者权重")?;
        for block in weights.chunks(4096) {
            active(cancel)?;
            for row in block {
                validate_row(row, joint_count)?;
                for joint in row.joints {
                    let joint = u32::try_from(joint).map_err(|_| "作者关节槽超出 GLB 可表示范围")?;
                    bytes.extend(joint.to_le_bytes());
                }
                for weight in row.weights {
                    bytes.extend(weight.to_le_bytes());
                }
            }
        }
        Ok(Self { primitive, count: weights.len(), bytes })
    }

    pub(crate) fn as_glb(&self) -> GlbWideWeights<'_> {
        GlbWideWeights { primitive: self.primitive, count: self.count, influence_sets: 1, bytes: &self.bytes }
    }
}

pub(crate) fn glb_parts<'a>(draws: &'a [PaletteDraw], cancel: &AtomicBool) -> Result<Vec<GlbSkinPart<'a>>, String> {
    let mut parts = Vec::new();
    parts.try_reserve_exact(draws.len()).map_err(|_| "无法分配蒙皮分片目录")?;
    for draw in draws {
        active(cancel)?;
        let mode = match draw.topology {
            Topology::Points => 0,
            Topology::Lines => 1,
            Topology::Triangles => 4,
            _ => return Err("分片输出不是 glTF 列表拓扑".into()),
        };
        parts.push(GlbSkinPart { primitive: draw.source_primitive, mode, vertices: &draw.vertices,
            indices: &draw.indices, elements: &draw.primitives, joints: &draw.joints,
            local_joints: &draw.local_joints });
    }
    Ok(parts)
}

pub(super) fn validate_row(row: &VertexWeights, joint_count: usize) -> Result<(), String> {
    if checked(row.joints, row.weights, joint_count).is_none()
        || (row.weights.iter().sum::<f32>() - 1.0).abs() > 1e-4
    {
        return Err("草稿含无效关节或非归一化权重".into());
    }
    Ok(())
}

pub(super) struct PartitionDraft {
    node: usize,
    mesh: usize,
    skin: Arc<Skin>,
    rows: Vec<WideRows>,
    geometry: PaletteProjection,
}

impl PartitionDraft {
    pub(super) fn prepare(
        doc: &Document, draft: &[Arc<[VertexWeights]>], sources: &[usize],
        previous: Option<&GlbAuthorSkinParts<'_>>, cancel: &AtomicBool,
    ) -> Result<Self, String> {
        let first = &doc.surfaces[*sources.first().ok_or("缺少原蒙皮图元")?].info;
        let mut inputs = Vec::new();
        let mut rows_by_primitive = BTreeMap::new();
        let mut rows = Vec::new();
        for &surface in sources {
            active(cancel)?;
            let source = &doc.surfaces[surface];
            let weights = &draft[surface];
            let primitive = source.info.primitive;
            inputs.push(PrimitiveInput { source: primitive, topology: Topology::Triangles,
                vertex_count: weights.len(), indices: source.source_indices(), restart: None,
                slots_per_vertex: 4 });
            if rows_by_primitive.insert(primitive, weights.as_ref()).is_some() {
                return Err("原蒙皮图元重复".into());
            }
            rows.push(WideRows::encode(primitive, weights, first.skin.joints.len(), cancel)?);
        }
        // JOINTS 访问器使用 u16。限制单片的局部槽，所有原始关节和未引用顶点仍保留。
        let influence = |primitive: usize, vertex: usize, slot: usize| {
            let row = rows_by_primitive.get(&primitive)?.get(vertex)?;
            Some((row.joints[slot], row.weights[slot]))
        };
        let mut ends = BTreeMap::<usize, Vec<usize>>::new();
        if let Some(previous) = previous {
            for part in &previous.parts {
                active(cancel)?;
                let count = part.elements.len() / 4;
                let end = part.author_element(count.checked_sub(1).ok_or("旧分片没有基本元")?)
                    .ok_or("旧分片基本元映射无效")? as usize;
                ends.entry(part.primitive).or_default().push(end.checked_add(1).ok_or("旧分片边界溢出")?);
            }
        }
        // 优先沿用已验证的基本元分组，只有确实装不下新影响时才改变外部可见的分片身份。
        let preserved = if previous.is_some() {
            partition_preserving(&inputs, first.skin.joints.len(), usize::from(u16::MAX) + 1,
                cancel, &ends, influence)?
        } else { None };
        let geometry = match preserved {
            Some(geometry) => geometry,
            None => partition(&inputs, first.skin.joints.len(), usize::from(u16::MAX) + 1, cancel, influence)?,
        };
        Ok(Self { node: first.node, mesh: first.mesh, skin: first.skin.clone(), rows, geometry })
    }
}

pub(super) fn apply(
    target: &mut GlbStructure, drafts: &[PartitionDraft], cancel: &AtomicBool,
) -> Result<(), String> {
    if drafts.is_empty() { return Ok(()); }
    let mut weights = Vec::new();
    let mut parts = Vec::new();
    for draft in drafts {
        active(cancel)?;
        weights.push(draft.rows.iter().map(WideRows::as_glb).collect::<Vec<_>>());
        parts.push(glb_parts(&draft.geometry.draws, cancel)?);
    }
    let requests = drafts.iter().zip(&weights).zip(&parts).map(|((draft, weights), parts)| {
        GlbSkinPartition { node: draft.node, mesh: draft.mesh, skin: draft.skin.index,
            inverse_bindposes: &draft.skin.inverse_bindposes, weights, parts }
    }).collect::<Vec<_>>();
    target.replace_partitioned_skin_weights(&requests, cancel)
}

pub(super) fn author_rows(
    source: GlbWideWeights<'_>, joint_count: usize, cancel: &AtomicBool,
) -> Result<Arc<[VertexWeights]>, String> {
    if source.influence_sets != 1 { return Err("当前权重编辑只支持一组骨骼影响".into()); }
    let mut rows = Vec::new();
    rows.try_reserve_exact(source.count).map_err(|_| "无法分配原顶点权重")?;
    for (index, row) in source.bytes.chunks_exact(32).enumerate() {
        if index % 4096 == 0 { active(cancel)?; }
        let read = |offset| row[offset..offset + 4].try_into().expect("作者行已验证长度");
        let joints = std::array::from_fn(|slot| u32::from_le_bytes(read(slot * 4)) as usize);
        let weights = std::array::from_fn(|slot| f32::from_le_bytes(read(16 + slot * 4)));
        rows.push(checked(joints, weights, joint_count).ok_or("原作者权重或关节索引无效")?);
    }
    if rows.len() != source.count { return Err("作者权重顶点数已变化".into()); }
    Ok(rows.into())
}
