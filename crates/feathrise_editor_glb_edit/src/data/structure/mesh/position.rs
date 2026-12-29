//! 共用建模器的 GLB 顶点坐标事务；原图元属性、节点绑定与其他二进制数据保持不变。

use super::super::{GlbStructure, index_field, list, object_at, publish_node_mesh};
use crate::data::writer::{AppendBuffer, append_accessor, append_accessor_cancellable};
use bevy::prelude::{Mat3, Vec3, Vec4};
use serde_json::json;
use std::{
    collections::{HashMap, HashSet, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    sync::atomic::AtomicBool,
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
    /// 同笔手势自动带动的局部 X 对称点，不与主动选择重复。
    pub mirrored: &'a [u32],
    /// 受比例衰减的点有各自的局部方向矩阵，不能沿用主动选区的全量旋转或缩放。
    pub weighted: &'a [(u32, Mat3)],
}

impl<'a> PrimitivePositionTransform<'a> {
    /// 预览形态与最终 GLB 对方向使用相同的局部线性变换。反射后旋转，再反射回原空间。
    pub fn groups(&self) -> impl Iterator<Item = (Mat3, &'a [u32])> {
        let s = Mat3::from_diagonal(Vec3::new(-1.0, 1.0, 1.0));
        [(self.local_linear, self.affected), (s * self.local_linear * s, self.mirrored)].into_iter()
            .chain(self.weighted.iter().map(|(v, m)| (*m, std::slice::from_ref(v))))
    }

    pub fn changes_frames(&self) -> bool {
        self.groups().any(|(matrix, ids)| matrix != Mat3::IDENTITY && !ids.is_empty())
    }
}

/// 同一笔手势的作者网格和物理分片共享临时属性缓冲，不复制源 BIN。
pub(super) struct PositionOutput {
    pub(super) draft: serde_json::Value,
    pub(super) output: AppendBuffer,
}

impl GlbStructure {
    /// 所选节点的原始图元数；建模器逐图元保留顶点身份，不按坐标焊接 UV 接缝。
    pub fn primitive_count(&self, node: usize) -> Result<usize, String> {
        let mesh = self.node(node)?.mesh.ok_or("所选节点没有网格")?;
        self.primitive_count_for_mesh(mesh)
    }

    pub(super) fn primitive_count_for_mesh(&self, mesh: usize) -> Result<usize, String> {
        Ok(list(object_at(&self.json, "meshes", mesh)?, "primitives")?.len())
    }

    /// 一次原子提交同一节点的多个图元。其他节点共用网格时先分离网格，不改其几何。
    pub fn replace_mesh_positions(
        &mut self,
        node: usize,
        expected_mesh: usize,
        edits: &[PrimitivePositionEdit<'_>],
    ) -> Result<bool, String> {
        self.replace_mesh_positions_impl(node, expected_mesh, edits, None, None)
    }

    /// 显式传入手势线性部分，精确映射法线、切线及每个形态目标。
    pub fn replace_mesh_positions_transformed(
        &mut self,
        node: usize,
        expected_mesh: usize,
        edits: &[PrimitivePositionEdit<'_>],
        transforms: &[PrimitivePositionTransform<'_>],
    ) -> Result<bool, String> {
        self.replace_mesh_positions_impl(node, expected_mesh, edits, Some(transforms), None)
    }

    /// 保留同一位置事务的语义，并让后台准备阶段响应调用方的取消令牌。
    pub fn replace_mesh_positions_transformed_cancellable(
        &mut self, node: usize, expected_mesh: usize, edits: &[PrimitivePositionEdit<'_>],
        transforms: &[PrimitivePositionTransform<'_>], cancel: &AtomicBool,
    ) -> Result<bool, String> {
        self.replace_mesh_positions_impl(node, expected_mesh, edits, Some(transforms), Some(cancel))
    }

    fn replace_mesh_positions_impl(
        &mut self,
        node: usize,
        expected_mesh: usize,
        edits: &[PrimitivePositionEdit<'_>],
        transforms: Option<&[PrimitivePositionTransform<'_>]>,
        cancel: Option<&AtomicBool>,
    ) -> Result<bool, String> {
        super::accessor::check_cancel(cancel)?;
        let mesh_index = self.node(node)?.mesh.ok_or("所选节点没有网格")?;
        if mesh_index != expected_mesh {
            return Err("所选节点的网格已改变，请重新开始编辑".into());
        }
        let mut output = None;
        let Some(mesh) = self.stage_mesh_positions(mesh_index, edits, transforms, &mut output, cancel)? else {
            return Ok(false);
        };
        let mut output = output.expect("实际网格变更已经准备追加缓冲");
        let shared = self.mesh_is_shared(mesh_index)?;
        super::accessor::check_cancel(cancel)?;
        publish_node_mesh(&mut output.draft, node, mesh_index, mesh, shared)?;
        let published = index_field(&output.draft["nodes"][node], "mesh")?;
        self.adopt_positions(output.draft, output.output, node, &[published], cancel)?;
        Ok(true)
    }

    /// 作者网格和物理绘制片共用这一编码器与同一追加缓冲，不能逐片复制完整 GLB。
    pub(super) fn stage_mesh_positions(
        &self, mesh_index: usize, edits: &[PrimitivePositionEdit<'_>],
        transforms: Option<&[PrimitivePositionTransform<'_>]>, output: &mut Option<PositionOutput>,
        cancel: Option<&AtomicBool>,
    ) -> Result<Option<serde_json::Value>, String> {
        super::accessor::check_cancel(cancel)?;
        let original_mesh = object_at(&self.json, "meshes", mesh_index)?;
        let primitives = list(original_mesh, "primitives")?;
        let mut transform_by_primitive = HashMap::new();
        if let Some(transforms) = transforms {
            if transforms.len() != edits.len() {
                return Err("每个图元必须提供对应的手势变换".into());
            }
            for transform in transforms {
                super::accessor::check_cancel(cancel)?;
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
            super::accessor::check_cancel(cancel)?;
            if !seen.insert(edit.primitive) {
                return Err("同一图元不能在一笔网格变换中重复提交".into());
            }
            let primitive = primitives.get(edit.primitive).ok_or("所选图元已改变")?;
            let (positions, indices) = self.primitive_geometry_for_mesh_inner(mesh_index, edit.primitive, cancel)?;
            if !same_positions_checked(&positions, edit.expected_positions, cancel)?
                || !same_indices_checked(&indices, edit.expected_indices, cancel)?
            {
                return Err("所选图元的顶点或拓扑已改变，请重新开始编辑".into());
            }
            if edit.positions.len() != positions.len() {
                return Err("网格变换后的顶点数量或坐标无效".into());
            }
            for block in edit.positions.chunks(4096) {
                super::accessor::check_cancel(cancel)?;
                if block.iter().any(|point| !point.is_finite()) {
                    return Err("网格变换后的顶点数量或坐标无效".into());
                }
            }
            let positions_changed = !same_positions_checked(&positions, edit.positions, cancel)?;
            let transform = transform_by_primitive.get(&edit.primitive).copied();
            if transforms.is_some() && transform.is_none() {
                return Err("图元缺少手势线性变换".into());
            }
            if let Some(transform) = transform {
                let mut affected = HashSet::new();
                affected.try_reserve(transform.affected.len() + transform.mirrored.len() + transform.weighted.len()).map_err(|_| "无法分配手势顶点索引")?;
                for (index, (vertex, matrix)) in transform.groups().flat_map(|(matrix, ids)| ids.iter().map(move |&id| (id, matrix))).enumerate() {
                    if index % 4096 == 0 { super::accessor::check_cancel(cancel)?; }
                    if !matrix.is_finite() { return Err("比例编辑方向矩阵无效".into()); }
                    if vertex as usize >= positions.len() || !affected.insert(vertex as usize) {
                        return Err("图元手势顶点索引越界或重复".into());
                    }
                }
                for (index, (old, next)) in positions.iter().zip(edit.positions).enumerate() {
                    if index % 4096 == 0 { super::accessor::check_cancel(cancel)?; }
                    if !affected.contains(&index) && old.to_array().map(f32::to_bits) != next.to_array().map(f32::to_bits) {
                        return Err("未受手势影响的顶点位置发生改变".into());
                    }
                }
            } else if positions_changed && !super::frames::same_translation(&positions, edit.positions)
                && (primitive["attributes"].get("NORMAL").is_some()
                    || primitive["attributes"].get("TANGENT").is_some()
                    || primitive.get("targets").is_some())
            {
                return Err("顶点变形缺少真实手势，无法安全更新方向或形态目标".into());
            }
            let linear_effect = transform.is_some_and(PrimitivePositionTransform::changes_frames);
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
            return Ok(None);
        }
        let mut mesh = original_mesh.clone();
        if output.is_none() {
            // 作者网格和所有分片都只编码本次属性。在整组核对后才分配最终偏移。
            let buffer = AppendBuffer::attributes(&self.json, self.binary.clone())?;
            *output = Some(PositionOutput { draft: self.json.clone(), output: buffer });
        }
        let staged = output.as_mut().expect("已初始化追加缓冲");
        let mut draft = &mut staged.draft;
        let mut binary = &mut staged.output.bytes;
        let mut replacements: HashMap<(usize, u64), Vec<(&[Vec3], usize)>> = HashMap::new();
        let mut output_changed = false;
        for (primitive, source, before, positions, transform, positions_changed) in changed {
            super::accessor::check_cancel(cancel)?;
            if positions_changed {
            output_changed = true;
            let key = (source, position_hash(positions, cancel)?);
            let mut existing = None;
            if let Some(candidates) = replacements.get(&key) {
                for (previous, index) in candidates {
                    if same_positions_checked(previous, positions, cancel)? { existing = Some(*index); break; }
                }
            }
            let replacement = if let Some(index) = existing {
                index
            } else {
                let mut values = Vec::new();
                values
                    .try_reserve_exact(positions.len().checked_mul(3).ok_or("网格顶点数量过大")?)
                    .map_err(|_| "无法为网格顶点分配缓冲")?;
                let (mut min, mut max) =
                    (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
                for (index, &point) in positions.iter().enumerate() {
                    if index % 4096 == 0 { super::accessor::check_cancel(cancel)?; }
                    values.extend_from_slice(&point.to_array());
                    min = min.min(point);
                    max = max.max(point);
                }
                let index = match cancel {
                    Some(cancel) => append_accessor_cancellable(&mut draft, &mut binary, &values, 3, false, cancel)?,
                    None => append_accessor(&mut draft, &mut binary, &values, 3, false)?,
                };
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
            let Some(transform) = transform.filter(|value| value.changes_frames()) else {
                continue;
            };
            let attributes = &primitives[primitive]["attributes"];
            let mut normals = self
                .read_frames(attributes, "NORMAL", before.len(), 3, cancel)?
                .map(|values| vec3_values(&values, cancel)).transpose()?;
            let mut tangents = self
                .read_frames(attributes, "TANGENT", before.len(), 4, cancel)?
                .map(|values| vec4_values(&values, cancel)).transpose()?;
            let original_normals = normals.as_deref().map(|values| copy_values(values, cancel)).transpose()?;
            let original_tangents = tangents.as_deref().map(|values| copy_values(values, cancel)).transpose()?;
            let mut targets = self.read_morph_frames(&primitives[primitive], before.len(), cancel)?;
            let mut original_targets = Vec::new();
            original_targets.try_reserve_exact(targets.len()).map_err(|_| "无法分配形态目标来源")?;
            for target in &targets {
                super::accessor::check_cancel(cancel)?;
                original_targets.push((copy_frame(&target.position, cancel)?, copy_frame(&target.normal, cancel)?,
                    copy_frame(&target.tangent, cancel)?));
            }
            for (linear, vertices) in transform.groups() {
                super::frames::transform_frames(linear, vertices, &mut normals, &mut tangents, &mut targets, cancel)?;
            }
            for (target_index, (target, (old_position, old_normal, old_tangent))) in targets.into_iter().zip(original_targets).enumerate() {
                    super::accessor::check_cancel(cancel)?;
                    if let (Some((_, old)), Some((source, next))) = (old_position, target.position) {
                        if !same_positions_checked(&old, &next, cancel)? {
                            output_changed = true;
                            let values = flatten_vec3(&next, cancel)?;
                            let bounds = object_at(&self.json, "accessors", source)?.get("min").is_some();
                            let index = self.append_edited_position(&mut draft, &mut binary, source, &values, bounds, cancel)?;
                            mesh["primitives"][primitive]["targets"][target_index]["POSITION"] = json!(index);
                        }
                    }
                    if let (Some((_, old)), Some((source, next))) = (old_normal, target.normal) {
                        if !same_positions_checked(&old, &next, cancel)? {
                            output_changed = true;
                            let values = flatten_vec3(&next, cancel)?;
                            let index = self.append_frame_accessor(
                                &mut draft,
                                &mut binary,
                                source,
                                &values,
                                3,
                                cancel,
                            )?;
                            mesh["primitives"][primitive]["targets"][target_index]["NORMAL"] =
                                json!(index);
                        }
                    }
                    if let (Some((_, old)), Some((source, next))) = (old_tangent, target.tangent) {
                        if !same_positions_checked(&old, &next, cancel)? {
                            output_changed = true;
                            let values = flatten_vec3(&next, cancel)?;
                            let index = self.append_frame_accessor(
                                &mut draft,
                                &mut binary,
                                source,
                                &values,
                                3,
                                cancel,
                            )?;
                            mesh["primitives"][primitive]["targets"][target_index]["TANGENT"] =
                                json!(index);
                        }
                    }
            }
            if let (Some(old), Some(next)) = (original_normals, normals) {
                if !same_positions_checked(&old, &next, cancel)? {
                    output_changed = true;
                    let source = index_field(attributes, "NORMAL")?;
                    let values = flatten_vec3(&next, cancel)?;
                    let index =
                        self.append_frame_accessor(&mut draft, &mut binary, source, &values, 3, cancel)?;
                    mesh["primitives"][primitive]["attributes"]["NORMAL"] = json!(index);
                }
            }
            if let (Some(old), Some(next)) = (original_tangents, tangents) {
                if !same_vec4_checked(&old, &next, cancel)? {
                    output_changed = true;
                    let source = index_field(attributes, "TANGENT")?;
                    let values = flatten_vec4(&next, cancel)?;
                    let index =
                        self.append_frame_accessor(&mut draft, &mut binary, source, &values, 4, cancel)?;
                    mesh["primitives"][primitive]["attributes"]["TANGENT"] = json!(index);
                }
            }
        }
        if !output_changed {
            return Ok(None);
        }
        self.update_position_metadata(mesh_index, &mut mesh, edits, cancel)?;
        super::accessor::check_cancel(cancel)?;
        Ok(Some(mesh))
    }

    pub(super) fn read_frames(
        &self,
        attributes: &serde_json::Value,
        name: &str,
        count: usize,
        dimensions: usize,
        cancel: Option<&AtomicBool>,
    ) -> Result<Option<Vec<f32>>, String> {
        let Some(index) = attributes.get(name) else {
            return Ok(None);
        };
        let index = super::super::index_value(index)?;
        let source = match cancel {
            Some(cancel) => self.read_vertex_accessor_cancellable(index, cancel)?,
            None => self.read_vertex_accessor(index)?,
        };
        if source.count != count || source.dimensions != dimensions {
            return Err(format!("{name} 属性数量或维度无效"));
        }
        let mut values = Vec::new();
        values
            .try_reserve_exact(count.checked_mul(dimensions).ok_or("属性数量过大")?)
            .map_err(|_| "无法为网格属性分配缓冲")?;
        for index in 0..count {
            if index % 4096 == 0 { super::accessor::check_cancel(cancel)?; }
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
        cancel: Option<&AtomicBool>,
    ) -> Result<Vec<super::frames::MorphFrames>, String> {
        let mut result = Vec::new();
        for target in list(primitive, "targets")? {
            super::accessor::check_cancel(cancel)?;
            let position = self.read_frames(target, "POSITION", count, 3, cancel)?.map(|values| {
                Ok::<_, String>((index_field(target, "POSITION")?, vec3_values(&values, cancel)?))
            }).transpose()?;
            let normal = self
                .read_frames(target, "NORMAL", count, 3, cancel)?
                .map(|values| {
                    Ok::<_, String>((
                        index_field(target, "NORMAL")?,
                        vec3_values(&values, cancel)?,
                    ))
                })
                .transpose()?;
            let tangent = self
                .read_frames(target, "TANGENT", count, 3, cancel)?
                .map(|values| {
                    Ok::<_, String>((
                        index_field(target, "TANGENT")?,
                        vec3_values(&values, cancel)?,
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
        cancel: Option<&AtomicBool>,
    ) -> Result<usize, String> {
        let info = object_at(&self.json, "accessors", source)?;
        if info
            .get("extensions")
            .and_then(|value| value.as_object())
            .is_some_and(|value| !value.is_empty())
        {
            return Err("网格方向访问器包含未知扩展，无法安全替换数据".into());
        }
        let index = match cancel {
            Some(cancel) => append_accessor_cancellable(draft, binary, values, dimensions, false, cancel)?,
            None => append_accessor(draft, binary, values, dimensions, false)?,
        };
        for key in ["name", "extras"] {
            if let Some(value) = info.get(key) {
                draft["accessors"][index][key] = value.clone();
            }
        }
        Ok(index)
    }

    pub(super) fn append_edited_position(&self, draft: &mut serde_json::Value, binary: &mut Vec<u8>,
        source: usize, values: &[f32], bounds: bool, cancel: Option<&AtomicBool>) -> Result<usize, String> {
        let Some(cancel) = cancel else {
            return self.append_float_attribute(draft, binary, source, values, 3, bounds);
        };
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(values.len().checked_mul(4).ok_or("属性数量溢出")?)
            .map_err(|_| "无法为位置属性分配缓冲")?;
        for block in values.chunks(4096) {
            super::accessor::check_cancel(Some(cancel))?;
            for value in block { bytes.extend_from_slice(&value.to_le_bytes()); }
        }
        self.append_attribute_cancellable(draft, binary, source, &bytes, 5126, false, 3,
            values.len() / 3, bounds, cancel)
    }
}

pub(super) fn same_positions(left: &[Vec3], right: &[Vec3]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(a, b)| a.to_array().map(f32::to_bits) == b.to_array().map(f32::to_bits))
}

fn position_hash(points: &[Vec3], cancel: Option<&AtomicBool>) -> Result<u64, String> {
    let mut hash = DefaultHasher::new();
    for (index, point) in points.iter().enumerate() {
        if index % 4096 == 0 { super::accessor::check_cancel(cancel)?; }
        point.to_array().map(f32::to_bits).hash(&mut hash);
    }
    Ok(hash.finish())
}

pub(super) fn same_positions_checked(left: &[Vec3], right: &[Vec3], cancel: Option<&AtomicBool>) -> Result<bool, String> {
    if left.len() != right.len() { return Ok(false); }
    for (left, right) in left.chunks(4096).zip(right.chunks(4096)) {
        super::accessor::check_cancel(cancel)?;
        if !same_positions(left, right) { return Ok(false); }
    }
    Ok(true)
}

pub(super) fn same_indices_checked(left: &[u32], right: &[u32], cancel: Option<&AtomicBool>) -> Result<bool, String> {
    if left.len() != right.len() { return Ok(false); }
    for (left, right) in left.chunks(4096).zip(right.chunks(4096)) {
        super::accessor::check_cancel(cancel)?;
        if left != right { return Ok(false); }
    }
    Ok(true)
}

fn same_vec4_checked(left: &[Vec4], right: &[Vec4], cancel: Option<&AtomicBool>) -> Result<bool, String> {
    if left.len() != right.len() { return Ok(false); }
    for (left, right) in left.chunks(4096).zip(right.chunks(4096)) {
        super::accessor::check_cancel(cancel)?;
        if left.iter().zip(right).any(|(a, b)| a.to_array().map(f32::to_bits) != b.to_array().map(f32::to_bits)) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn copy_values<T: Copy>(source: &[T], cancel: Option<&AtomicBool>) -> Result<Vec<T>, String> {
    let mut output = Vec::new();
    output.try_reserve_exact(source.len()).map_err(|_| "无法复制网格方向来源")?;
    for block in source.chunks(4096) {
        super::accessor::check_cancel(cancel)?;
        output.extend_from_slice(block);
    }
    Ok(output)
}

fn copy_frame(source: &Option<(usize, Vec<Vec3>)>, cancel: Option<&AtomicBool>) -> Result<Option<(usize, Vec<Vec3>)>, String> {
    source.as_ref().map(|(index, values)| Ok((*index, copy_values(values, cancel)?))).transpose()
}

fn vec3_values(source: &[f32], cancel: Option<&AtomicBool>) -> Result<Vec<Vec3>, String> {
    let mut output = Vec::new();
    output.try_reserve_exact(source.len() / 3).map_err(|_| "无法分配网格方向")?;
    for (index, value) in source.chunks_exact(3).enumerate() {
        if index % 4096 == 0 { super::accessor::check_cancel(cancel)?; }
        output.push(Vec3::from_slice(value));
    }
    Ok(output)
}

fn vec4_values(source: &[f32], cancel: Option<&AtomicBool>) -> Result<Vec<Vec4>, String> {
    let mut output = Vec::new();
    output.try_reserve_exact(source.len() / 4).map_err(|_| "无法分配网格切线")?;
    for (index, value) in source.chunks_exact(4).enumerate() {
        if index % 4096 == 0 { super::accessor::check_cancel(cancel)?; }
        output.push(Vec4::from_slice(value));
    }
    Ok(output)
}

pub(super) fn flatten_vec3(source: &[Vec3], cancel: Option<&AtomicBool>) -> Result<Vec<f32>, String> {
    flatten_values(source, cancel, |value| value.to_array())
}

fn flatten_vec4(source: &[Vec4], cancel: Option<&AtomicBool>) -> Result<Vec<f32>, String> {
    flatten_values(source, cancel, |value| value.to_array())
}

fn flatten_values<T: Copy, const N: usize>(source: &[T], cancel: Option<&AtomicBool>,
    array: impl Fn(T) -> [f32; N]) -> Result<Vec<f32>, String> {
    let mut output = Vec::new();
    output.try_reserve_exact(source.len().checked_mul(N).ok_or("网格方向数量溢出")?)
        .map_err(|_| "无法分配网格方向")?;
    for (index, &value) in source.iter().enumerate() {
        if index % 4096 == 0 { super::accessor::check_cancel(cancel)?; }
        output.extend_from_slice(&array(value));
    }
    Ok(output)
}
