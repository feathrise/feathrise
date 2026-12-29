//! 平滑、重算与翻面共用方向通道写入。保留每个 UV 角的属性、切线手性和形态差量。
use super::{AttributeData, GlbStructure, PrimitiveTopologyEdit, Value, VertexSource, Vec3, index_value};
use bevy::math::DVec3;
use serde_json::json;
use std::collections::HashMap;

fn attribute(glb: &GlbStructure, object: &Value, name: &str, count: usize, dimensions: usize)
    -> Result<Option<AttributeData>, String> {
    let Some(value) = object.get(name) else { return Ok(None); };
    let data = glb.read_vertex_accessor(index_value(value)?)?;
    if data.dimensions != dimensions || data.count != count {
        return Err(format!("方向编辑时 {name} 的维度或顶点数不匹配"));
    }
    Ok(Some(data))
}

fn vector(data: &AttributeData, index: usize) -> Result<Vec3, String> {
    let row = data.element(index)?;
    let value = Vec3::new(data.component(row, 0)? as f32, data.component(row, 1)? as f32, data.component(row, 2)? as f32);
    if !value.is_finite() { return Err("方向编辑来源含无效向量".into()); }
    Ok(value)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode { Smooth, Recalculate, Flip }

#[derive(Clone, Copy)]
struct Corner {
    source: usize,
    point: usize,
}

/// 法线工具只允许原三角逆序。翻转部分面时，复制的顶点必须仍逐角指向同一个旧顶点。
fn prepare(glb: &GlbStructure, edits: &[PrimitiveTopologyEdit<'_>], mode: Mode, mesh: &mut Value,
    draft: &mut Value, binary: &mut Vec<u8>) -> Result<Vec<Vec<Corner>>, String> {
    let mut offset = 0;
    let mut result = Vec::with_capacity(edits.len());
    for edit in edits {
        let count = edit.expected_positions.len();
        let mut corners = Vec::with_capacity(edit.vertices.len());
        for (i, v) in edit.vertices.iter().enumerate() {
            let (source, point) = match (mode, v) {
                (Mode::Smooth, VertexSource::Smooth { source, point }) => (*source, *point),
                (Mode::Recalculate, VertexSource::Recalculated(source))
                | (Mode::Flip, VertexSource::Original(source) | VertexSource::Flipped(source)) => (*source, offset + i),
                _ => return Err("不能将法线操作与其他拓扑变更混用".into()),
            };
            if edit.expected_positions.get(source) != Some(&edit.positions[i])
                || i < count && i != source || i >= count && !matches!(v, VertexSource::Flipped(_)) {
                return Err("法线操作不能移动或重排源顶点".into());
            }
            corners.push(Corner { source, point });
        }
        if corners.len() < count || edit.indices.len() != edit.expected_indices.len() {
            return Err("法线操作不能删除顶点或增减三角".into());
        }
        for (old, new) in edit.expected_indices.chunks_exact(3).zip(edit.indices.chunks_exact(3)) {
            let mut original = [new[0], new[1], new[2]].map(|i| corners[i as usize].source as u32);
            let reversed = old != original;
            if reversed { original.swap(1, 2); }
            if old != original || mode == Mode::Smooth && reversed || mode == Mode::Flip && new.iter().any(|&i|
                matches!(edit.vertices[i as usize], VertexSource::Flipped(_)) != reversed) {
                return Err("法线操作只能翻转原有三角形".into());
            }
        }
        let primitive = &mut mesh["primitives"][edit.primitive];
        if corners.len() > count {
            let sources = corners.iter().map(|v| v.source).collect::<Vec<_>>();
            // 法线与切线将逐角重写，拆点时只复制其他属性，避免追加一整份无人引用的方向访问器。
            let tangent = primitive["attributes"].get("TANGENT").is_some();
            glb.remap_part(draft, binary, primitive, &sources, edit.indices,
                |_,name| name == "NORMAL" || tangent && name == "TANGENT")?;
        } else if edit.indices != edit.expected_indices {
            binary.resize(binary.len().next_multiple_of(4), 0);
            primitive["indices"] = json!(super::append_indices(draft, binary, edit.indices)?);
            primitive["mode"] = json!(4);
        }
        offset += corners.len();
        result.push(corners);
    }
    Ok(result)
}

/// 按顶角权重而非三角数量累计，矩形的对角线不会左右两端的着色。
fn normals(glb: &GlbStructure, primitives: &[Value], edits: &[PrimitiveTopologyEdit<'_>],
    mappings: &[Vec<Corner>], mode: Mode, target: Option<usize>)
    -> Result<HashMap<usize, Vec3>, String> {
    let mut sums = HashMap::<usize, DVec3>::new();
    for (edit, corners) in edits.iter().zip(mappings) {
        if mode == Mode::Flip && edit.indices == edit.expected_indices { continue; }
        let delta = target.map(|t| attribute(glb, &primitives[edit.primitive]["targets"][t], "POSITION",
            edit.expected_positions.len(), 3)).transpose()?.flatten();
        let mut points = Vec::with_capacity(edit.positions.len());
        for (&position, &Corner { source, point }) in edit.positions.iter().zip(corners) {
            let offset = delta.as_ref().map(|a| vector(a, source)).transpose()?.unwrap_or_default();
            points.push((point, position.as_dvec3() + offset.as_dvec3()));
        }
        for tri in edit.indices.chunks_exact(3) {
            let face = [tri[0],tri[1],tri[2]].map(|i| points[i as usize]);
            // 原模型可能已有退化面，沿用跳过无效面、只累计有效面的规则。
            let _ = super::super::accumulate_normals(face, &mut sums);
        }
    }
    sums.into_iter().map(|(id,n)| n.try_normalize().map(|n| (id,n.as_vec3()))
        .ok_or_else(|| "相邻面法线相互抵消，请检查翻面和重复面".to_owned())).collect()
}

fn project(tangent: Vec3, normal: Vec3) -> Vec3 {
    // 近乎平行时直接相减会损失有效位，使新切线仍带显著法向分量。
    normal.cross(tangent).cross(normal).try_normalize().unwrap_or_else(|| normal.any_orthonormal_vector())
}

fn append(glb: &GlbStructure, draft: &mut Value, binary: &mut Vec<u8>, attributes: &mut Value,
    name: &str, source: usize, old: Option<&AttributeData>, data: &[f32], width: usize) -> Result<bool, String> {
    if let Some(old) = old && old.count == data.len()/width {
        let mut equal = true;
        for (i, row) in data.chunks_exact(width).enumerate() {
            let original = old.element(i)?;
            for (j, &value) in row.iter().enumerate() {
                if old.component(original, j).ok().map(|v| v as f32) != Some(value) { equal = false; break; }
            }
            if !equal { break; }
        }
        if equal { return Ok(false); }
    }
    let index = glb.append_float_attribute(draft, binary, source, data, width, false)?;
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
    if edits.len() != primitives.len() || edits.iter().any(|e|
        primitives[e.primitive].get("targets").and_then(Value::as_array).map_or(0, Vec::len) != count) {
        return Err("方向编辑需要完整的图元和形态目标".into());
    }
    let mode = if edits.iter().any(|e| e.vertices.iter().any(|v| matches!(v, VertexSource::Flipped(_)))) { Mode::Flip }
        else if matches!(edits[0].vertices[0], VertexSource::Smooth { .. }) { Mode::Smooth }
        else { Mode::Recalculate };
    let mappings = prepare(glb, edits, mode, mesh, draft, binary)?;
    let base = normals(glb, primitives, edits, &mappings, mode, None)?;
    let mut changed = edits.iter().any(|edit| edit.indices != edit.expected_indices);
    // 逐个形态重建方向并减去新基础方向，不把所有形态的密集法线表同时驻留。
    for target in std::iter::once(None).chain((0..count).map(Some)) {
        let shape = target.filter(|_| mode != Mode::Flip)
            .map(|t| normals(glb, primitives, edits, &mappings, mode, Some(t))).transpose()?;
        for (edit, corners) in edits.iter().zip(&mappings) {
            if mode == Mode::Flip && edit.indices == edit.expected_indices { continue; }
            let p = edit.primitive;
            let n = edit.expected_positions.len();
            let attributes = &primitives[p]["attributes"];
            let original = attribute(glb, attributes, "NORMAL", n, 3)?;
            let tangent = attribute(glb, attributes, "TANGENT", n, 4)?;
            let (old, dest) = if let Some(t) = target {
                (&primitives[p]["targets"][t], &mut mesh["primitives"][p]["targets"][t])
            } else { (attributes, &mut mesh["primitives"][p]["attributes"]) };
            let old_normal = attribute(glb, old, "NORMAL", n, 3)?;
            let old_tangent = attribute(glb, old, "TANGENT", n, if target.is_some() { 3 } else { 4 })?;
            if target.is_some() && (mode == Mode::Flip || old.get("POSITION").is_none())
                && old_normal.is_none() && old_tangent.is_none() { continue; }
            let mut normals = Vec::with_capacity(corners.len()*3);
            let mut tangents = Vec::new();
            for (v, &Corner { source: i, point }) in edit.vertices.iter().zip(corners) {
                let flip = matches!(v, VertexSource::Flipped(_));
                let raw = original.as_ref().and_then(|a| vector(a,i).ok());
                let authored = raw.and_then(Vec3::try_normalize);
                let geometric = base.get(&point).copied().or(authored).unwrap_or(Vec3::Y);
                // 翻面沿用原来的手工着色，重算按每个属性角独立累计，平滑才跨硬边合并。
                let normal = match (mode, flip) {
                    (Mode::Flip, true) => authored.map_or(geometric, |n| -n),
                    (Mode::Flip, false) => raw.unwrap_or(geometric),
                    _ => geometric,
                };
                let reverse = flip || mode == Mode::Recalculate && authored.is_some_and(|n| n.dot(normal) < 0.);
                let next = shape.as_ref().and_then(|table| table.get(&point)).copied().unwrap_or(normal);
                let value = if target.is_none() { normal }
                    else if (mode == Mode::Flip || old.get("POSITION").is_none()) && let Some(data) = &old_normal {
                        let delta = vector(data,i)?;
                        if reverse { -delta } else { delta }
                    } else { next-normal };
                normals.extend_from_slice(&value.to_array());
                if let Some(tangent) = &tangent {
                    let direction = vector(tangent, i).unwrap_or_else(|_| normal.any_orthonormal_vector());
                    let basis = if mode == Mode::Flip && !flip { direction } else { project(direction, normal) };
                    if target.is_some() {
                        let offset = old_tangent.as_ref().map(|a| vector(a,i)).transpose()?.unwrap_or_default();
                        let delta = if mode == Mode::Flip { offset } else { project(direction+offset, next)-basis };
                        tangents.extend_from_slice(&delta.to_array());
                    } else {
                        tangents.extend_from_slice(&basis.to_array());
                        let sign = if tangent.component(tangent.element(i)?, 3).unwrap_or(1.) < 0. { -1. } else { 1. };
                        tangents.push(if reverse { -sign } else { sign });
                    }
                }
            }
            // 拆点后的目标字段可能已换成新访问器，元数据仍从原文档同名属性继承。
            let template = |name: &str| index_value(old.get(name).unwrap_or(&attributes["POSITION"]));
            if target.is_none() || old_normal.is_some() || old.get("POSITION").is_some() && mode != Mode::Flip {
                changed |= append(glb, draft, binary, dest, "NORMAL", template("NORMAL")?, old_normal.as_ref(), &normals, 3)?;
            }
            if !tangents.is_empty() && (target.is_none() || old_tangent.is_some() || mode != Mode::Flip) {
                changed |= append(glb, draft, binary, dest, "TANGENT", template("TANGENT")?, old_tangent.as_ref(),
                    &tangents, if target.is_some() { 3 } else { 4 })?;
            }
        }
    }
    Ok(changed)
}
