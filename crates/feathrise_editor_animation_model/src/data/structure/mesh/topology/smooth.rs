//! 平滑着色只更换实际方向通道。跨图元共享几何点，保留每个 UV 角的切线、手性和独立属性。
use super::{AttributeData, GlbStructure, PrimitiveTopologyEdit, Value, VertexSource, Vec3, index_value};
use bevy::math::DVec3;
use serde_json::json;
use std::collections::HashMap;

fn attribute(glb: &GlbStructure, object: &Value, name: &str, count: usize, dimensions: usize)
    -> Result<Option<AttributeData>, String> {
    let Some(value) = object.get(name) else { return Ok(None); };
    let data = glb.read_vertex_accessor(index_value(value)?)?;
    if data.dimensions != dimensions || data.count != count {
        return Err(format!("平滑着色时 {name} 的维度或顶点数不匹配"));
    }
    Ok(Some(data))
}

fn vector(data: &AttributeData, index: usize) -> Result<Vec3, String> {
    let row = data.element(index)?;
    let value = Vec3::new(data.component(row, 0)? as f32, data.component(row, 1)? as f32, data.component(row, 2)? as f32);
    if !value.is_finite() { return Err("平滑着色来源含无效向量".into()); }
    Ok(value)
}

/// 按顶角权重而非三角数量累计，矩形的对角线不会左右两端的着色。
fn normals(glb: &GlbStructure, primitives: &[Value], edits: &[PrimitiveTopologyEdit<'_>], target: Option<usize>)
    -> Result<HashMap<usize, Vec3>, String> {
    let mut sums = HashMap::<usize, DVec3>::new();
    for edit in edits {
        let delta = target.map(|t| attribute(glb, &primitives[edit.primitive]["targets"][t], "POSITION",
            edit.positions.len(), 3)).transpose()?.flatten();
        let mut points = Vec::with_capacity(edit.positions.len());
        for (index, v) in edit.vertices.iter().enumerate() {
            let VertexSource::Smooth { source, point } = v else { return Err("不能混合平滑着色与拓扑变更".into()); };
            if *source != index || edit.positions[index] != edit.expected_positions[index] {
                return Err("平滑着色不能移动或重排顶点".into());
            }
            let offset = delta.as_ref().map(|a| vector(a, index)).transpose()?.unwrap_or_default();
            points.push((*point, edit.positions[index].as_dvec3() + offset.as_dvec3()));
        }
        for tri in edit.indices.chunks_exact(3) {
            let face = [tri[0],tri[1],tri[2]].map(|i| points[i as usize]);
            let [a,b,c] = face.map(|(_, p)| p);
            let Some(normal) = (b-a).cross(c-a).try_normalize() else { continue; };
            for i in 0..3 {
                let (id,p) = face[i];
                let u = face[(i+1)%3].1 - p;
                let v = face[(i+2)%3].1 - p;
                let angle = u.cross(v).length().atan2(u.dot(v));
                *sums.entry(id).or_default() += normal * angle;
            }
        }
    }
    sums.into_iter().map(|(id,n)| n.try_normalize().map(|n| (id,n.as_vec3()))
        .ok_or_else(|| "相邻面法线相互抵消，请检查翻面和重复面".to_owned())).collect()
}

fn project(tangent: Vec3, normal: Vec3) -> Vec3 {
    (tangent - normal * normal.dot(tangent)).try_normalize().unwrap_or_else(|| normal.any_orthonormal_vector())
}

fn append(glb: &GlbStructure, draft: &mut Value, binary: &mut Vec<u8>, attributes: &mut Value,
    name: &str, source: usize, old: Option<&AttributeData>, data: &[f32], width: usize) -> Result<bool, String> {
    if let Some(old) = old {
        let mut equal = true;
        for (i, row) in data.chunks_exact(width).enumerate() {
            let original = old.element(i)?;
            for (j, &value) in row.iter().enumerate() {
                if old.component(original, j)? as f32 != value { equal = false; break; }
            }
            if !equal { break; }
        }
        if equal { return Ok(false); }
    }
    let accessor = attributes.get(name).map(index_value).transpose()?.unwrap_or(source);
    let index = glb.append_float_attribute(draft, binary, accessor, data, width, false)?;
    if old.is_none() && let Some(metadata) = draft["accessors"][index].as_object_mut() {
        metadata.remove("name");
        metadata.remove("extras");
    }
    attributes[name] = json!(index);
    Ok(true)
}

pub(super) fn write(glb: &GlbStructure, primitives: &[Value], edits: &[PrimitiveTopologyEdit<'_>],
    mesh: &mut Value, draft: &mut Value, binary: &mut Vec<u8>) -> Result<bool, String> {
    let count = primitives[0].get("targets").and_then(Value::as_array).map_or(0, Vec::len);
    if edits.len() != primitives.len() || edits.iter().any(|e| e.indices != e.expected_indices
        || e.positions.len() != e.expected_positions.len()
        || primitives[e.primitive].get("targets").and_then(Value::as_array).map_or(0, Vec::len) != count) {
        return Err("平滑着色需要原网格完整的图元和形态目标".into());
    }
    let base = normals(glb, primitives, edits, None)?;
    let mut changed = false;
    // 逐个形态重建方向并减去平滑后的基础方向，不把所有形态的密集法线表同时驻留。
    for target in std::iter::once(None).chain((0..count).map(Some)) {
        let shape = target.map(|t| normals(glb, primitives, edits, Some(t))).transpose()?;
        for edit in edits {
            let p = edit.primitive;
            let n = edit.positions.len();
            let attributes = &primitives[p]["attributes"];
            let source = index_value(&attributes["POSITION"])?;
            let original = attribute(glb, attributes, "NORMAL", n, 3)?;
            let tangent = attribute(glb, attributes, "TANGENT", n, 4)?;
            let (old, dest) = if let Some(t) = target {
                (&primitives[p]["targets"][t], &mut mesh["primitives"][p]["targets"][t])
            } else { (attributes, &mut mesh["primitives"][p]["attributes"]) };
            let old_normal = attribute(glb, old, "NORMAL", n, 3)?;
            let old_tangent = attribute(glb, old, "TANGENT", n, if target.is_some() { 3 } else { 4 })?;
            if target.is_some() && old.get("POSITION").is_none() && old_normal.is_none() && old_tangent.is_none() { continue; }
            let mut normals = Vec::with_capacity(n*3);
            let mut tangents = Vec::new();
            for (i,v) in edit.vertices.iter().enumerate() {
                let VertexSource::Smooth { point, .. } = v else { unreachable!() };
                let normal = if let Some(&value) = base.get(point) { value } else {
                    original.as_ref().map(|a| vector(a,i)).transpose()?.unwrap_or(Vec3::Y)
                };
                let next = shape.as_ref().and_then(|table| table.get(point)).copied().unwrap_or(normal);
                normals.extend_from_slice(&(if target.is_some() { next-normal } else { normal }).to_array());
                if let Some(tangent) = &tangent {
                    let direction = vector(tangent, i)?;
                    let basis = project(direction, normal);
                    if target.is_some() {
                        let offset = old_tangent.as_ref().map(|a| vector(a,i)).transpose()?.unwrap_or_default();
                        tangents.extend_from_slice(&(project(direction+offset, next)-basis).to_array());
                    } else {
                        tangents.extend_from_slice(&basis.to_array());
                        tangents.push(tangent.component(tangent.element(i)?, 3)? as f32);
                    }
                }
            }
            // 没有位置形态的手工法线差值保持原通道，不能以重算出的零偏移覆盖。
            if target.is_none() || old.get("POSITION").is_some() {
                changed |= append(glb, draft, binary, dest, "NORMAL", source, old_normal.as_ref(), &normals, 3)?;
            }
            if !tangents.is_empty() {
                changed |= append(glb, draft, binary, dest, "TANGENT", source, old_tangent.as_ref(),
                    &tangents, if target.is_some() { 3 } else { 4 })?;
            }
        }
    }
    Ok(changed)
}
