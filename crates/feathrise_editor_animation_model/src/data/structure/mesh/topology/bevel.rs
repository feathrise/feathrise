//! 倒角新面拥有独立方向和连续平面 UV；边界来源必须在蒙皮与形态下保持闭合。

use super::{AttributeData, GlbStructure, PrimitiveTopologyEdit, PrimitiveVertexSource, Value, Vec3, VertexSource, index_value};
use bevy::math::{DVec2, DVec3};
use std::{collections::{BTreeMap, BTreeSet, HashMap}, sync::Arc};

#[derive(Default)]
pub(super) struct Bevel {
    triangles: Vec<([usize; 3], [Vec3; 3])>,
}

impl Bevel {
    pub(super) fn validate(glb: &GlbStructure, primitives: &[Value], edit: &PrimitiveTopologyEdit<'_>,
        edits: &[PrimitiveTopologyEdit<'_>]) -> Result<Self, String> {
        let mut triangles = BTreeMap::<[u32; 3], [Vec3; 3]>::new();
        let mut owners = HashMap::new();
        let mut cache = HashMap::new();
        for (index, vertex) in edit.vertices.iter().enumerate() {
            let VertexSource::Beveled(corner) = vertex else { continue; };
            if corner.corner >= 3 || corner.triangle[corner.corner as usize] as usize != index {
                return Err("倒角新面的角身份无效".into());
            }
            if triangles.insert(corner.triangle, corner.frame).is_some_and(|frame| frame != corner.frame) {
                return Err("同一倒角三角的 UV 参考系不一致".into());
            }
            let primary = seam(glb, primitives, edits, &corner.source, corner.offset, edit.positions[index], &mut cache)?;
            for source in &corner.alternatives {
                let other = seam(glb, primitives, edits, source, corner.offset, edit.positions[index], &mut cache)?;
                if !same_seam(&primary, &other) {
                    return Err("倒角边界的蒙皮或形态目标不一致，变形后无法保持闭合".into());
                }
            }
        }
        if triangles.is_empty() { return Ok(Self::default()); }
        if edit.vertices.iter().any(|vertex| matches!(vertex, VertexSource::Extruded { .. })) {
            return Err("一次拓扑候选不能混合挤出与倒角新面".into());
        }
        let mut output = Vec::with_capacity(triangles.len());
        for (triangle, frame) in triangles {
            let corners = triangle.map(|index| index as usize);
            if corners.iter().any(|&index| index >= edit.vertices.len())
                || corners.into_iter().collect::<BTreeSet<_>>().len() != 3 {
                return Err("倒角三角角点无效".into());
            }
            for (corner, &index) in corners.iter().enumerate() {
                let VertexSource::Beveled(source) = &edit.vertices[index] else {
                    return Err("倒角新面必须使用独立角点".into());
                };
                if source.triangle != triangle || source.corner as usize != corner || source.frame != frame
                    || owners.insert(index, output.len()).is_some() {
                    return Err("倒角新面角点被重复引用".into());
                }
            }
            frame_basis(frame)?;
            triangle_normal(corners.map(|index| edit.positions[index].as_dvec3()))?;
            output.push((corners, frame));
        }
        let mut seen = vec![false; output.len()];
        for triangle in edit.indices.chunks_exact(3) {
            let Some(owner) = triangle.iter().find_map(|index| owners.get(&(*index as usize)).copied()) else { continue; };
            if triangle != output[owner].0.map(|index| index as u32) || std::mem::replace(&mut seen[owner], true) {
                return Err("倒角新面与其他面共用了角或绕序错误".into());
            }
        }
        if seen.iter().any(|seen| !seen) { return Err("倒角新面缺少三角形".into()); }
        Ok(Self { triangles: output })
    }

    pub(super) fn affects_attribute(&self, name: &str) -> bool {
        !self.triangles.is_empty() && (matches!(name, "NORMAL" | "TANGENT") || name.starts_with("TEXCOORD_"))
    }

    pub(super) fn affects_morph(&self, name: &str) -> bool {
        !self.triangles.is_empty() && matches!(name, "NORMAL" | "TANGENT")
    }

    pub(super) fn write_attribute(&self, name: &str, dimensions: usize, positions: &[Vec3],
        bytes: &mut [u8]) -> Result<(), String> {
        if !self.affects_attribute(name) { return Ok(()); }
        let expected = if name == "NORMAL" { 3 } else if name == "TANGENT" { 4 } else { 2 };
        if dimensions != expected { return Err(format!("倒角属性 {name} 的维度无效")); }
        for &(corners, frame) in &self.triangles {
            let points = corners.map(|index| positions[index].as_dvec3());
            let uv = surface_uv(frame, points)?;
            if name == "NORMAL" {
                let normal = triangle_normal(points)?;
                for index in corners { write(bytes, index, 3, &normal.to_array())?; }
            } else if name == "TANGENT" {
                let (tangent, sign) = triangle_tangent(points, uv)?;
                for index in corners { write(bytes, index, 4, &[tangent.x, tangent.y, tangent.z, sign])?; }
            } else {
                for (corner, index) in corners.into_iter().enumerate() { write(bytes, index, 2, &uv[corner].to_array())?; }
            }
        }
        Ok(())
    }

    pub(super) fn write_morph(&self, name: &str, position: Option<&AttributeData>,
        weights: &[Vec<(usize, f64)>], positions: &[Vec3], bytes: &mut [u8]) -> Result<(), String> {
        if !self.affects_morph(name) { return Ok(()); }
        for &(corners, frame) in &self.triangles {
            let base = corners.map(|index| positions[index].as_dvec3());
            let mut deformed = base;
            if let Some(position) = position {
                if position.dimensions != 3 { return Err("倒角形态位置维度无效".into()); }
                for (corner, &index) in corners.iter().enumerate() {
                    deformed[corner] += vector(position, &weights[index])?;
                }
            }
            let delta = if name == "NORMAL" { triangle_normal(deformed)? - triangle_normal(base)? } else {
                let uv = surface_uv(frame, base)?;
                let (before, sign) = triangle_tangent(base, uv)?;
                let (after, deformed_sign) = triangle_tangent(deformed, uv)?;
                if sign != deformed_sign { return Err("形态改变倒角切线手性，glTF 无法表示".into()); }
                after - before
            };
            for index in corners { write(bytes, index, 3, &delta.to_array())?; }
        }
        Ok(())
    }
}

fn frame_basis(frame: [Vec3; 3]) -> Result<(DVec3, DVec3, DVec3), String> {
    let [origin, a, b] = frame.map(Vec3::as_dvec3);
    let u = (a - origin).try_normalize().ok_or("倒角 UV 参考轴退化")?;
    let normal = (a - origin).cross(b - origin).try_normalize().ok_or("倒角 UV 参考面退化")?;
    Ok((origin, u, normal.cross(u)))
}

fn surface_uv(frame: [Vec3; 3], points: [DVec3; 3]) -> Result<[DVec2; 3], String> {
    let (origin, u, v) = frame_basis(frame)?;
    Ok(points.map(|point| DVec2::new((point - origin).dot(u), (point - origin).dot(v))))
}

fn triangle_normal(points: [DVec3; 3]) -> Result<DVec3, String> {
    (points[1] - points[0]).cross(points[2] - points[0]).try_normalize()
        .ok_or_else(|| "倒角三角退化，无法重建法线".into())
}

fn triangle_tangent(points: [DVec3; 3], uv: [DVec2; 3]) -> Result<(DVec3, f64), String> {
    let normal = triangle_normal(points)?;
    let (edge, other) = (points[1] - points[0], points[2] - points[0]);
    let (du, dv) = (uv[1] - uv[0], uv[2] - uv[0]);
    let determinant = du.x * dv.y - du.y * dv.x;
    if !determinant.is_finite() || determinant == 0.0 { return Err("倒角 UV 无法生成切线".into()); }
    let tangent = (edge * dv.y - other * du.y) / determinant;
    let bitangent = (other * du.x - edge * dv.x) / determinant;
    let tangent = (tangent - normal * normal.dot(tangent)).try_normalize().ok_or("倒角切线退化")?;
    Ok((tangent, if normal.cross(tangent).dot(bitangent) < 0.0 { -1.0 } else { 1.0 }))
}

fn write(bytes: &mut [u8], vertex: usize, dimensions: usize, values: &[f64]) -> Result<(), String> {
    for (component, value) in values.iter().copied().enumerate() {
        let value = value as f32;
        if !value.is_finite() { return Err("倒角属性超出浮点范围".into()); }
        let start = (vertex * dimensions + component) * 4;
        bytes.get_mut(start..start + 4).ok_or("倒角属性缓冲长度无效")?.copy_from_slice(&value.to_le_bytes());
    }
    Ok(())
}

fn vector(data: &AttributeData, weights: &[(usize, f64)]) -> Result<DVec3, String> {
    let mut value = DVec3::ZERO;
    for &(index, weight) in weights {
        let element = data.element(index)?;
        value += DVec3::new(data.component(element, 0)?, data.component(element, 1)?, data.component(element, 2)?) * weight;
    }
    Ok(value)
}

type Cache = HashMap<usize, Arc<AttributeData>>;
fn accessor(glb: &GlbStructure, cache: &mut Cache, value: &Value) -> Result<Arc<AttributeData>, String> {
    let index = index_value(value)?;
    if let Some(data) = cache.get(&index) { return Ok(data.clone()); }
    let data = Arc::new(glb.read_vertex_accessor(index)?);
    cache.insert(index, data.clone());
    Ok(data)
}

struct Seam {
    joints: BTreeMap<u16, f64>,
    morphs: Vec<DVec3>,
}

fn seam(glb: &GlbStructure, primitives: &[Value], edits: &[PrimitiveTopologyEdit<'_>],
    source: &PrimitiveVertexSource, offset: Vec3, point: Vec3, cache: &mut Cache) -> Result<Seam, String> {
    let input = edits.iter().find(|edit| edit.primitive == source.primitive).ok_or("倒角边界缺少冻结图元")?;
    let weights = VertexSource::Interpolated(source.weights.clone()).weights(input.expected_positions.len())?;
    if !super::same_offset_position(input.expected_positions, &weights, offset, point) {
        return Err("倒角边界的来源位置不一致".into());
    }
    let primitive = primitives.get(source.primitive).ok_or("倒角边界图元已改变")?;
    let attributes = primitive.get("attributes").and_then(Value::as_object).ok_or("倒角边界缺少属性")?;
    let mut joints = BTreeMap::<u16, f64>::new();
    for (name, joint) in attributes.iter().filter(|(name, _)| name.starts_with("JOINTS_")) {
        let suffix = &name[7..];
        let value = attributes.get(&format!("WEIGHTS_{suffix}")).ok_or("倒角边界蒙皮缺少权重")?;
        let joint = accessor(glb, cache, joint)?;
        let value = accessor(glb, cache, value)?;
        if joint.dimensions != 4 || value.dimensions != 4 { return Err("倒角边界蒙皮维度无效".into()); }
        for &(index, factor) in &weights {
            let a = joint.element(index)?;
            let b = value.element(index)?;
            for component in 0..4 {
                let id = joint.component(a, component)?;
                let weight = value.component(b, component)?;
                if id < 0.0 || id > u16::MAX as f64 || id.fract() != 0.0 || weight < 0.0 {
                    return Err("倒角边界蒙皮数据无效".into());
                }
                if weight > 0.0 { *joints.entry(id as u16).or_default() += factor * weight; }
            }
        }
    }
    if attributes.keys().filter(|name| name.starts_with("WEIGHTS_"))
        .any(|name| !attributes.contains_key(&format!("JOINTS_{}", &name[8..]))) {
        return Err("倒角边界蒙皮缺少关节".into());
    }
    let sum: f64 = joints.values().sum();
    if !joints.is_empty() {
        if !sum.is_finite() || sum <= 0.0 { return Err("倒角边界没有有效蒙皮权重".into()); }
        for value in joints.values_mut() { *value /= sum; }
    }
    let mut morphs = Vec::new();
    if let Some(targets) = primitive.get("targets") {
        for target in targets.as_array().ok_or("倒角边界形态目标无效")? {
            let delta = if let Some(position) = target.get("POSITION") {
                let position = accessor(glb, cache, position)?;
                if position.dimensions != 3 { return Err("倒角边界形态位置维度无效".into()); }
                vector(&position, &weights)?
            } else { DVec3::ZERO };
            morphs.push(delta);
        }
    }
    Ok(Seam { joints, morphs })
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= (a.abs() + b.abs()) * f64::from(f32::EPSILON) * 8.0 + f64::from(f32::MIN_POSITIVE)
}

fn same_seam(a: &Seam, b: &Seam) -> bool {
    a.joints.keys().chain(b.joints.keys()).all(|joint|
        close(*a.joints.get(joint).unwrap_or(&0.0), *b.joints.get(joint).unwrap_or(&0.0)))
        && a.morphs.len() == b.morphs.len()
        && a.morphs.iter().zip(&b.morphs).all(|(a, b)|
            close(a.x, b.x) && close(a.y, b.y) && close(a.z, b.z))
}
