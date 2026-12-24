//! 按面分配材质。一次决定拆分与合并后的角顺序，避免先写临时图元，再重读、拼接整份属性表。
use super::*;
use super::super::EditFace;

type Triangle = (usize, usize);

/// 整个图元迁移只记首三角的偏移，只有部分拆分才需要逐三角映射。
pub(super) struct Mapping {
    first: Vec<Triangle>,
    splits: HashMap<usize, Vec<Triangle>>,
}

impl Mapping {
    pub(super) fn triangle(&self, p: usize, t: usize) -> Triangle {
        if let Some(split) = self.splits.get(&p) { return split[t]; }
        let (part, offset) = self.first[p];
        (part, offset + t)
    }

    pub(super) fn update(&self, polygons: &mut [EditFace], seams: &mut [Triangle]) {
        let corner = |p, c: usize| {
            let (part, triangle) = self.triangle(p, c / 3);
            (part, 3 * triangle + c % 3)
        };
        for face in polygons {
            let p = face.primitive;
            face.primitive = self.triangle(p, face.triangles[0]).0;
            for t in &mut face.triangles { *t = self.triangle(p, *t).1; }
            for c in &mut face.boundary { *c = corner(p, *c).1; }
        }
        for edge in seams { *edge = corner(edge.0, edge.1); }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Portion { All, Rest, Picked }

/// 材质分组与选面分离共用同一角顺序。只按原图元的顶点编号复用角，
/// 相同位置的 UV 接缝、硬边、异色顶点必须保留各自属性。
pub(in crate::data::structure::mesh) fn append_triangles(
    corners: &[u32], indices: &mut Vec<u32>, count: &mut usize, cancel: &AtomicBool,
    mut take: impl FnMut(usize, usize) -> bool,
) -> Result<Vec<usize>, String> {
    let mut vertices = Vec::new();
    let mut local = HashMap::new();
    for (t, triangle) in corners.chunks_exact(3).enumerate() {
        if t % 4096 == 0 { check_cancel(Some(cancel))?; }
        if !take(t, indices.len() / 3) { continue; }
        for &v in triangle {
            let id = *local.entry(v).or_insert_with(|| {
                vertices.push(v as usize);
                *count += 1;
                *count - 1
            });
            indices.push(u32::try_from(id).map_err(|_| "合并顶点超出 glTF 索引范围")?);
        }
    }
    Ok(vertices)
}

impl GlbStructure {
    /// 比较通道语义和原始分量编码。访问器号、数量及交错步长可不同，未知图元语义则保留独立。
    fn merge_layout(&self, primitive: &Value) -> Option<Value> {
        if primitive["mode"].as_u64().unwrap_or(4) != 4 || primitive.as_object()?.keys()
            .any(|key| !matches!(key.as_str(), "attributes" | "targets" | "indices" | "mode" | "material")) {
            return None;
        }
        let mut key = json!({"attributes":primitive["attributes"], "targets":primitive["targets"]});
        let normalize = |table: &mut Value| -> Option<()> {
            for id in table.as_object_mut()?.values_mut() {
                let attr = object_at(&self.json, "accessors", index_value(id).ok()?).ok()?;
                if attr.get("extensions").is_some() { return None; }
                *id = json!([attr["type"], attr["componentType"], attr["normalized"].as_bool().unwrap_or(false),
                    attr["name"], attr["extras"]]);
            }
            Some(())
        };
        normalize(&mut key["attributes"])?;
        if let Some(targets) = key["targets"].as_array_mut() {
            for target in targets { normalize(target)?; }
        }
        Some(key)
    }

    pub(super) fn assign_material(&self, node: usize, draft: &mut Value, binary: &mut Vec<u8>, mesh: &mut Value,
        parts: &Parts, material: usize, tex_coord: Option<usize>, cancel: &AtomicBool) -> Result<Option<Mapping>, String>
    {
        use Portion::*;
        let primitives = list(mesh, "primitives")?;
        let assigned = |i: usize| primitives[i]["material"].as_u64() == Some(material as u64);
        let mut pieces = (0..primitives.len()).map(|i| (i, All)).collect::<Vec<_>>();
        let mut mapping = Mapping { first: vec![(0, 0); primitives.len()], splits: HashMap::new() };
        let mut merged = HashMap::<Value, Option<usize>>::new();
        let mut changed = false;
        for (&p, part) in parts {
            // 重复分配可以收拢已有的同材质图元，但不整理本次选区未涉及的属性布局。
            if let Some(key) = self.merge_layout(&primitives[p]) { merged.insert(key, None); }
            if assigned(p) { continue; }
            if let Some(set) = tex_coord && primitives[p]["attributes"].get(format!("TEXCOORD_{set}")).is_none() {
                return Err(format!("所选面缺少 UV{set}，请先展开 UV"));
            }
            changed = true;
            let count = part.indices.len() / 3;
            if part.selected.len() != count {
                pieces[p].1 = Rest;
                pieces.push((p, Picked));
                mapping.splits.insert(p, vec![(0, 0); count]);
            }
        }
        // 保持原图元次序，拆出的选面排在末尾。仅目标材质参与合并，同布局以首个图元为基准。
        let mut groups = Vec::<Vec<(usize, Portion)>>::new();
        for (p, portion) in pieces {
            let target = portion != Rest && (assigned(p) || parts.contains_key(&p));
            if target && let Some(slot) = self.merge_layout(&primitives[p]).and_then(|key| merged.get_mut(&key)) {
                if let Some(i) = *slot {
                    groups[i].push((p, portion));
                    changed = true;
                    continue;
                }
                *slot = Some(groups.len());
            }
            groups.push(vec![(p, portion)]);
        }
        if !changed { return Ok(None); }
        let mut output = Vec::with_capacity(groups.len());
        for group in groups {
            check_cancel(Some(cancel))?;
            let (base, portion) = group[0];
            let mut primitive = primitives[base].clone();
            if portion != Rest && parts.contains_key(&base) { primitive["material"] = json!(material); }
            let slot = output.len();
            if group.len() == 1 && portion == All {
                mapping.first[base] = (slot, 0);
                output.push(primitive);
                continue;
            }
            let mut indices = Vec::new();
            let mut sources = Vec::new();
            let mut count = 0usize;
            for (p, portion) in group {
                let decoded;
                let corners = if let Some(part) = parts.get(&p) { &part.indices } else {
                    decoded = self.primitive_geometry_cancellable(node, p, cancel)?.1;
                    &decoded
                };
                mapping.first[p] = (slot, indices.len() / 3);
                let vertices = append_triangles(corners, &mut indices, &mut count, cancel, |t, output| {
                    if portion != All {
                        if parts[&p].selected.contains(&t) != (portion == Picked) { return false; }
                        mapping.splits.get_mut(&p).expect("部分拆分")[t] = (slot, output);
                    }
                    true
                })?;
                sources.push((&primitives[p], vertices));
            }
            let slices = sources.iter().map(|(p, vertices)| (*p, vertices.as_slice())).collect::<Vec<_>>();
            self.copy_parts(draft, binary, &mut primitive, &slices, &indices, |_, _| false, cancel)?;
            output.push(primitive);
        }
        mesh["primitives"] = Value::Array(output);
        Ok(Some(mapping))
    }
}
