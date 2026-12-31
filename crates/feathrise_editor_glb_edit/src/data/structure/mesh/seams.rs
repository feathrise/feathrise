//! 手工 UV 缝属于作者网格，边身份沿用实际图元和三角索引流，独立于贴图与 UV0 是否存在。

use super::{GlbStructure, PrimitiveTopologyEdit, VertexSource, index_value, object_at};
use super::polygons::{Primitive, digest};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};

pub(super) const KEY: &str = "feathriseUvSeams";
type Edge = (usize, usize);

#[cfg(test)]
mod tests;

fn validate(parts: &[Primitive], edges: &[Edge]) -> Result<(), String> {
    for &(primitive, corner) in edges {
        let (positions, indices) = parts.get(primitive).ok_or("UV 接缝图元已变化")?;
        if corner / 3 >= indices.len() / 3 || indices[corner] == indices[next(corner)]
            || [corner, next(corner)].iter().any(|&i| indices[i] as usize >= positions.len()) {
            return Err("UV 接缝引用的三角边无效".into());
        }
    }
    Ok(())
}

fn next(corner: usize) -> usize {
    corner / 3 * 3 + (corner + 1) % 3
}

fn validate_boundaries(extras: &Value, parts: &[Primitive], hash: &str, edges: &[Edge]) -> Result<(), String> {
    if let Some(data) = extras.get(super::polygons::KEY)
        && let Ok(faces) = super::polygons::decode(data, parts, hash)
    {
        // 边界保存的是代表角，UV 拆点后可能与实际起始角不同。用该编辑面内的有向几何边核对。
        let requested: HashSet<_> = edges.iter().copied().collect();
        for face in faces {
            let (positions, indices) = &parts[face.primitive];
            let point = |i: usize| positions[indices[i] as usize];
            for triangle in face.triangles {
                for i in triangle * 3..triangle * 3 + 3 {
                    if requested.contains(&(face.primitive, i)) && !face.boundary.iter().enumerate().any(|(j, &a)|
                        point(a) == point(i) && point(face.boundary[(j+1) % face.boundary.len()]) == point(next(i)))
                    {
                        return Err("不能在多边面内部的三角对角线上标记 UV 接缝".into());
                    }
                }
            }
        }
    }
    Ok(())
}

pub(super) fn decode(data: &Value, parts: &[Primitive], hash: &str) -> Result<Vec<Edge>, String> {
    if data["version"] != 1 || data["hash"].as_str() != Some(hash) {
        return Err("网格的 UV 接缝已过期".into());
    }
    let mut edges = Vec::new();
    for pair in data["edges"].as_array().ok_or("UV 接缝数组无效")? {
        let [primitive, corner] = pair.as_array().map(Vec::as_slice).unwrap_or_default() else {
            return Err("UV 接缝边无效".into());
        };
        edges.push((index_value(primitive)?, index_value(corner)?));
    }
    validate(parts, &edges)?;
    edges.sort_unstable();
    edges.dedup();
    Ok(edges)
}

impl GlbStructure {
    /// 按 (图元, 起始角) 排序，查询和分岛均可二分。外部修改使摘要失效时不沿用旧边号。
    pub fn uv_seams(&self, node: usize) -> Result<Vec<Edge>, String> {
        let mesh = self.node(node)?.mesh.ok_or("所选节点没有网格")?;
        let Some(data) = object_at(&self.json, "meshes", mesh)?["extras"].get(KEY) else {
            return Ok(Vec::new());
        };
        let parts = self.polygon_parts(mesh)?;
        Ok(decode(data, &parts, &digest(&parts)).unwrap_or_default())
    }

    /// 同一条几何边的两侧可跨图元。仅修改调用方指定的实际角，不按位置猜测另一侧。
    pub fn set_uv_seams(&mut self, node: usize, edges: &[Edge], marked: bool) -> Result<bool, String> {
        let index = self.node(node)?.mesh.ok_or("所选节点没有网格")?;
        let parts = self.polygon_parts(index)?;
        validate(&parts, edges)?;
        let hash = digest(&parts);
        let extras = &object_at(&self.json, "meshes", index)?["extras"];
        if marked { validate_boundaries(extras, &parts, &hash, edges)?; }
        let mut current = extras.get(KEY)
            .and_then(|data| decode(data, &parts, &hash).ok()).unwrap_or_default()
            .into_iter().collect::<BTreeSet<_>>();
        let count = current.len();
        for &edge in edges {
            if marked { current.insert(edge); } else { current.remove(&edge); }
        }
        if count == current.len() { return Ok(false); }
        self.publish_mesh_extra(node, index, KEY, encode(&current.into_iter().collect::<Vec<_>>(), &hash))
    }

    /// UV 拆点保留原角序，分材质与拓扑操作先显式换算角身份，再写入新摘要。
    pub(super) fn replace_uv_seams(&mut self, node: usize, edges: &[Edge]) -> Result<bool, String> {
        let index = self.node(node)?.mesh.ok_or("所选节点没有网格")?;
        if edges.is_empty() { return self.publish_mesh_extra(node, index, KEY, None); }
        let parts = self.polygon_parts(index)?;
        validate(&parts, edges)?;
        let hash = digest(&parts);
        validate_boundaries(&object_at(&self.json, "meshes", index)?["extras"], &parts, &hash, edges)?;
        let mut sorted = edges.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        self.publish_mesh_extra(node, index, KEY, encode(&sorted, &hash))
    }

    /// 图元尚未发布时，按已经核对过的输出位置和索引重建映射，避免二次分离整份网格。
    pub(super) fn stage_topology_seams(&self, index: usize, mesh: &mut Value,
        edits: &[PrimitiveTopologyEdit<'_>]) -> Result<(), String>
    {
        let Some(data) = mesh["extras"].get(KEY) else { return Ok(()); };
        let mut parts = self.polygon_parts(index)?;
        let mut edges = remap(decode(data, &parts, &digest(&parts)).unwrap_or_default(), edits);
        edges.sort_unstable();
        if edges.is_empty() {
            mesh["extras"].as_object_mut().expect("接缝位于 extras 对象").remove(KEY);
        } else {
            for edit in edits {
                parts[edit.primitive] = (edit.positions.to_vec(), edit.indices.to_vec());
            }
            validate(&parts, &edges)?;
            mesh["extras"][KEY] = encode(&edges, &digest(&parts)).expect("已有接缝");
        }
        Ok(())
    }
}

fn encode(edges: &[Edge], hash: &str) -> Option<Value> {
    (!edges.is_empty()).then(|| json!({"version":1, "hash":hash, "edges":edges}))
}

// 拓扑工具会重排三角和顶点。仅沿原端点或同一条边上的插值参数传递缝，不用空间近邻猜测。
#[derive(Clone, Copy)]
enum Origin {
    Point(usize),
    Segment(usize, usize, f64),
    Mirror(usize),
}

fn origin(source: &VertexSource, primitive: usize) -> Option<Origin> {
    use VertexSource::*;
    let weights = match source {
        Original(i) | Smooth { source: i, .. } => return Some(Origin::Point(*i)),
        Offset { source, flipped, .. } => return Some(if *flipped { Origin::Mirror(*source) } else { Origin::Point(*source) }),
        MirroredX(i) => return Some(Origin::Mirror(*i)),
        Interpolated(weights) | InterpolatedOffset { weights, .. } | Reversed(weights) => weights,
        Refined { corner, .. } | Extruded { source: corner, side: None, .. } => return origin(corner, primitive),
        Beveled(corner) if corner.offset == bevy::math::Vec3::ZERO && corner.source.primitive == primitive => &corner.source.weights,
        Welded(points) => {
            let mut local = points.iter().filter(|(p, _)| *p == primitive);
            let index = local.next()?.1;
            return local.next().is_none().then_some(Origin::Point(index));
        }
        _ => return None,
    };
    let mut nonzero = weights.iter().copied().filter(|&(_, w)| w > 0.);
    let (a, x) = nonzero.next()?;
    let Some((b, y)) = nonzero.next() else { return Some(Origin::Point(a)); };
    if nonzero.next().is_some() || a == b { return None; }
    Some(if a < b { Origin::Segment(a, b, y / (x + y)) }
         else { Origin::Segment(b, a, x / (x + y)) })
}

fn source_edge(a: Origin, b: Origin) -> Option<(usize, usize)> {
    use Origin::*;
    match (a, b) {
        (Point(x), Point(y)) => Some((x, y)),
        (Mirror(x), Mirror(y)) => Some((y, x)),
        (Point(x), Segment(u, v, _)) if x == u || x == v => Some((x, if x == u { v } else { u })),
        (Segment(u, v, _), Point(y)) if y == u || y == v => Some((if y == u { v } else { u }, y)),
        (Segment(a, b, t), Segment(x, y, s)) if a == x && b == y && t != s => {
            Some(if t < s { (a, b) } else { (b, a) })
        }
        _ => None,
    }
}

fn remap(edges: Vec<Edge>, edits: &[PrimitiveTopologyEdit<'_>]) -> Vec<Edge> {
    if edges.is_empty() { return edges; }
    let mut old = BTreeMap::<usize, HashSet<usize>>::new();
    for (p, i) in edges { old.entry(p).or_default().insert(i); }
    let mut result = Vec::new();
    for edit in edits {
        let p = edit.primitive;
        if edit.expected_indices == edit.indices && edit.vertices.iter().enumerate()
            .all(|(i, v)| matches!(v, VertexSource::Original(j) if *j == i)) { continue; }
        let Some(marked) = old.remove(&p) else { continue; };
        // 方向写入已验证三角不重排。交换角 1、2 后，旧有向边 0、1、2 分别落在 2、1、0。
        if edit.vertices.iter().any(|v| matches!(v, VertexSource::Recalculated(_) | VertexSource::Flipped(_))) {
            for corner in marked {
                let base = corner / 3 * 3;
                let flipped = edit.expected_indices[base..base+3] != edit.indices[base..base+3];
                result.push((p, if flipped { base + 2 - corner % 3 } else { corner }));
            }
            continue;
        }
        let pair = |i: usize| (edit.expected_indices[i] as usize, edit.expected_indices[next(i)] as usize);
        let mut allowed: HashSet<_> = marked.iter().map(|&i| pair(i)).collect();
        // 非流形的重复同向边若标记不一致，源顶点对不能唯一指向其中一侧。
        for i in 0..edit.expected_indices.len() {
            if !marked.contains(&i) { allowed.remove(&pair(i)); }
        }
        let sources: Vec<_> = edit.vertices.iter().map(|v| origin(v, p)).collect();
        for i in 0..edit.indices.len() {
            let (a, b) = (edit.indices[i] as usize, edit.indices[next(i)] as usize);
            // 反向裁剪后的起始角落在原边终点一侧。先交换来源再还原插值区间，不能把对侧未标记的缝也带上。
            let (a, b) = if matches!(edit.vertices[a], VertexSource::Reversed(_)) { (b, a) } else { (a, b) };
            if let (Some(from), Some(to)) = (sources[a], sources[b])
                && source_edge(from, to).is_some_and(|edge| allowed.contains(&edge)) {
                result.push((p, i));
            }
        }
    }
    for (p, corners) in old { result.extend(corners.into_iter().map(|i| (p, i))); }
    result
}
