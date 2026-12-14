//! 挤出顶帽沿用原角属性；独立侧壁根据真实几何和 UV 重建方向。

use super::{AttributeData, GlbStructure, PrimitiveTopologyEdit, Value, VertexSource, Vec3, index_value};
use bevy::math::{DVec2, DVec3};
use serde_json::Map;
use std::collections::{BTreeSet, HashMap};

/// 每个侧壁拥有自己的四个角，不能与顶帽或相邻侧壁共享法线及 UV。
#[derive(Default)]
pub(super) struct Extrusion {
    sides: Vec<[usize; 4]>,
}

impl Extrusion {
    pub(super) fn validate(edit: &PrimitiveTopologyEdit<'_>, old: &[Vec3], weights: &[Vec<(usize, f64)>],
        edits: &[PrimitiveTopologyEdit<'_>]) -> Result<Self, String> {
        let mut keys = BTreeSet::new();
        let mut has_extrusion = false;
        for (index, vertex) in edit.vertices.iter().enumerate() {
            let VertexSource::Extruded { offset, side, .. } = vertex else { continue; };
            has_extrusion = true;
            if !offset.is_finite() || !same_offset_position(old, &weights[index], *offset, edit.positions[index]) {
                return Err("挤出顶点与原角及明确偏移不一致".into());
            }
            if let Some(side) = side { keys.insert(side.corners); }
        }
        if !has_extrusion { return Ok(Self::default()); }
        // 连通区可以跨材质，内部图元只有顶帽。每个位移必须在本次事务中有真实侧壁，
        // 不连通的区域可沿不同法线移动；单个侧壁仍须与本图元的顶帽同向同距。
        let key = |offset: Vec3| offset.to_array().map(|v| if v == 0.0 { 0 } else { v.to_bits() });
        let caps = edit.vertices.iter().filter_map(|vertex| match vertex {
            VertexSource::Extruded { offset, side: None, .. } => Some(key(*offset)),
            _ => None,
        }).collect::<BTreeSet<_>>();
        if caps.is_empty() { return Err("挤出缺少独立顶帽".into()); }
        let mut pending = caps.clone();
        for vertex in edits.iter().flat_map(|edit| edit.vertices) {
            if let VertexSource::Extruded { offset, side: Some(_), .. } = vertex && *offset != Vec3::ZERO {
                pending.remove(&key(*offset));
                if pending.is_empty() { break; }
            }
        }
        if !pending.is_empty() { return Err("挤出顶帽的偏移缺少对应侧壁".into()); }

        let mut sides = Vec::with_capacity(keys.len());
        let mut owners = HashMap::new();
        for corners in keys {
            let corners = corners.map(|index| index as usize);
            if corners.iter().any(|index| *index >= edit.vertices.len())
                || corners.iter().copied().collect::<BTreeSet<_>>().len() != 4 {
                return Err("挤出侧壁的四个角无效".into());
            }
            let mut offsets = [Vec3::ZERO; 4];
            for (corner, &index) in corners.iter().enumerate() {
                let VertexSource::Extruded { offset, side: Some(side), .. } = &edit.vertices[index] else {
                    return Err("挤出侧壁没有完整的独立角来源".into());
                };
                if side.corners.map(|value| value as usize) != corners || side.corner as usize != corner
                    || owners.insert(index, sides.len()).is_some() {
                    return Err("挤出侧壁的角身份发生冲突".into());
                }
                offsets[corner] = *offset;
            }
            if weights[corners[0]] != weights[corners[3]] || weights[corners[1]] != weights[corners[2]]
                || offsets[0] != Vec3::ZERO || offsets[1] != Vec3::ZERO
                || offsets[2] == Vec3::ZERO || offsets[2] != offsets[3]
                || !caps.contains(&key(offsets[2])) {
                return Err("挤出侧壁的原角或偏移不一致".into());
            }
            side_frame(corners.map(|index| edit.positions[index].as_dvec3()))?;
            sides.push(corners);
        }
        let mut triangles = vec![[false; 2]; sides.len()];
        for triangle in edit.indices.chunks_exact(3) {
            let side = triangle.iter().find_map(|index| owners.get(&(*index as usize)).copied());
            let Some(side) = side else { continue; };
            let corners = sides[side];
            let actual = [triangle[0] as usize, triangle[1] as usize, triangle[2] as usize];
            let slot = if actual == [corners[0], corners[1], corners[2]] { 0 }
                else if actual == [corners[0], corners[2], corners[3]] { 1 }
                else { return Err("挤出侧壁与其他面共用了角或绕序错误".into()); };
            if std::mem::replace(&mut triangles[side][slot], true) {
                return Err("挤出侧壁三角形重复".into());
            }
        }
        if triangles.iter().any(|seen| *seen != [true, true]) {
            return Err("挤出侧壁缺少完整三角形".into());
        }
        Ok(Self { sides })
    }

    pub(super) fn affects_attribute(&self, name: &str) -> bool {
        !self.sides.is_empty() && (matches!(name, "NORMAL" | "TANGENT") || name.starts_with("TEXCOORD_"))
    }

    pub(super) fn affects_morph(&self, name: &str) -> bool {
        !self.sides.is_empty() && matches!(name, "NORMAL" | "TANGENT")
    }

    pub(super) fn write_attribute(&self, glb: &GlbStructure, primitive: &Value, name: &str,
        source: &AttributeData, weights: &[Vec<(usize, f64)>], positions: &[Vec3], bytes: &mut [u8]) -> Result<(), String> {
        if !self.affects_attribute(name) { return Ok(()); }
        if name.starts_with("TEXCOORD_") && source.dimensions != 2
            || name == "NORMAL" && source.dimensions != 3
            || name == "TANGENT" && source.dimensions != 4 {
            return Err(format!("挤出属性 {name} 的维度无效"));
        }
        let tangent_uv = if name == "TANGENT" { Some(tangent_uv(glb, primitive)?) } else { None };
        for &corners in &self.sides {
            let points = corners.map(|index| positions[index].as_dvec3());
            if name.starts_with("TEXCOORD_") {
                let uv = side_uv(source, weights, corners, points)?;
                for (corner, index) in corners.into_iter().enumerate() {
                    write_floats(bytes, index, 2, &uv[corner].to_array())?;
                }
            } else if name == "NORMAL" {
                let normal = side_frame(points)?;
                for index in corners { write_floats(bytes, index, 3, &normal.to_array())?; }
            } else if let Some(uv_source) = &tangent_uv {
                let uv = side_uv(uv_source, weights, corners, points)?;
                let (tangent, handedness) = side_tangent(points, uv)?;
                for index in corners {
                    write_floats(bytes, index, 4, &[tangent.x, tangent.y, tangent.z, handedness])?;
                }
            }
        }
        Ok(())
    }

    /// glTF 只存储方向差值。新侧壁以目标形状重算方向后减去基础方向。
    pub(super) fn write_morph_direction(&self, glb: &GlbStructure, primitive: &Value,
        target: &Map<String, Value>, name: &str, weights: &[Vec<(usize, f64)>],
        positions: &[Vec3], bytes: &mut [u8]) -> Result<(), String> {
        if !self.affects_morph(name) { return Ok(()); }
        let attributes = primitive.get("attributes").and_then(Value::as_object).ok_or("图元缺少顶点属性")?;
        if !attributes.contains_key(name) { return Err(format!("形态 {name} 缺少基础方向")); }
        let position = target.get("POSITION")
            .map(|position| glb.read_vertex_accessor(index_value(position)?)).transpose()?;
        if position.as_ref().is_some_and(|position| position.dimensions != 3) {
            return Err("形态目标 POSITION 的维度无效".into());
        }
        let tangent_uv = if name == "TANGENT" { Some(tangent_uv(glb, primitive)?) } else { None };
        for &corners in &self.sides {
            let base = corners.map(|index| positions[index].as_dvec3());
            let mut deformed = base;
            // glTF 允许只提供方向目标；没有 POSITION 表示形态不改变侧壁几何。
            if let Some(position) = &position {
                for (corner, index) in corners.into_iter().enumerate() {
                    deformed[corner] += source_vec3(position, &weights[index])?;
                }
            }
            let delta = if name == "NORMAL" {
                side_frame(deformed)? - side_frame(base)?
            } else {
                let uv = side_uv(tangent_uv.as_ref().expect("切线需要 UV"), weights, corners, base)?;
                let (original, original_sign) = side_tangent(base, uv)?;
                let (target, target_sign) = side_tangent(deformed, uv)?;
                if original_sign != target_sign { return Err("形态改变了侧壁切线手性，glTF 无法表示".into()); }
                target - original
            };
            for index in corners { write_floats(bytes, index, 3, &delta.to_array())?; }
        }
        Ok(())
    }
}

fn same_offset_position(old: &[Vec3], sources: &[(usize, f64)], offset: Vec3, position: Vec3) -> bool {
    (0..3).all(|axis| {
        let (sum, magnitude) = sources.iter().fold((offset[axis] as f64, (offset[axis] as f64).abs()),
            |(sum, magnitude), &(index, weight)| {
                let term = old[index][axis] as f64 * weight;
                (sum + term, magnitude + term.abs())
            });
        let actual = position[axis] as f64;
        let rounding = (magnitude + actual.abs()) * f32::EPSILON as f64 * 2.0 + f32::from_bits(1) as f64;
        (sum - actual).abs() <= rounding
    })
}

fn source_vec3(source: &AttributeData, weights: &[(usize, f64)]) -> Result<DVec3, String> {
    let mut result = DVec3::ZERO;
    for &(index, weight) in weights {
        let value = source.element(index)?;
        result += DVec3::new(source.component(value, 0)?, source.component(value, 1)?,
            source.component(value, 2)?) * weight;
    }
    if !result.is_finite() { return Err("挤出来源含无效的形态差值".into()); }
    Ok(result)
}

fn side_frame(points: [DVec3; 4]) -> Result<DVec3, String> {
    let cross = (points[1] - points[0]).cross(points[3] - points[0]);
    if !cross.is_finite() || cross.length_squared() == 0.0 {
        return Err("挤出侧壁退化，无法重建法线".into());
    }
    Ok(cross.normalize())
}

fn side_uv(source: &AttributeData, weights: &[Vec<(usize, f64)>], corners: [usize; 4],
    points: [DVec3; 4]) -> Result<[DVec2; 4], String> {
    if source.dimensions != 2 { return Err("挤出侧壁 UV 维度无效".into()); }
    let mut original = [DVec2::ZERO; 2];
    for (corner, index) in corners[..2].iter().copied().enumerate() {
        for &(source_index, weight) in &weights[index] {
            let element = source.element(source_index)?;
            original[corner] += DVec2::new(source.component(element, 0)?, source.component(element, 1)?) * weight;
        }
    }
    let edge = (points[1] - points[0]).length();
    let height = (points[3] - points[0]).length();
    if edge == 0.0 || height == 0.0 || !edge.is_finite() || !height.is_finite() {
        return Err("挤出侧壁退化，无法重建 UV".into());
    }
    let mut uv_edge = original[1] - original[0];
    if uv_edge.length_squared() == 0.0 {
        // 来源 UV 完全重合时，在新侧壁上建立局部平面坐标；原顶帽 UV 不受影响。
        uv_edge = DVec2::new(edge, 0.0);
        original[1] = original[0] + uv_edge;
    }
    let up = DVec2::new(-uv_edge.y, uv_edge.x) * (height / edge);
    let uv = [original[0], original[1], original[1] + up, original[0] + up];
    if uv.iter().any(|value| !value.is_finite()) { return Err("挤出侧壁 UV 超出浮点范围".into()); }
    Ok(uv)
}

fn side_tangent(points: [DVec3; 4], uv: [DVec2; 4]) -> Result<(DVec3, f64), String> {
    let normal = side_frame(points)?;
    let (edge, up) = (points[1] - points[0], points[3] - points[0]);
    let (du, dv) = (uv[1] - uv[0], uv[3] - uv[0]);
    let determinant = du.x * dv.y - du.y * dv.x;
    if !determinant.is_finite() || determinant == 0.0 { return Err("挤出侧壁 UV 无法生成切线".into()); }
    let tangent = (edge * dv.y - up * du.y) / determinant;
    let bitangent = (up * du.x - edge * dv.x) / determinant;
    let tangent = tangent - normal * normal.dot(tangent);
    if !tangent.is_finite() || tangent.length_squared() == 0.0 || !bitangent.is_finite() {
        return Err("挤出侧壁切线无效".into());
    }
    let tangent = tangent.normalize();
    let handedness = if normal.cross(tangent).dot(bitangent) < 0.0 { -1.0 } else { 1.0 };
    Ok((tangent, handedness))
}

fn tangent_uv(glb: &GlbStructure, primitive: &Value) -> Result<AttributeData, String> {
    let material = primitive.get("material").map(index_value).transpose()?;
    let info = material.and_then(|index| glb.json.get("materials")?.as_array()?.get(index))
        .and_then(|material| material.get("normalTexture"));
    let channel = info.and_then(|info| info.pointer("/extensions/KHR_texture_transform/texCoord"))
        .or_else(|| info.and_then(|info| info.get("texCoord"))).and_then(Value::as_u64).unwrap_or(0);
    let name = format!("TEXCOORD_{channel}");
    let accessor = primitive.get("attributes").and_then(|attributes| attributes.get(&name))
        .ok_or_else(|| format!("切线对应的 {name} 不存在，无法重建挤出侧壁"))?;
    let source = glb.read_vertex_accessor(index_value(accessor)?)?;
    if source.dimensions != 2 { return Err(format!("{name} 的维度无效")); }
    Ok(source)
}

fn write_floats(bytes: &mut [u8], vertex: usize, dimensions: usize, values: &[f64]) -> Result<(), String> {
    for (component, value) in values.iter().copied().enumerate() {
        let value = value as f32;
        if !value.is_finite() { return Err("挤出属性超出浮点范围".into()); }
        let start = (vertex * dimensions + component) * 4;
        bytes.get_mut(start..start + 4).ok_or("挤出属性缓冲长度无效")?.copy_from_slice(&value.to_le_bytes());
    }
    Ok(())
}
