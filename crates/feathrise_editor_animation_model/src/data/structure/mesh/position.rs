//! 共用建模器的 GLB 顶点坐标事务；原图元属性、节点绑定与其他二进制数据保持不变。

use super::super::{GlbStructure, index_field, list, object_at, push};
use crate::data::writer::append_accessor;
use bevy::prelude::{Mat3, Vec3, Vec4};
use serde_json::json;
use std::{
    collections::{HashMap, HashSet, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
};

#[cfg(test)]
pub(super) mod tests;

/// 一次手势按原图元顶点身份提交；坐标和索引共同冻结，防止迟到结果应用到换代网格。
pub struct PrimitivePositionEdit<'a> {
    pub primitive: usize,
    pub expected_positions: &'a [Vec3],
    pub expected_indices: &'a [u32],
    pub positions: &'a [Vec3],
}

/// 来源于冻结节点坐标系的真实手势；其余顶点保持单位线性变换。
pub struct PrimitivePositionTransform<'a> {
    pub primitive: usize,
    pub local_linear: Mat3,
    pub affected: &'a [u32],
}

impl GlbStructure {
    /// 所选节点的原始图元数；建模器逐图元保留顶点身份，不按坐标焊接 UV 接缝。
    pub fn primitive_count(&self, node: usize) -> Result<usize, String> {
        let mesh = self.node(node)?.mesh.ok_or("所选节点没有网格")?;
        Ok(list(object_at(&self.json, "meshes", mesh)?, "primitives")?.len())
    }

    /// 一次原子提交同一节点的多个图元。其他节点共用网格时先分离网格，不改其几何。
    pub fn replace_mesh_positions(
        &mut self,
        node: usize,
        expected_mesh: usize,
        edits: &[PrimitivePositionEdit<'_>],
    ) -> Result<bool, String> {
        self.replace_mesh_positions_impl(node, expected_mesh, edits, None)
    }

    /// 显式传入手势线性部分，精确映射法线、切线及每个形态目标。
    pub fn replace_mesh_positions_transformed(
        &mut self,
        node: usize,
        expected_mesh: usize,
        edits: &[PrimitivePositionEdit<'_>],
        transforms: &[PrimitivePositionTransform<'_>],
    ) -> Result<bool, String> {
        self.replace_mesh_positions_impl(node, expected_mesh, edits, Some(transforms))
    }

    fn replace_mesh_positions_impl(
        &mut self,
        node: usize,
        expected_mesh: usize,
        edits: &[PrimitivePositionEdit<'_>],
        transforms: Option<&[PrimitivePositionTransform<'_>]>,
    ) -> Result<bool, String> {
        let mesh_index = self.node(node)?.mesh.ok_or("所选节点没有网格")?;
        if mesh_index != expected_mesh {
            return Err("所选节点的网格已改变，请重新开始编辑".into());
        }
        let original_mesh = object_at(&self.json, "meshes", mesh_index)?;
        let primitives = list(original_mesh, "primitives")?;
        let mut transform_by_primitive = HashMap::new();
        if let Some(transforms) = transforms {
            if transforms.len() != edits.len() {
                return Err("每个图元必须提供对应的手势变换".into());
            }
            for transform in transforms {
                let determinant = transform.local_linear.determinant();
                if !transform.local_linear.is_finite() || !determinant.is_finite()
                    || determinant == 0.0 || !transform.local_linear.inverse().is_finite()
                {
                    return Err("网格手势线性变换必须有限且可逆".into());
                }
                if transform_by_primitive.insert(transform.primitive, transform).is_some() {
                    return Err("同一图元不能重复提供手势变换".into());
                }
            }
        }
        let mut seen = HashSet::new();
        let mut changed = Vec::new();
        for edit in edits {
            if !seen.insert(edit.primitive) {
                return Err("同一图元不能在一笔网格变换中重复提交".into());
            }
            let primitive = primitives.get(edit.primitive).ok_or("所选图元已改变")?;
            let (positions, indices) = self.primitive_geometry(node, edit.primitive)?;
            if !same_positions(&positions, edit.expected_positions)
                || indices != edit.expected_indices
            {
                return Err("所选图元的顶点或拓扑已改变，请重新开始编辑".into());
            }
            if edit.positions.len() != positions.len()
                || edit.positions.iter().any(|point| !point.is_finite())
            {
                return Err("网格变换后的顶点数量或坐标无效".into());
            }
            let positions_changed = !same_positions(&positions, edit.positions);
            let transform = transform_by_primitive.get(&edit.primitive).copied();
            if transforms.is_some() && transform.is_none() {
                return Err("图元缺少手势线性变换".into());
            }
            if let Some(transform) = transform {
                let mut affected = HashSet::new();
                for &vertex in transform.affected {
                    if vertex as usize >= positions.len() || !affected.insert(vertex as usize) {
                        return Err("图元手势顶点索引越界或重复".into());
                    }
                }
                if positions.iter().zip(edit.positions).enumerate().any(|(index, (old, next))| {
                    !affected.contains(&index) && old.to_array().map(f32::to_bits) != next.to_array().map(f32::to_bits)
                }) {
                    return Err("未受手势影响的顶点位置发生改变".into());
                }
            } else if positions_changed && !super::frames::same_translation(&positions, edit.positions)
                && (primitive["attributes"].get("NORMAL").is_some()
                    || primitive["attributes"].get("TANGENT").is_some()
                    || primitive.get("targets").is_some())
            {
                return Err("顶点变形缺少真实手势，无法安全更新方向或形态目标".into());
            }
            let linear_effect = transform.is_some_and(|value| value.local_linear != Mat3::IDENTITY && !value.affected.is_empty());
            if positions_changed || linear_effect {
                let source = index_field(&primitive["attributes"], "POSITION")?;
                let accessor = object_at(&self.json, "accessors", source)?;
                if positions_changed && accessor
                    .get("extensions")
                    .and_then(|value| value.as_object())
                    .is_some_and(|value| !value.is_empty())
                {
                    return Err("位置访问器包含未知扩展，无法安全替换数据".into());
                }
                changed.push((
                    edit.primitive,
                    source,
                    edit.expected_positions,
                    edit.positions,
                    transform,
                    positions_changed,
                ));
            }
        }
        if changed.is_empty() {
            return Ok(false);
        }
        let shared = list(&self.json, "nodes")?
            .iter()
            .filter(|node| node["mesh"].as_u64() == Some(mesh_index as u64))
            .take(2)
            .count()
            == 2;
        let mut mesh = original_mesh.clone();
        let mut draft = self.json.clone();
        let mut output = self.append_output()?;
        let mut binary = &mut output.bytes;
        let mut replacements: HashMap<(usize, u64), Vec<(&[Vec3], usize)>> = HashMap::new();
        let mut output_changed = false;
        for (primitive, source, before, positions, transform, positions_changed) in changed {
            if positions_changed {
            output_changed = true;
            let key = (source, position_hash(positions));
            let replacement = if let Some((_, index)) =
                replacements.get(&key).and_then(|candidates| {
                    candidates
                        .iter()
                        .find(|(previous, _)| same_positions(previous, positions))
                }) {
                *index
            } else {
                let mut values = Vec::new();
                values
                    .try_reserve_exact(positions.len().checked_mul(3).ok_or("网格顶点数量过大")?)
                    .map_err(|_| "无法为网格顶点分配缓冲")?;
                let (mut min, mut max) =
                    (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
                for &point in positions {
                    values.extend_from_slice(&point.to_array());
                    min = min.min(point);
                    max = max.max(point);
                }
                let index = append_accessor(&mut draft, &mut binary, &values, 3, false)?;
                // 量化或稀疏源写为 FLOAT 时，格式字段必须使用新访问器，不能沿用旧布局。
                let accessor = object_at(&self.json, "accessors", source)?;
                let replacement = &mut draft["accessors"][index];
                replacement["min"] = json!(min.to_array());
                replacement["max"] = json!(max.to_array());
                for key in ["name", "extras"] {
                    if let Some(value) = accessor.get(key) {
                        replacement[key] = value.clone();
                    }
                }
                replacements
                    .entry(key)
                    .or_default()
                    .push((positions, index));
                index
            };
            mesh["primitives"][primitive]["attributes"]["POSITION"] = json!(replacement);
            }
            let Some(transform) = transform.filter(|value| value.local_linear != Mat3::IDENTITY && !value.affected.is_empty()) else {
                continue;
            };
            let attributes = &primitives[primitive]["attributes"];
            let mut normals = self
                .read_frames(attributes, "NORMAL", before.len(), 3)?
                .map(|values| {
                    values
                        .chunks_exact(3)
                        .map(Vec3::from_slice)
                        .collect::<Vec<_>>()
                });
            let mut tangents = self
                .read_frames(attributes, "TANGENT", before.len(), 4)?
                .map(|values| {
                    values
                        .chunks_exact(4)
                        .map(Vec4::from_slice)
                        .collect::<Vec<_>>()
                });
            let original_normals = normals.clone();
            let original_tangents = tangents.clone();
            let mut targets = self.read_morph_frames(&primitives[primitive], before.len())?;
            let original_targets = targets.iter().map(|target| (target.position.clone(), target.normal.clone(), target.tangent.clone())).collect::<Vec<_>>();
            super::frames::transform_frames(transform.local_linear, transform.affected, &mut normals, &mut tangents, &mut targets)?;
            for (target_index, (target, (old_position, old_normal, old_tangent))) in targets.into_iter().zip(original_targets).enumerate() {
                    if let (Some((_, old)), Some((source, next))) = (old_position, target.position) {
                        if !same_positions(&old, &next) {
                            output_changed = true;
                            let values = next.iter().flat_map(|value| value.to_array()).collect::<Vec<_>>();
                            let bounds = object_at(&self.json, "accessors", source)?.get("min").is_some();
                            let index = self.append_float_attribute(&mut draft, &mut binary, source, &values, 3, bounds)?;
                            mesh["primitives"][primitive]["targets"][target_index]["POSITION"] = json!(index);
                        }
                    }
                    if let (Some((_, old)), Some((source, next))) = (old_normal, target.normal) {
                        if !same_positions(&old, &next) {
                            output_changed = true;
                            let values = next
                                .iter()
                                .flat_map(|value| value.to_array())
                                .collect::<Vec<_>>();
                            let index = self.append_frame_accessor(
                                &mut draft,
                                &mut binary,
                                source,
                                &values,
                                3,
                            )?;
                            mesh["primitives"][primitive]["targets"][target_index]["NORMAL"] =
                                json!(index);
                        }
                    }
                    if let (Some((_, old)), Some((source, next))) = (old_tangent, target.tangent) {
                        if !same_positions(&old, &next) {
                            output_changed = true;
                            let values = next
                                .iter()
                                .flat_map(|value| value.to_array())
                                .collect::<Vec<_>>();
                            let index = self.append_frame_accessor(
                                &mut draft,
                                &mut binary,
                                source,
                                &values,
                                3,
                            )?;
                            mesh["primitives"][primitive]["targets"][target_index]["TANGENT"] =
                                json!(index);
                        }
                    }
            }
            if let (Some(old), Some(next)) = (original_normals, normals) {
                if !same_positions(&old, &next) {
                    output_changed = true;
                    let source = index_field(attributes, "NORMAL")?;
                    let values = next
                        .iter()
                        .flat_map(|value| value.to_array())
                        .collect::<Vec<_>>();
                    let index =
                        self.append_frame_accessor(&mut draft, &mut binary, source, &values, 3)?;
                    mesh["primitives"][primitive]["attributes"]["NORMAL"] = json!(index);
                }
            }
            if let (Some(old), Some(next)) = (original_tangents, tangents) {
                if old
                    .iter()
                    .zip(&next)
                    .any(|(a, b)| a.to_array().map(f32::to_bits) != b.to_array().map(f32::to_bits))
                {
                    output_changed = true;
                    let source = index_field(attributes, "TANGENT")?;
                    let values = next
                        .iter()
                        .flat_map(|value| value.to_array())
                        .collect::<Vec<_>>();
                    let index =
                        self.append_frame_accessor(&mut draft, &mut binary, source, &values, 4)?;
                    mesh["primitives"][primitive]["attributes"]["TANGENT"] = json!(index);
                }
            }
        }
        if !output_changed {
            return Ok(false);
        }
        if shared {
            let replacement = list(&draft, "meshes")?.len();
            push(&mut draft, "meshes", mesh);
            draft["nodes"][node]["mesh"] = json!(replacement);
        } else {
            draft["meshes"][mesh_index] = mesh;
        }
        self.adopt_output(draft, output)?;
        Ok(true)
    }

    fn read_frames(
        &self,
        attributes: &serde_json::Value,
        name: &str,
        count: usize,
        dimensions: usize,
    ) -> Result<Option<Vec<f32>>, String> {
        let Some(index) = attributes.get(name) else {
            return Ok(None);
        };
        let source = self.read_vertex_accessor(super::super::index_value(index)?)?;
        if source.count != count || source.dimensions != dimensions {
            return Err(format!("{name} 属性数量或维度无效"));
        }
        let mut values = Vec::new();
        values
            .try_reserve_exact(count.checked_mul(dimensions).ok_or("属性数量过大")?)
            .map_err(|_| "无法为网格属性分配缓冲")?;
        for index in 0..count {
            let element = source.element(index)?;
            for component in 0..dimensions {
                values.push(source.component(element, component)? as f32);
            }
        }
        Ok(Some(values))
    }

    fn read_morph_frames(
        &self,
        primitive: &serde_json::Value,
        count: usize,
    ) -> Result<Vec<super::frames::MorphFrames>, String> {
        let mut result = Vec::new();
        for target in list(primitive, "targets")? {
            let position = self.read_frames(target, "POSITION", count, 3)?.map(|values| {
                Ok::<_, String>((index_field(target, "POSITION")?, values.chunks_exact(3).map(Vec3::from_slice).collect::<Vec<_>>()))
            }).transpose()?;
            let normal = self
                .read_frames(target, "NORMAL", count, 3)?
                .map(|values| {
                    Ok::<_, String>((
                        index_field(target, "NORMAL")?,
                        values
                            .chunks_exact(3)
                            .map(Vec3::from_slice)
                            .collect::<Vec<_>>(),
                    ))
                })
                .transpose()?;
            let tangent = self
                .read_frames(target, "TANGENT", count, 3)?
                .map(|values| {
                    Ok::<_, String>((
                        index_field(target, "TANGENT")?,
                        values
                            .chunks_exact(3)
                            .map(Vec3::from_slice)
                            .collect::<Vec<_>>(),
                    ))
                })
                .transpose()?;
            result.push(super::frames::MorphFrames { position, normal, tangent });
        }
        Ok(result)
    }

    fn append_frame_accessor(
        &self,
        draft: &mut serde_json::Value,
        binary: &mut Vec<u8>,
        source: usize,
        values: &[f32],
        dimensions: usize,
    ) -> Result<usize, String> {
        let info = object_at(&self.json, "accessors", source)?;
        if info
            .get("extensions")
            .and_then(|value| value.as_object())
            .is_some_and(|value| !value.is_empty())
        {
            return Err("网格方向访问器包含未知扩展，无法安全替换数据".into());
        }
        let index = append_accessor(draft, binary, values, dimensions, false)?;
        for key in ["name", "extras"] {
            if let Some(value) = info.get(key) {
                draft["accessors"][index][key] = value.clone();
            }
        }
        Ok(index)
    }
}

pub(super) fn same_positions(left: &[Vec3], right: &[Vec3]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(a, b)| a.to_array().map(f32::to_bits) == b.to_array().map(f32::to_bits))
}

fn position_hash(points: &[Vec3]) -> u64 {
    let mut hash = DefaultHasher::new();
    for point in points {
        point.to_array().map(f32::to_bits).hash(&mut hash);
    }
    hash.finish()
}
