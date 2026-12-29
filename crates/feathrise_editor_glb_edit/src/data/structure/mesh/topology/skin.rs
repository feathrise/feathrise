//! 新顶点按关节身份汇总影响，不能把离散关节编号当成普通数值插值。

use super::{AtomicBool, check_cancel, AttributeData, GlbStructure, Value, foreign::Foreign, index_value, interpolate_attribute};
use serde_json::{Map, json};
use std::collections::BTreeMap;

pub(super) fn write_skin(
    glb: &GlbStructure,
    draft: &mut Value,
    binary: &mut Vec<u8>,
    original: &Map<String, Value>,
    output: &mut Map<String, Value>,
    weights: &[Vec<(usize, f64)>],
    count: usize,
    own_count: usize,
    foreign: Option<&Foreign>,
    primitives: &[Value],
    cancel: &AtomicBool,
) -> Result<(), String> {
    let other = foreign.map(|foreign| foreign.skin_accessors(primitives)).transpose()?.unwrap_or_default();
    let mut indices = original
        .keys()
        .chain(other.keys())
        .filter_map(|name| {
            name.strip_prefix("JOINTS_")
                .and_then(|value| value.parse::<usize>().ok())
        })
        .collect::<Vec<_>>();
    indices.sort_unstable();
    indices.dedup();
    for key in original
        .keys()
        .filter(|name| name.starts_with("JOINTS_") || name.starts_with("WEIGHTS_"))
    {
        let Some((_, suffix)) = key.rsplit_once('_') else {
            return Err(format!("蒙皮属性 {key} 无效"));
        };
        let slot = suffix
            .parse::<usize>()
            .map_err(|_| format!("蒙皮属性 {key} 无效"))?;
        if !original.contains_key(&format!("JOINTS_{slot}")) || !original.contains_key(&format!("WEIGHTS_{slot}")) {
            return Err(format!("蒙皮属性 {key} 缺少对应的关节或权重"));
        }
    }
    if indices.is_empty() {
        return Ok(());
    }
    let mut sets = Vec::new();
    for &slot in &indices {
        let joint_name = format!("JOINTS_{slot}");
        let weight_name = format!("WEIGHTS_{slot}");
        let joint_index = original.get(&joint_name).map(index_value).transpose()?
            .or_else(|| other.get(&joint_name).copied()).ok_or("缺少关节访问器")?;
        let weight_index = original.get(&weight_name).map(index_value).transpose()?
            .or_else(|| other.get(&weight_name).copied()).ok_or("缺少权重访问器")?;
        let joints = if original.contains_key(&joint_name) { glb.read_vertex_accessor_cancellable(joint_index, cancel)? }
            else { zero_skin(own_count, true)? };
        let values = if original.contains_key(&weight_name) { glb.read_vertex_accessor_cancellable(weight_index, cancel)? }
            else { zero_skin(own_count, false)? };
        let (joints, values) = if let Some(foreign) = foreign {
            (foreign.attribute(glb, primitives, joints, &format!("JOINTS_{slot}"), None, false)?,
                foreign.attribute(glb, primitives, values, &format!("WEIGHTS_{slot}"), None, false)?)
        } else { (joints, values) };
        if joints.count != count
            || values.count != count
            || joints.dimensions != 4
            || values.dimensions != 4
            || !matches!(joints.component_type, 5121 | 5123)
            || joints.normalized
            || !matches!(
                (values.component_type, values.normalized),
                (5121 | 5123, true) | (5126, false)
            )
        {
            return Err(format!("JOINTS_{slot}/WEIGHTS_{slot} 的格式或数量无效"));
        }
        sets.push((joint_index, weight_index, joints, values));
    }

    if weights
        .iter()
        .all(|value| value.len() == 1 && value[0].1 == 1.0)
    {
        for (slot, (joint_index, weight_index, joints, values)) in indices.iter().zip(&sets) {
            for (name, index, source) in [
                (format!("JOINTS_{slot}"), *joint_index, joints),
                (format!("WEIGHTS_{slot}"), *weight_index, values),
            ] {
                let (component_type, normalized, bytes) =
                    interpolate_attribute(&name, source, weights, false, false, cancel)?;
                let index = glb.append_attribute_cancellable(
                    draft,
                    binary,
                    index,
                    &bytes,
                    component_type,
                    normalized,
                    4,
                    weights.len(),
                    false, cancel,
                )?;
                if !original.contains_key(&name) { clear_metadata(draft, index); }
                output.insert(name, json!(index));
            }
        }
        return Ok(());
    }

    let mut vertices = Vec::new();
    vertices
        .try_reserve_exact(weights.len())
        .map_err(|_| "无法为蒙皮权重分配缓冲")?;
    let mut influence_count = sets.len() * 4;
    for source in weights {
        check_cancel(Some(cancel))?;
        if source.len() == 1 && source[0].1 == 1.0 {
            let mut influences = Vec::with_capacity(sets.len() * 4);
            for (_, _, joints, values) in &sets {
                let joint = joints.element(source[0].0)?;
                let value = values.element(source[0].0)?;
                for component in 0..4 {
                    influences.push((
                        joint_id(joints, joint, component)?,
                        checked_weight(values, value, component)? as f32,
                    ));
                }
            }
            vertices.push(influences);
            continue;
        }
        let mut merged = BTreeMap::<u16, f64>::new();
        for &(vertex, factor) in source {
            check_cancel(Some(cancel))?;
            for (_, _, joints, values) in &sets {
                let joint = joints.element(vertex)?;
                let value = values.element(vertex)?;
                for component in 0..4 {
                    let weight = checked_weight(values, value, component)? * factor;
                    if weight > 0.0 {
                        *merged
                            .entry(joint_id(joints, joint, component)?)
                            .or_default() += weight;
                    }
                }
            }
        }
        let total = merged.values().sum::<f64>();
        if !total.is_finite() || total <= 0.0 {
            return Err("新顶点没有有效的蒙皮权重".into());
        }
        let mut influences = merged
            .into_iter()
            .map(|(joint, weight)| (joint, (weight / total) as f32))
            .collect::<Vec<_>>();
        influences.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        influence_count = influence_count.max(influences.len());
        vertices.push(influences);
    }
    let set_count = influence_count.div_ceil(4);
    let mut slots = indices.clone();
    while slots.len() < set_count {
        slots.push(
            slots
                .last()
                .copied()
                .unwrap_or(0)
                .checked_add(1)
                .ok_or("蒙皮属性编号溢出")?,
        );
    }
    for (set, &slot) in slots.iter().enumerate() {
        let mut joint_bytes = Vec::new();
        let mut weight_bytes = Vec::new();
        joint_bytes
            .try_reserve_exact(weights.len().checked_mul(8).ok_or("关节数量溢出")?)
            .map_err(|_| "无法分配关节缓冲")?;
        weight_bytes
            .try_reserve_exact(weights.len().checked_mul(16).ok_or("权重数量溢出")?)
            .map_err(|_| "无法分配权重缓冲")?;
        for vertex in &vertices {
            check_cancel(Some(cancel))?;
            for component in 0..4 {
                let (joint, weight) = vertex.get(set * 4 + component).copied().unwrap_or((0, 0.0));
                joint_bytes.extend_from_slice(&joint.to_le_bytes());
                weight_bytes.extend_from_slice(&weight.to_le_bytes());
            }
        }
        let template = sets.get(set).unwrap_or(&sets[0]);
        let joint_index = glb.append_attribute_cancellable(
            draft,
            binary,
            template.0,
            &joint_bytes,
            5123,
            false,
            4,
            weights.len(),
            false, cancel,
        )?;
        let weight_index = glb.append_attribute_cancellable(
            draft,
            binary,
            template.1,
            &weight_bytes,
            5126,
            false,
            4,
            weights.len(),
            false, cancel,
        )?;
        if !original.contains_key(&format!("JOINTS_{slot}")) { clear_metadata(draft, joint_index); }
        if !original.contains_key(&format!("WEIGHTS_{slot}")) { clear_metadata(draft, weight_index); }
        output.insert(format!("JOINTS_{slot}"), json!(joint_index));
        output.insert(format!("WEIGHTS_{slot}"), json!(weight_index));
    }
    Ok(())
}

fn zero_skin(count: usize, joints: bool) -> Result<AttributeData, String> {
    let size = if joints { 8 } else { 16 };
    let len = count.checked_mul(size).ok_or("蒙皮数量溢出")?;
    Ok(AttributeData { component_type: if joints { 5123 } else { 5126 }, normalized: false,
        dimensions: 4, count, bytes: vec![0; len] })
}

fn clear_metadata(draft: &mut Value, index: usize) {
    let accessor = draft["accessors"][index].as_object_mut().expect("新访问器是对象");
    accessor.remove("name");
    accessor.remove("extras");
}

fn joint_id(source: &AttributeData, element: &[u8], component: usize) -> Result<u16, String> {
    let value = source.component(element, component)?;
    if value < 0.0 || value > u16::MAX as f64 || value.fract() != 0.0 {
        return Err("蒙皮关节编号无效".into());
    }
    Ok(value as u16)
}

fn checked_weight(source: &AttributeData, element: &[u8], component: usize) -> Result<f64, String> {
    let value = source.component(element, component)?;
    if value < 0.0 {
        return Err("蒙皮权重不能为负".into());
    }
    Ok(value)
}
