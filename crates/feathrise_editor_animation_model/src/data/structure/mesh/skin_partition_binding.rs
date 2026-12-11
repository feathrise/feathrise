//! 后台核对实际分片与作者宽权重、关节节点及逆绑定的一致性。

use super::{AttributeData, GlbStructure, GlbWideWeights, active, index_value, list, object_at};
use super::fields::{mapped, same_properties};
use bevy::prelude::Mat4;
use serde_json::Value;
use std::{collections::BTreeMap, sync::atomic::AtomicBool};

fn partition_accessor(source: &GlbStructure, index: usize) -> Result<&Value, String> {
    let definition = object_at(&source.json, "accessors", index)?;
    // 分片的权重和逆绑定访问器由公共写入器新建；独立元数据若后来被添加，
    // 折回作者来源会丢失它，必须保留标准节点而不能只比数值。
    let known = ["bufferView", "byteOffset", "sparse", "componentType", "count", "type", "normalized"];
    if definition.as_object().ok_or("分片蒙皮访问器无效")?.keys()
        .any(|key| !known.contains(&key.as_str())) {
        return Err("分片蒙皮访问器带有独立元数据".into());
    }
    Ok(definition)
}

fn matrices(source: &GlbStructure, skin: &Value, required: usize, generated: bool,
    cancel: &AtomicBool) -> Result<Option<AttributeData>, String> {
    let Some(index) = skin.get("inverseBindMatrices") else { return Ok(None); };
    let index = index_value(index)?;
    if generated { partition_accessor(source, index)?; }
    let data = source.read_matrix_accessor_cancellable(index, cancel)?;
    if data.component_type != 5126 || data.normalized || data.dimensions != 16 || data.count < required {
        return Err("蒙皮逆绑定矩阵格式或数量无效".into());
    }
    Ok(Some(data))
}

fn matrix_component(data: Option<&AttributeData>, slot: usize, component: usize) -> Result<f32, String> {
    match data {
        Some(data) => Ok(data.component(data.element(slot)?, component)? as f32),
        None => Ok(if component % 5 == 0 { 1.0 } else { 0.0 }),
    }
}

/// 写分片前先证明调用方提供的逆绑定就是冻结作者 skin 的矩阵。
pub(super) fn verify_author_matrices(source: &GlbStructure, skin: &Value, supplied: &[Mat4],
    cancel: &AtomicBool) -> Result<(), String> {
    let joints = list(skin, "joints")?;
    if joints.len() != supplied.len() { return Err("作者关节和逆绑定数量不一致".into()); }
    let matrices = matrices(source, skin, joints.len(), false, cancel)?;
    for (slot, matrix) in supplied.iter().enumerate() {
        if slot % 4096 == 0 { active(cancel)?; }
        if !matrix.is_finite() { return Err("作者逆绑定包含非有限数字".into()); }
        for (component, value) in matrix.to_cols_array().into_iter().enumerate() {
            if matrix_component(matrices.as_ref(), slot, component)?.to_bits() != value.to_bits() {
                return Err("分组逆绑定与冻结作者蒙皮不一致".into());
            }
        }
    }
    Ok(())
}

/// 所有关节按节点而非局部序号配对，避免不同分片的同一小编号串到其他关节。
pub(super) fn verify_skin_piece(source: &GlbStructure, author_skin: &Value, actual_skin: &Value,
    actual_primitive: &Value, vertices: &[u8], weights: GlbWideWeights<'_>,
    cancel: &AtomicBool) -> Result<(), String> {
    active(cancel)?;
    same_properties(author_skin, actual_skin, &["joints", "inverseBindMatrices"])?;
    if vertices.len() % 4 != 0 { return Err("分片顶点映射长度无效".into()); }
    let author_joints = list(author_skin, "joints")?;
    let actual_joints = list(actual_skin, "joints")?;
    if author_joints.is_empty() || actual_joints.is_empty() { return Err("蒙皮没有关节".into()); }
    let mut authors = BTreeMap::new();
    for (slot, joint) in author_joints.iter().enumerate() {
        if slot % 4096 == 0 { active(cancel)?; }
        let node = index_value(joint)?;
        object_at(&source.json, "nodes", node)?;
        if authors.insert(node, slot).is_some() { return Err("作者蒙皮重复引用同一关节".into()); }
    }
    let source_matrices = matrices(source, author_skin, author_joints.len(), false, cancel)?;
    let actual_matrices = matrices(source, actual_skin, actual_joints.len(), true, cancel)?;
    let mut local_to_author = Vec::new();
    local_to_author.try_reserve_exact(actual_joints.len()).map_err(|_| "无法分配分片关节映射")?;
    for (local, node) in actual_joints.iter().enumerate() {
        if local % 4096 == 0 { active(cancel)?; }
        let author = *authors.get(&index_value(node)?).ok_or("分片引用了其他作者关节")?;
        for component in 0..16 {
            let expected = matrix_component(source_matrices.as_ref(), author, component)?;
            let found = matrix_component(actual_matrices.as_ref(), local, component)?;
            if expected.to_bits() != found.to_bits() { return Err("分片逆绑定与作者关节不一致".into()); }
        }
        local_to_author.push(author);
    }
    let fields = actual_primitive["attributes"].as_object().ok_or("分片缺少蒙皮属性")?;
    let slots = weights.slots()?;
    let count = vertices.len() / 4;
    let expected_fields = weights.influence_sets.checked_mul(2).ok_or("蒙皮影响组数量溢出")?;
    if fields.keys().filter(|name| name.starts_with("JOINTS_") || name.starts_with("WEIGHTS_")).count()
        != expected_fields {
        return Err("分片没有覆盖作者的全部蒙皮影响组".into());
    }
    for set in 0..weights.influence_sets {
        active(cancel)?;
        let joints_index = index_value(fields.get(&format!("JOINTS_{set}")).ok_or("分片缺少关节组")?)?;
        let weights_index = index_value(fields.get(&format!("WEIGHTS_{set}")).ok_or("分片缺少权重组")?)?;
        partition_accessor(source, joints_index)?;
        partition_accessor(source, weights_index)?;
        let joints = source.read_vertex_accessor_cancellable(joints_index, cancel)?;
        let actual_weights = source.read_vertex_accessor_cancellable(weights_index, cancel)?;
        if joints.count != count || joints.dimensions != 4 || joints.normalized
            || !matches!(joints.component_type, 5121 | 5123)
            || actual_weights.count != count || actual_weights.dimensions != 4
            || !matches!((actual_weights.component_type, actual_weights.normalized),
                (5126, false) | (5121 | 5123, true)) {
            return Err("分片关节或权重访问器格式无效".into());
        }
        for local in 0..count {
            if local % 4096 == 0 { active(cancel)?; }
            let vertex = mapped(vertices, local)?;
            let (author_indices, author_weights) = weights.row(vertex, slots)?;
            let local_indices = joints.element(local)?;
            let found_weights = actual_weights.element(local)?;
            for component in 0..4 {
                let offset = (set * 4 + component) * 4;
                let author_joint = u32::from_le_bytes(author_indices[offset..offset + 4].try_into().expect("已核验作者权重行"));
                let author_weight = f32::from_le_bytes(author_weights[offset..offset + 4].try_into().expect("已核验作者权重行"));
                let actual_joint = joints.component(local_indices, component)? as usize;
                let found = actual_weights.component(found_weights, component)? as f32;
                let mapped_joint = *local_to_author.get(actual_joint).ok_or("分片权重引用不存在的局部关节")?;
                if !author_weight.is_finite() || author_weight < 0.0 || author_weight.to_bits() != found.to_bits()
                    || (author_weight > 0.0 && mapped_joint != author_joint as usize) {
                    return Err("分片权重与原作者顶点不一致".into());
                }
            }
        }
    }
    Ok(())
}
