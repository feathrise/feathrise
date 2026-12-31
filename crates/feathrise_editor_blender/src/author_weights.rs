//! 作者权重始终按原关节节点和原图元行交接。沿用公共调色板分组和 GLB 写入，禁止截掉高槽或多组影响。
use super::author_surface::Surface;
use bevy::mesh::Indices;
use feathrise_editor_animation_model::data::{
    GlbAuthorSkinParts, GlbSkinPart, GlbSkinPartition, GlbStructure, GlbWeightUpdate, GlbWideWeights,
};
use feathrise_editor_glb_model::joint_palette::{PrimitiveInput, Topology, partition, partition_preserving};
use std::{collections::{BTreeMap, BTreeSet}, sync::atomic::{AtomicBool, Ordering}};

#[cfg(test)]
#[path = "author_weights_tests.rs"]
mod tests;

/// 图元、当前行、全部有效的 (原始关节节点号, 权重)。同笔编辑的拆角和插点先完成，调权采用新行号。
pub(super) type RowEdit<Joint = usize> = (usize, usize, Vec<(Joint, f32)>);

fn active(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) { Err("作者蒙皮编辑已取消".into()) } else { Ok(()) }
}

fn joints(doc: &GlbStructure, skin: usize) -> Result<Vec<usize>, String> {
    let mut seen = BTreeSet::new();
    doc.json()["skins"][skin]["joints"].as_array().ok_or("作者蒙皮缺少关节")?.iter().map(|id| {
        let node = id.as_u64().ok_or("作者蒙皮关节身份无效")? as usize;
        if doc.json()["nodes"].get(node).is_none() || !seen.insert(node) { return Err("作者关节不存在或重复".into()); }
        Ok(node)
    }).collect()
}

fn slots(nodes: &[usize]) -> BTreeMap<usize, usize> {
    nodes.iter().enumerate().map(|(i, &node)| (node, i)).collect()
}

// 与 GlbWideWeights 同一行格式，每行先全部 u32 关节槽，后全部 f32 权重。未调权的来源逐字节复制。
struct Rows {
    sets: usize,
    bytes: Vec<u8>,
}

type Influences = Vec<(u32, f32)>;

impl Rows {
    fn copied(source: &GlbWideWeights<'_>) -> Self {
        Self { sets: source.influence_sets, bytes: source.bytes.to_vec() }
    }

    fn count(&self) -> usize { self.bytes.len() / (self.sets * 32) }

    fn influence(&self, vertex: usize, slot: usize) -> Option<(usize, f32)> {
        if vertex >= self.count() || slot >= self.sets * 4 { return None; }
        let id = vertex * self.sets * 32 + slot * 4;
        let weight = id + self.sets * 16;
        Some((u32::from_le_bytes(self.bytes[id..id+4].try_into().ok()?) as usize,
            f32::from_le_bytes(self.bytes[weight..weight+4].try_into().ok()?)))
    }

    fn replace(&mut self, count: usize, updates: &BTreeMap<usize, Influences>,
        original: impl Fn(usize) -> usize, cancel: &AtomicBool) -> Result<(), String> {
        let sets = updates.values().map(|row| row.len().div_ceil(4)).max().unwrap_or(0).max(self.sets);
        let stride = sets.checked_mul(32).ok_or("作者权重行长度溢出")?;
        let size = count.checked_mul(stride).filter(|&n| u32::try_from(n).is_ok()).ok_or("作者权重超过 GLB 缓冲长度")?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(size).map_err(|_| "无法分配新权重表")?;
        bytes.resize(size, 0);
        for (index, dest) in bytes.chunks_exact_mut(stride).enumerate() {
            if index % 4096 == 0 { active(cancel)?; }
            let (ids, values) = dest.split_at_mut(stride / 2);
            if let Some(changes) = updates.get(&index) {
                for (slot, &(joint, weight)) in changes.iter().enumerate() {
                    ids[slot*4..slot*4+4].copy_from_slice(&joint.to_le_bytes());
                    values[slot*4..slot*4+4].copy_from_slice(&weight.to_le_bytes());
                }
            } else {
                let width = self.sets * 16;
                let row = self.bytes.chunks_exact(width * 2).nth(original(index)).ok_or("原作者权重顶点越界")?;
                ids[..width].copy_from_slice(&row[..width]);
                values[..width].copy_from_slice(&row[width..]);
            }
        }
        *self = Self { sets, bytes };
        Ok(())
    }

    fn migrate(&mut self, sources: &[Vec<(usize, f64)>], cancel: &AtomicBool) -> Result<(), String> {
        let mut updates = BTreeMap::new();
        for (index, source) in sources.iter().enumerate() {
            if index % 4096 == 0 { active(cancel)?; }
            if matches!(source.as_slice(), [(_, 1.0)]) { continue; }
            // 拆角继承原行，插值按关节合并全部非零影响，不做前四项筛选。
            let mut sums = BTreeMap::new();
            for &(vertex, factor) in source {
                if !factor.is_finite() || factor < 0.0 { return Err("来源插值比例无效".into()); }
                for slot in 0..self.sets * 4 {
                    let (joint, weight) = self.influence(vertex, slot).ok_or("权重来源顶点越界")?;
                    if weight > 0.0 { *sums.entry(joint as u32).or_insert(0.0) += weight as f64 * factor; }
                }
            }
            let influences: Influences = sums.into_iter().filter(|&(_, w)| w > 0.).map(|(id, w)| (id, w as f32)).collect();
            validate(&influences)?;
            updates.insert(index, influences);
        }
        self.replace(sources.len(), &updates, |i| sources[i][0].0, cancel)
    }

    fn remap(&mut self, old: &[usize], new: &BTreeMap<usize, usize>, cancel: &AtomicBool) -> Result<(), String> {
        for (row, bytes) in self.bytes.chunks_exact_mut(self.sets * 32).enumerate() {
            if row % 4096 == 0 { active(cancel)?; }
            let (ids, weights) = bytes.split_at_mut(self.sets * 16);
            for (raw, w) in ids.chunks_exact_mut(4).zip(weights.chunks_exact(4)) {
                let slot = u32::from_le_bytes(raw[..].try_into().unwrap()) as usize;
                let id = old.get(slot).and_then(|node| new.get(node));
                if id.is_none() && f32::from_le_bytes(w.try_into().unwrap()) != 0. {
                    return Err(format!("第 {row} 行仍引用被删除的关节，请先重新分配权重"));
                }
                raw.copy_from_slice(&u32::try_from(id.copied().unwrap_or(0)).map_err(|_| "关节槽溢出")?.to_le_bytes());
            }
        }
        Ok(())
    }

    fn standard(&self, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        out.try_reserve_exact(self.count() * self.sets * 24).map_err(|_| "无法分配标准蒙皮影响组")?;
        for set in 0..self.sets {
            for (vertex, data) in self.bytes.chunks_exact(self.sets * 32).enumerate() {
                if vertex % 4096 == 0 { active(cancel)?; }
                let (ids, weights) = data.split_at(self.sets * 16);
                let group = set*16..set*16+16;
                for raw in ids[group.clone()].chunks_exact(4) {
                    let joint = u32::from_le_bytes(raw.try_into().unwrap());
                    out.extend(u16::try_from(joint).map_err(|_| "需要改用分片保存高关节槽")?.to_le_bytes());
                }
                out.extend_from_slice(&weights[group]);
            }
        }
        Ok(out)
    }
}

fn validate(row: &Influences) -> Result<(), String> {
    let total = row.iter().map(|&(_, w)| w as f64).sum::<f64>();
    if row.iter().any(|&(_, w)| !w.is_finite() || w <= 0.0 || w > 1.0) || (total - 1.).abs() > 1e-4 {
        return Err("调整后的权重须为正数，且每顶点总和为 1，请先归一化".into());
    }
    Ok(())
}

pub(super) fn apply(doc: &mut GlbStructure, node: usize, weights: &[RowEdit], cancel: &AtomicBool) -> Result<(), String> {
    if weights.is_empty() { return Ok(()); }
    let view = doc.authoring_view(cancel)?;
    let owner = view.node(node)?.ok_or("不能单独调整派生分片")?;
    let mesh = owner.mesh.ok_or("调权对象缺少网格")?;
    let skin = owner.skin.ok_or("调权对象缺少绑定")?;
    let previous = view.parts().nodes.get(&node);
    let order = slots(&joints(doc, skin)?);
    let mut edits = BTreeMap::<usize, BTreeMap<usize, Influences>>::new();
    let mut split = previous.is_some();
    for (primitive, row, values) in weights {
        active(cancel)?;
        if *primitive >= view.primitive_count(node)? { return Err("作者权重图元已改变".into()); }
        let mut seen = BTreeSet::new();
        let mut result = Vec::with_capacity(values.len());
        for &(joint, weight) in values {
            let &slot = order.get(&joint).ok_or("调权目标不属于原蒙皮")?;
            if !seen.insert(slot) { return Err("作者权重行重复引用同一关节".into()); }
            split |= slot > usize::from(u16::MAX);
            result.push((u32::try_from(slot).map_err(|_| "作者关节槽溢出")?, weight));
        }
        validate(&result)?;
        if edits.entry(*primitive).or_default().insert(*row, result).is_some() {
            return Err("同一顶点包含重复调权请求".into());
        }
    }
    let mut rows = BTreeMap::new();
    for primitive in 0..view.primitive_count(node)? {
        if !split && !edits.contains_key(&primitive) { continue; }
        let mut table = if let Some(group) = previous { Rows::copied(&group.weights[&primitive]) } else {
            let (sets, bytes) = doc.skin_weight_rows(mesh, primitive, cancel)?;
            Rows { sets, bytes }
        };
        if let Some(changes) = edits.get(&primitive) {
            if changes.keys().any(|&row| row >= table.count()) { return Err("作者权重原行越界".into()); }
            table.replace(table.count(), changes, |i| i, cancel)?;
        }
        rows.insert(primitive, table);
    }
    if split {
        let ends = boundaries(previous)?;
        drop(view);
        return write(doc, node, rows.into_values().collect(), ends, cancel);
    }
    let mut bytes = Vec::new();
    for (&p, table) in &rows { bytes.push((p, table.count(), table.standard(cancel)?)); }
    let updates = bytes.iter().map(|(p, count, bytes)| GlbWeightUpdate {
        node, mesh, skin, primitive: *p, count: *count, bytes,
    }).collect::<Vec<_>>();
    doc.replace_skin_weights(&updates, &[], cancel)?;
    // 写时复制后新网格下标可以改变，逐组核对实际节点重新读取的影响，不依赖原始访问器编号。
    let saved = doc.node(node)?.mesh.ok_or("调权后目标节点缺少网格")?;
    for (p, expected) in rows {
        let (sets, actual) = doc.skin_weight_rows(saved, p, cancel)?;
        if sets != expected.sets || actual != expected.bytes { return Err("回读的关节或权重与待写入数据不符".into()); }
    }
    Ok(())
}

fn boundaries(group: Option<&GlbAuthorSkinParts<'_>>) -> Result<BTreeMap<usize, Vec<usize>>, String> {
    let mut ends = BTreeMap::<usize, Vec<usize>>::new();
    if let Some(group) = group {
        for part in &group.parts {
            let last = (part.elements.len() / 4).checked_sub(1).ok_or("旧分片缺少源图元")?;
            ends.entry(part.primitive).or_default().push(part.author_element(last).ok_or("分片映射无效")? as usize + 1);
        }
    }
    Ok(ends)
}

fn write(doc: &mut GlbStructure, node: usize, rows: Vec<Rows>, ends: BTreeMap<usize, Vec<usize>>,
    cancel: &AtomicBool) -> Result<(), String> {
    let view = doc.authoring_view(cancel)?;
    let owner = view.node(node)?.ok_or("作者网格不存在")?;
    let skin = owner.skin.ok_or("原作者蒙皮已丢失")?;
    let mesh = owner.mesh.ok_or("原作者网格已丢失")?;
    let inverse_bindposes = doc.skin_inverse_bindposes(skin, cancel)?;
    let mut indices = Vec::new();
    for (p, table) in rows.iter().enumerate() {
        active(cancel)?;
        let (points, ids) = view.primitive_geometry(node, p)?;
        if points.len() != table.count() { return Err("重建权重行数与网格不一致".into()); }
        indices.push(Indices::U32(ids));
    }
    let inputs = rows.iter().enumerate().map(|(p, table)| PrimitiveInput {
        source: p, topology: Topology::Triangles, vertex_count: table.count(),
        indices: Some(&indices[p]), restart: None, slots_per_vertex: table.sets * 4,
    }).collect::<Vec<_>>();
    let influence = |p: usize, vertex, slot| rows[p].influence(vertex, slot);
    let count = inverse_bindposes.len();
    let limit = usize::from(u16::MAX) + 1;
    let geometry = match partition_preserving(&inputs, count, limit, cancel, &ends, influence)? {
        Some(geometry) => geometry,
        None => partition(&inputs, count, limit, cancel, influence)?,
    };
    let weights = rows.iter().enumerate().map(|(primitive, table)| GlbWideWeights {
        primitive, count: table.count(), influence_sets: table.sets, bytes: &table.bytes,
    }).collect::<Vec<_>>();
    let parts = geometry.draws.iter().map(|draw| GlbSkinPart {
        primitive: draw.source_primitive, mode: 4, vertices: &draw.vertices, indices: &draw.indices,
        elements: &draw.primitives, joints: &draw.joints, local_joints: &draw.local_joints,
    }).collect::<Vec<_>>();
    let group = GlbSkinPartition { node, mesh, skin, inverse_bindposes: &inverse_bindposes, weights: &weights, parts: &parts };
    doc.replace_partitioned_skin_weights(&[group], cancel)?;
    let checked = doc.author_skin_parts(cancel)?;
    let saved = checked.nodes.get(&node).ok_or("重分片缺少作者数据")?;
    if saved.mesh != mesh || saved.skin != skin || saved.weights.len() != rows.len()
        || saved.weights.iter().any(|(&p, w)| w.bytes != rows[p].bytes) {
        return Err("重分片未保留完整作者权重".into());
    }
    Ok(())
}

pub(super) fn with_surface(doc: &mut GlbStructure, node: usize, surface: &Surface, cancel: &AtomicBool,
    edit: impl FnOnce(&mut GlbStructure) -> Result<(), String>) -> Result<(), String> {
    doc.edit_partition_sources(Some(node), cancel, edit, |_, previous, draft| {
        let group = &previous.nodes[&node];
        let mut rows = group.weights.values().map(Rows::copied).collect::<Vec<_>>();
        for part in &surface.parts {
            rows.get_mut(part.primitive).ok_or("权重迁移找不到图元")?.migrate(&part.sources, cancel)?;
        }
        write(draft, node, rows, boundaries(Some(group))?, cancel)
    })
}

pub(super) fn with_skeleton(doc: &mut GlbStructure, cancel: &AtomicBool,
    edit: impl FnOnce(&mut GlbStructure) -> Result<(), String>) -> Result<(), String> {
    if doc.partitioned_skin_sources()?.is_empty() { return edit(doc); }
    doc.edit_partition_sources(None, cancel, edit, |original, previous, draft| {
        for (&node, group) in &previous.nodes {
            active(cancel)?;
            let before = joints(original, group.skin)?;
            let after = joints(draft, group.skin)?;
            let mut rows = group.weights.values().map(Rows::copied).collect::<Vec<_>>();
            if before != after {
                let slots = slots(&after);
                for table in &mut rows { table.remap(&before, &slots, cancel)?; }
            }
            write(draft, node, rows, boundaries(Some(group))?, cancel)?;
        }
        Ok(())
    })
}
