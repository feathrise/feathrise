//! 关节槽与节点地址是两种身份。删除仅压缩所属 skin 的槽，逐图元覆盖全部 JOINTS_n / WEIGHTS_n。
use super::*;
use bevy::gltf::gltf::{Semantic, accessor::{DataType, Dimensions}, mesh::Primitive};
use std::collections::BTreeSet;

/// 槽位重排和独立副本校验共用同一套读取器。多组四权重按顶点并行读取，不展开为整网格。
fn influence_streams<'a>(part: Primitive<'_>, buffers: &'a [Arc<[u8]>])
    -> Result<(usize, Vec<impl Iterator<Item = ([u16; 4], [f32; 4])> + 'a>), String>
{
    let count = part.get(&Semantic::Positions).ok_or("蒙皮图元缺少位置")?.count();
    let sets = part.attributes().filter_map(|(name, _)| match name {
        Semantic::Joints(set) | Semantic::Weights(set) => Some(set), _ => None,
    }).collect::<BTreeSet<_>>();
    if sets.is_empty() || sets.iter().enumerate().any(|(i, &set)| i != set as usize) {
        return Err("蒙皮图元缺少连续的关节和权重属性".into());
    }
    let reader = part.reader(move |buffer| buffers.get(buffer.index()).map(AsRef::as_ref));
    let mut streams = Vec::new();
    for set in sets {
        // gltf 的 typed reader 假定分量类型已检查，其他类型会进入 unreachable!()。
        let j = part.get(&Semantic::Joints(set)).ok_or("蒙皮图元缺少关节槽")?;
        let w = part.get(&Semantic::Weights(set)).ok_or("蒙皮图元缺少顶点权重")?;
        if count == 0 || j.count() != count || w.count() != count
            || j.dimensions() != Dimensions::Vec4 || w.dimensions() != Dimensions::Vec4
            || j.normalized() || !matches!(j.data_type(), DataType::U8 | DataType::U16)
            || !matches!((w.data_type(), w.normalized()), (DataType::U8 | DataType::U16, true) | (DataType::F32, false))
        {
            return Err(format!("JOINTS_{set}/WEIGHTS_{set} 的格式或数量无效"));
        }
        let joints = reader.read_joints(set).ok_or("无法读取原关节槽")?.into_u16();
        let weights = reader.read_weights(set).ok_or("无法读取原顶点权重")?.into_f32();
        if joints.len() != count || weights.len() != count { return Err("关节和权重的顶点数不一致".into()); }
        streams.push(joints.zip(weights));
    }
    Ok((count, streams))
}

fn checked_slot(old: usize, weight: f32, count: usize) -> Result<(), String> {
    if old >= count || !(0.0..=1.0).contains(&weight) {
        return Err("蒙皮的关节槽或顶点权重无效".into());
    }
    Ok(())
}

pub(super) struct SlotRemoval {
    pub slot: usize,
    pub parent: Option<usize>,
    pub count: usize,
}

impl SlotRemoval {
    fn mapped(&self, old: usize, weight: f32) -> Result<u16, String> {
        checked_slot(old, weight, self.count)?;
        if weight == 0. { return Ok(0); }
        let target = if old == self.slot {
            self.parent.ok_or("该关节仍有蒙皮权重，请先调权或使用合并到父级")?
        } else { old };
        u16::try_from(target - usize::from(target > self.slot)).map_err(|_| "关节索引超过 GLB 格式范围".into())
    }

    fn rewrite(&self, part: Primitive<'_>, buffers: &[Arc<[u8]>], mut primitive: Value,
        draft: &mut Value, output: &mut AppendBuffer) -> Result<Option<Value>, String> {
        let (count, mut streams) = influence_streams(part, buffers)?;
        let mut encoded = Vec::new();
        for _ in &streams {
            let mut bytes = Vec::new();
            bytes.try_reserve_exact(count.checked_mul(24).ok_or("顶点权重大小溢出")?)
                .map_err(|_| "可用内存不足，无法重排顶点权重")?;
            encoded.push(bytes);
        }
        let mut changed = false;
        let mut rows = vec![([0u16; 4], [0f32; 4]); streams.len()];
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
        for (set, bytes) in encoded.into_iter().enumerate() {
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

/// 同一网格的所有实例共享索引和权重。按最小绑定槽数检查一次即可覆盖每份蒙皮。
fn check_primitive(part: Primitive<'_>, joints: Option<usize>, buffers: &[Arc<[u8]>], cancel: &AtomicBool)
    -> Result<(), String> {
    let positions = part.get(&Semantic::Positions).ok_or("网格图元缺少位置")?;
    let count = positions.count();
    if count == 0 || positions.dimensions() != Dimensions::Vec3 || positions.data_type() == DataType::U32
        || part.attributes().any(|(_, a)| a.count() != count) {
        return Err("网格图元的顶点属性数量或位置格式无效".into());
    }
    for target in part.morph_targets() {
        transfer::active(cancel)?;
        if [target.positions(), target.normals(), target.tangents()].into_iter().flatten()
            .any(|a| a.count() != count || a.dimensions() != Dimensions::Vec3) {
            return Err("网格形态目标的顶点属性数量或维度无效".into());
        }
    }
    let reader = part.reader(|buffer| buffers.get(buffer.index()).map(AsRef::as_ref));
    // 目录包围盒不能证明实际坐标有限。量化坐标是整数，不按浮点字节解释。
    if positions.data_type() == DataType::F32 {
        for (i, position) in reader.read_positions().ok_or("无法读取网格位置")?.enumerate() {
            if i % 4096 == 0 { transfer::active(cancel)?; }
            if !position.into_iter().all(f32::is_finite) { return Err("网格顶点位置含非有限值".into()); }
        }
    }
    if let Some(indices) = part.indices() {
        if indices.dimensions() != Dimensions::Scalar || indices.normalized()
            || !matches!(indices.data_type(), DataType::U8 | DataType::U16 | DataType::U32) {
            return Err("网格图元的索引格式无效".into());
        }
        // 只核对实际引用，不把点、线和三角带强制转换成三角面。
        for (i, index) in reader.read_indices().ok_or("无法读取网格索引")?.into_u32().enumerate() {
            if i % 4096 == 0 { transfer::active(cancel)?; }
            if index as usize >= count { return Err(format!("网格索引 {index} 超出顶点范围")); }
        }
    }
    let Some(joints) = joints else { return Ok(()); };
    let (_, mut streams) = influence_streams(part, buffers)?;
    let mut weighted = HashSet::new();
    for i in 0..count {
        if i % 4096 == 0 { transfer::active(cancel)?; }
        weighted.clear();
        let mut total = 0.0_f64;
        for stream in &mut streams {
            let (slots, weights) = stream.next().ok_or("蒙皮数据不完整")?;
            for (slot, weight) in slots.into_iter().zip(weights) {
                checked_slot(usize::from(slot), weight, joints)?;
                if weight > 0. && !weighted.insert(slot) { return Err("顶点含重复的正权重关节槽".into()); }
                total += f64::from(weight);
            }
        }
        // 与调权分片 validate_row 对齐。这里只检验，不改写作者权重。
        if (total - 1.).abs() > 1e-4 { return Err("蒙皮顶点权重总和不为 1".into()); }
    }
    Ok(())
}

impl GlbStructure {
    /// 导出已裁剪为单份独立文件。检查实际输出的全部节点，复制时则只交付选区中的完整网格。
    pub fn validate_export_geometry(&self, cancel: &AtomicBool) -> Result<(), String> {
        self.validate_selected_skins(0..list(&self.json, "skins")?.len(), 0..list(&self.json, "nodes")?.len(), cancel)
    }

    /// 仅给原几何读取器提供本批的图元与逆绑定。避免未选中的坏动画、材质或访问器阻止合法复制。
    pub(in crate::data::structure) fn validate_selected_skins(
        &self, skins: impl IntoIterator<Item = usize>, nodes: impl IntoIterator<Item = usize>, cancel: &AtomicBool,
    ) -> Result<(), String> {
        use bevy::gltf::gltf::{accessor::Iter, json as gltf};
        use serde::Deserialize;
        use std::collections::BTreeMap;

        transfer::active(cancel)?;
        let mut root = gltf::Root::default();
        let mut views = HashMap::new();
        let mut project = |view: &mut gltf::Index<gltf::buffer::View>| -> Result<(), String> {
            let id = view.value();
            *view = if let Some(&known) = views.get(&id) { known } else {
                let item = gltf::buffer::View::deserialize(object_at(&self.json, "bufferViews", id)?)
                    .map_err(|e| format!("bufferViews[{id}] {e}"))?;
                let next = gltf::Index::push(&mut root.buffer_views, item);
                views.insert(id, next);
                next
            };
            Ok(())
        };
        let mut accessors = HashMap::new();
        let mut read = |id| -> Result<gltf::Index<gltf::Accessor>, String> {
            if let Some(&known) = accessors.get(&id) { return Ok(known); }
            self.validate_transfer_accessor(id, cancel)?;
            let mut accessor = gltf::Accessor::deserialize(&self.json["accessors"][id]).map_err(|e| e.to_string())?;
            if let Some(view) = &mut accessor.buffer_view { project(view)?; }
            // gltf 1.4 的稀疏读取器使用 u32 计数。
            if let Some(sparse) = &mut accessor.sparse {
                if u32::try_from(accessor.count.0).is_err() {
                    return Err("稀疏访问器超过 gltf 迭代器的计数范围".into());
                }
                project(&mut sparse.indices.buffer_view)?;
                project(&mut sparse.values.buffer_view)?;
            }
            let next = gltf::Index::push(&mut root.accessors, accessor);
            accessors.insert(id, next);
            Ok(next)
        };
        let mut matrices = BTreeMap::new();
        for index in skins {
            transfer::active(cancel)?;
            let skin = object_at(&self.json, "skins", index)?;
            let count = list(skin, "joints")?.len();
            if count == 0 { return Err(format!("skins[{index}] 没有关节")); }
            let Some(bind) = skin.get("inverseBindMatrices") else { continue; };
            let slot = read(index_value(bind)?).map_err(|e| format!("skins[{index}] 逆绑定矩阵无效：{e}"))?;
            let bound = matrices.entry(slot.value()).or_insert((index, count));
            if bound.1 < count { *bound = (index, count); }
        }
        let mut meshes = BTreeMap::<usize, Option<usize>>::new();
        for node in nodes {
            transfer::active(cancel)?;
            let entry = object_at(&self.json, "nodes", node)?;
            let Some(mesh) = entry.get("mesh") else {
                if entry.get("skin").is_some() { return Err(format!("nodes[{node}] 蒙皮节点缺少网格")); }
                continue;
            };
            let bound = meshes.entry(index_value(mesh)?).or_default();
            if let Some(skin) = entry.get("skin") {
                let joints = list(object_at(&self.json, "skins", index_value(skin)?)?, "joints")?.len();
                *bound = Some(bound.map_or(joints, |old| old.min(joints)));
            }
        }
        for &index in meshes.keys() {
            transfer::active(cancel)?;
            let source = list(object_at(&self.json, "meshes", index)?, "primitives")?;
            if source.is_empty() { return Err(format!("meshes[{index}] 缺少图元")); }
            let mut primitives = Vec::with_capacity(source.len());
            for value in source {
                transfer::active(cancel)?;
                let mut part = gltf::mesh::Primitive::deserialize(value).map_err(|e| format!("meshes[{index}] {e}"))?;
                part.material = None;
                let targets = part.targets.iter_mut().flatten().flat_map(|t| [&mut t.positions, &mut t.normals, &mut t.tangents])
                    .flatten();
                for attr in part.attributes.values_mut().chain(&mut part.indices).chain(targets) {
                    *attr = read(attr.value()).map_err(|e| format!("meshes[{index}] {e}"))?;
                }
                primitives.push(part);
            }
            root.meshes.push(gltf::Mesh { primitives, extensions: None, name: None, extras: None, weights: None });
        }
        if root.accessors.is_empty() && root.meshes.is_empty() { return Ok(()); }
        // 只解析已用视图，按新编号借用冻结的顶点、逆绑定和延迟几何块。
        let (model, buffers) = self.geometry_reader_with_views(root, |id| views.get(&id).map(|v| v.value()))?;
        for (slot, (index, count)) in matrices {
            let bind = model.accessors().nth(slot).ok_or("逆绑定矩阵访问器无效")?;
            if bind.dimensions() != Dimensions::Mat4 || bind.data_type() != DataType::F32
                || bind.normalized() || bind.count() < count {
                return Err(format!("skins[{index}] 逆绑定矩阵的格式或数量无效"));
            }
            let iter = Iter::<[[f32; 4]; 4]>::new(bind, |b| buffers.get(b.index()).map(AsRef::as_ref))
                .ok_or("无法读取逆绑定矩阵")?;
            for raw in iter {
                transfer::active(cancel)?;
                let matrix = Mat4::from_cols_array_2d(&raw);
                if !matrix.is_finite() || !matrix.row(3).abs_diff_eq(bevy::prelude::Vec4::W, 1e-4)
                    || !invert(matrix).is_ok_and(|inverse| inverse.is_finite()) {
                    return Err(format!("skins[{index}] 蒙皮逆绑定矩阵无效"));
                }
            }
        }
        for (mesh, (index, bound)) in model.meshes().zip(meshes) {
            for part in mesh.primitives() {
                transfer::active(cancel)?;
                let id = part.index();
                check_primitive(part, bound, &buffers, cancel)
                    .map_err(|e| format!("meshes[{index}]/primitives/{id} {e}"))?;
            }
        }
        Ok(())
    }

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
