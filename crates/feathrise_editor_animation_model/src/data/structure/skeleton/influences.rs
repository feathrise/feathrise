//! 关节槽与节点地址是两种身份。删除仅压缩所属 skin 的槽，逐图元覆盖全部 JOINTS_n / WEIGHTS_n。
use super::*;
use bevy::gltf::gltf::{Semantic, mesh::Primitive};
use std::collections::BTreeSet;

pub(super) struct SlotRemoval {
    pub slot: usize,
    pub parent: Option<usize>,
    pub count: usize,
}

impl SlotRemoval {
    fn mapped(&self, old: usize, weight: f32) -> Result<u16, String> {
        if old >= self.count || !weight.is_finite() || !(0.0..=1.0).contains(&weight) {
            return Err("蒙皮的关节槽或顶点权重无效".into());
        }
        if weight == 0. { return Ok(0); }
        let target = if old == self.slot {
            self.parent.ok_or("该关节仍有蒙皮权重，请先调权或使用合并到父级")?
        } else { old };
        u16::try_from(target - usize::from(target > self.slot)).map_err(|_| "关节索引超过 GLB 格式范围".into())
    }

    fn rewrite(&self, part: Primitive<'_>, buffers: &[Arc<[u8]>], mut primitive: Value,
        draft: &mut Value, output: &mut AppendBuffer) -> Result<Option<Value>, String> {
        let count = part.get(&Semantic::Positions).ok_or("蒙皮图元缺少位置")?.count();
        let sets = part.attributes().filter_map(|(name, _)| match name {
            Semantic::Joints(set) | Semantic::Weights(set) => Some(set), _ => None,
        }).collect::<BTreeSet<_>>();
        if sets.is_empty() || sets.iter().enumerate().any(|(i, &set)| i != set as usize) {
            return Err("蒙皮图元缺少连续的关节和权重属性".into());
        }
        let reader = part.reader(|buffer| buffers.get(buffer.index()).map(AsRef::as_ref));
        let mut streams = Vec::new();
        let mut encoded = Vec::new();
        for &set in &sets {
            let joints = reader.read_joints(set).ok_or("无法读取原关节槽")?.into_u16();
            let weights = reader.read_weights(set).ok_or("无法读取原顶点权重")?.into_f32();
            if joints.len() != count || weights.len() != count { return Err("关节和权重的顶点数不一致".into()); }
            streams.push(joints.zip(weights));
            let mut bytes = Vec::new();
            bytes.try_reserve_exact(count.checked_mul(24).ok_or("顶点权重大小溢出")?)
                .map_err(|_| "可用内存不足，无法重排顶点权重")?;
            encoded.push(bytes);
        }
        let mut changed = false;
        let mut rows = vec![([0u16; 4], [0f32; 4]); sets.len()];
        for _ in 0..count {
            let mut first_parent: Option<(usize, usize)> = None;
            for (i, stream) in streams.iter_mut().enumerate() {
                let (slots, weights) = stream.next().ok_or("蒙皮数据不完整")?;
                rows[i] = (slots, weights);
                for (j, (old, weight)) in slots.into_iter().zip(weights).enumerate() {
                    let old = usize::from(old);
                    changed |= old >= self.slot;
                    rows[i].0[j] = self.mapped(old, weight)?;
                    // 父关节可能在另一组四权重中。同一顶点的父子影响归并到首次出现的槽。
                    if weight > 0. && (old == self.slot || self.parent == Some(old)) {
                        if let Some((s, lane)) = first_parent {
                            rows[s].1[lane] += weight;
                            rows[i].0[j] = 0;
                            rows[i].1[j] = 0.;
                        } else { first_parent = Some((i, j)); }
                    }
                }
            }
            for ((slots, weights), bytes) in rows.iter().zip(&mut encoded) {
                bytes.extend(slots.iter().flat_map(|v| v.to_le_bytes()));
                bytes.extend(weights.iter().flat_map(|v| v.to_le_bytes()));
            }
        }
        if !changed { return Ok(None); }
        if primitive.pointer("/extensions/KHR_draco_mesh_compression").is_some() {
            return Err("压缩网格不能直接重排关节槽".into());
        }
        for (set, bytes) in sets.into_iter().zip(encoded) {
            let (j, w) = weights::append_weight_set(draft, output, &bytes, count, &AtomicBool::new(false))?;
            for (key, id) in [(format!("JOINTS_{set}"), j), (format!("WEIGHTS_{set}"), w)] {
                let old = index_field(&primitive["attributes"], &key)?;
                if draft["accessors"][old].get("extensions").is_some() {
                    return Err("蒙皮权重访问器含扩展，无法安全重排关节槽".into());
                }
                for field in ["name", "extras"] {
                    if let Some(value) = draft["accessors"][old].get(field).cloned() {
                        draft["accessors"][id][field] = value;
                    }
                }
                primitive["attributes"][key] = json!(id);
            }
        }
        Ok(Some(primitive))
    }
}

impl GlbStructure {
    pub(super) fn remap_joint_slots(&self, removals: &HashMap<usize, SlotRemoval>, draft: &mut Value,
        output: &mut AppendBuffer) -> Result<(), String> {
        let (model, buffers) = self.geometry_document()?;
        let mut rewritten = HashMap::new();
        for node in model.nodes() {
            let Some(skin) = node.skin() else { continue; };
            let Some(removal) = removals.get(&skin.index()) else { continue; };
            let mesh = node.mesh().ok_or("蒙皮节点缺少网格")?;
            let key = (mesh.index(), skin.index());
            if let Some(&index) = rewritten.get(&key) {
                draft["nodes"][node.index()]["mesh"] = json!(index);
                continue;
            }
            let mut candidate = self.json["meshes"][mesh.index()].clone();
            let mut changed = false;
            for part in mesh.primitives() {
                let slot = &mut candidate["primitives"][part.index()];
                if let Some(next) = removal.rewrite(part, &buffers, slot.clone(), draft, output)? {
                    *slot = next;
                    changed = true;
                }
            }
            if changed {
                publish_node_mesh(draft, node.index(), mesh.index(), candidate, self.mesh_is_shared(mesh.index())?)?;
            }
            rewritten.insert(key, index_field(&draft["nodes"][node.index()], "mesh")?);
        }
        Ok(())
    }
}
