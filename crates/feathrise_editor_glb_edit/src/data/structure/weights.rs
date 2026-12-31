//! 将调权结果写入同一 GLB 结构事务，沿用公共追加式缓冲编码。

use super::*;
use std::{collections::{BTreeMap, HashMap}, sync::atomic::{AtomicBool, Ordering}};

/// 每组按全部顶点排列，组内每个顶点为四个 u16 关节索引和四个 f32 权重。不得省略原有影响组。
pub struct GlbWeightUpdate<'a> {
    /// 网格可由不同节点及蒙皮共同引用；只修改本节点的作者数据。
    pub node: usize,
    pub mesh: usize,
    pub skin: usize,
    pub primitive: usize,
    pub count: usize,
    pub bytes: &'a [u8],
}

/// 只有高编号实际影响需要重排；所有源关节和逆绑定仍完整保留。
pub struct GlbSkinRemap<'a> {
    pub node: usize,
    pub mesh: usize,
    pub skin: usize,
    /// 新槽位到原作者关节的完整双射。
    pub order: &'a [usize],
    pub inverse_bindposes: &'a [Mat4],
}

pub(super) fn active(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) { Err("调权任务已取消".into()) } else { Ok(()) }
}

/// 调权重排和静置关节修改均向原 GLB 追加完整 MAT4，保留未编辑皮肤共用的旧访问器。
pub(super) fn append_inverses(
    json: &mut Value, output: &mut AppendBuffer, accessor: Option<&Value>,
    matrices: impl ExactSizeIterator<Item = Mat4>, cancel: &AtomicBool,
) -> Result<Value, String> {
    let count = matrices.len();
    let length = count.checked_mul(64).ok_or("逆绑定缓冲长度溢出")?;
    let offset = output.bytes.len();
    offset.checked_add(length).and_then(|end| u32::try_from(end).ok()).ok_or("GLB 逆绑定缓冲超过 4 GiB")?;
    output.bytes.try_reserve(length).map_err(|_| "无法为逆绑定缓冲分配空间")?;
    for (slot, matrix) in matrices.enumerate() {
        if slot % 4096 == 0 { active(cancel)?; }
        if !matrix.is_finite() { return Err("蒙皮逆绑定包含无效矩阵".into()); }
        for value in matrix.to_cols_array() { output.bytes.extend(value.to_le_bytes()); }
    }
    let view = list(json, "bufferViews")?.len();
    push(json, "bufferViews", json!({"buffer": 0, "byteOffset": offset, "byteLength": length}));
    let replacement = list(json, "accessors")?.len();
    let mut entry = json!({"bufferView": view, "componentType": 5126, "count": count, "type": "MAT4"});
    for key in ["name", "extras"] {
        if let Some(value) = accessor.and_then(|accessor| accessor.get(key)) { entry[key] = value.clone(); }
    }
    push(json, "accessors", entry);
    Ok(json!(replacement))
}

/// 关节槽删除和调权保存共用同一交错布局，原访问器仍供其他蒙皮和实例使用。
pub(super) fn append_weight_set(json: &mut Value, output: &mut AppendBuffer, bytes: &[u8],
    count: usize, cancel: &AtomicBool) -> Result<(usize, usize), String> {
    let offset = output.bytes.len();
    let end = offset.checked_add(bytes.len())
        .and_then(|size| u32::try_from(size).ok()).ok_or("GLB 权重缓冲超过 4 GiB")?;
    output.bytes.try_reserve(bytes.len()).map_err(|_| "无法为权重缓冲分配空间")?;
    for block in bytes.chunks(1024 * 1024) {
        active(cancel)?;
        output.bytes.extend_from_slice(block);
    }
    debug_assert_eq!(output.bytes.len(), end as usize);
    let view = list(json, "bufferViews")?.len();
    push(json, "bufferViews", json!({"buffer": 0, "byteOffset": offset,
        "byteLength": bytes.len(), "byteStride": 24, "target": 34962}));
    let joints = list(json, "accessors")?.len();
    push(json, "accessors", json!({"bufferView": view, "componentType": 5123,
        "count": count, "type": "VEC4"}));
    let weights = list(json, "accessors")?.len();
    push(json, "accessors", json!({"bufferView": view, "byteOffset": 8,
        "componentType": 5126, "count": count, "type": "VEC4"}));
    Ok((joints, weights))
}

impl GlbStructure {
    /// 保留原缓冲、外链 URI 和旧访问器，按节点复用建模器的网格写时复制。
    pub fn replace_skin_weights(&mut self, updates: &[GlbWeightUpdate<'_>], remaps: &[GlbSkinRemap<'_>], cancel: &AtomicBool) -> Result<(), String> {
        active(cancel)?;
        if updates.is_empty() { return Err("当前模型没有待保存的权重修改".into()); }
        let mut json = self.json.clone();
        let mut output = self.append_output()?;
        let mut seen = HashSet::new();
        let mut edited = BTreeMap::<usize, (usize, Value)>::new();
        for update in updates {
            active(cancel)?;
            let width = update.count.checked_mul(24).filter(|&n| n > 0).ok_or("权重图元顶点数量无效")?;
            if !seen.insert((update.node, update.primitive)) || update.bytes.is_empty()
                || update.bytes.len() % width != 0
            { return Err("权重图元重复或数据长度无效".into()); }
            let node = object_at(&self.json, "nodes", update.node)?;
            if index_field(node, "mesh")? != update.mesh || index_field(node, "skin")? != update.skin {
                return Err("模型节点的源网格或蒙皮已变化".into());
            }
            let mesh = object_at(&self.json, "meshes", update.mesh)?;
            let primitive = list(mesh, "primitives")?.get(update.primitive)
                .ok_or("权重图元不存在")?;
            let attributes = primitive.get("attributes").and_then(Value::as_object)
                .ok_or("权重图元缺少顶点属性")?;
            for name in ["POSITION", "JOINTS_0", "WEIGHTS_0"] {
                let accessor = attributes.get(name).ok_or("权重图元缺少原访问器")?;
                if index_field(object_at(&self.json, "accessors", index_value(accessor)?)?, "count")? != update.count {
                    return Err("草稿顶点数与原图元不一致".into());
                }
            }
            let channels = attributes.keys().filter(|k| k.starts_with("JOINTS_") || k.starts_with("WEIGHTS_")).count();
            if channels % 2 != 0 || channels / 2 > update.bytes.len() / width {
                return Err("权重写入没有保留全部关节影响组".into());
            }
            let (source, draft) = edited.entry(update.node).or_insert_with(|| (update.mesh, mesh.clone()));
            if *source != update.mesh { return Err("同一节点的网格身份不一致".into()); }
            let target = &mut draft["primitives"][update.primitive]["attributes"];
            for (set, bytes) in update.bytes.chunks_exact(width).enumerate() {
                let (joints, weights) = append_weight_set(&mut json, &mut output, bytes, update.count, cancel)?;
                for (prefix, index) in [("JOINTS", joints), ("WEIGHTS", weights)] {
                    let field = format!("{prefix}_{set}");
                    if set < channels / 2 {
                        let old = index_value(attributes.get(&field).ok_or("原蒙皮影响组编号不连续")?)?;
                        let source = object_at(&self.json, "accessors", old)?;
                        if index_field(source, "count")? != update.count || source.get("extensions").is_some() {
                            return Err("原蒙皮访问器长度或扩展无法安全迁移".into());
                        }
                        for key in ["name", "extras"] {
                            if let Some(value) = source.get(key) { json["accessors"][index][key] = value.clone(); }
                        }
                    }
                    target[field] = json!(index);
                }
            }
        }
        // 计数包含未显示场景的节点。一次线性扫描保护所有共享网格与蒙皮引用。
        let mut references: HashMap<usize, usize> = edited.values().map(|(mesh, _)| (*mesh, 0)).collect();
        let mut skin_references: HashMap<usize, usize> = remaps.iter().map(|remap| (remap.skin, 0)).collect();
        for (index, node) in list(&json, "nodes")?.iter().enumerate() {
            if index % 256 == 0 { active(cancel)?; }
            if let Some(mesh) = node.get("mesh") {
                let mesh = index_value(mesh)?;
                if let Some(count) = references.get_mut(&mesh) { *count += 1; }
            }
            if let Some(skin) = node.get("skin") {
                let skin = index_value(skin)?;
                if let Some(count) = skin_references.get_mut(&skin) { *count += 1; }
            }
        }
        // 派生节点现在绑定局部资源，仍须把它完整作者网格与蒙皮计入写时复制。
        for (_, mesh, skin) in self.partitioned_skin_sources()? {
            if let Some(count) = references.get_mut(&mesh) { *count += 1; }
            if let Some(count) = skin_references.get_mut(&skin) { *count += 1; }
        }
        let mut remapped_nodes = HashSet::new();
        for remap in remaps {
            active(cancel)?;
            if !remapped_nodes.insert(remap.node)
                || edited.get(&remap.node).is_none_or(|(mesh, _)| *mesh != remap.mesh)
            { return Err("蒙皮重排与权重节点不一致".into()); }
            let node = object_at(&self.json, "nodes", remap.node)?;
            if index_field(node, "mesh")? != remap.mesh || index_field(node, "skin")? != remap.skin {
                return Err("模型节点的源网格或蒙皮已变化".into());
            }
            let original = object_at(&self.json, "skins", remap.skin)?;
            if original.get("extensions").and_then(Value::as_object).is_some_and(|extensions| !extensions.is_empty()) {
                return Err("蒙皮含未知扩展，无法安全重排关节".into());
            }
            let old_joints = list(original, "joints")?;
            if old_joints.len() != remap.order.len() || old_joints.len() != remap.inverse_bindposes.len() {
                return Err("蒙皮关节和逆绑定数量不一致".into());
            }
            let mut seen = Vec::new();
            seen.try_reserve_exact(old_joints.len()).map_err(|_| "无法为蒙皮重排分配空间")?;
            while seen.len() < old_joints.len() {
                active(cancel)?;
                seen.resize(seen.len().saturating_add(4096).min(old_joints.len()), false);
            }
            let mut joints = Vec::new();
            joints.try_reserve_exact(old_joints.len()).map_err(|_| "无法为蒙皮关节分配空间")?;
            for (slot, &source) in remap.order.iter().enumerate() {
                if slot % 4096 == 0 { active(cancel)?; }
                let used = seen.get_mut(source).ok_or("蒙皮重排关节越界")?;
                if std::mem::replace(used, true) { return Err("蒙皮重排包含重复关节".into()); }
                joints.push(old_joints[source].clone());
            }
            let mut skin = original.clone();
            skin["joints"] = Value::Array(joints);
            if let Some(accessor) = original.get("inverseBindMatrices") {
                let accessor = object_at(&self.json, "accessors", index_value(accessor)?)?;
                if index_field(accessor, "count")? != remap.order.len() {
                    return Err("蒙皮逆绑定访问器数量不一致".into());
                }
                if accessor.get("extensions").and_then(Value::as_object).is_some_and(|extensions| !extensions.is_empty()) {
                    return Err("逆绑定访问器含未知扩展，无法安全重排".into());
                }
                skin["inverseBindMatrices"] = append_inverses(&mut json, &mut output, Some(accessor),
                    remap.order.iter().map(|&index| remap.inverse_bindposes[index]), cancel)?;
            } else {
                for (index, &matrix) in remap.inverse_bindposes.iter().enumerate() {
                    if index % 4096 == 0 { active(cancel)?; }
                    if matrix != Mat4::IDENTITY { return Err("缺省逆绑定与原文件不一致".into()); }
                }
            }
            let count = skin_references.get_mut(&remap.skin).ok_or("缺少源蒙皮引用计数")?;
            if *count == 0 { return Err("源蒙皮引用已失效".into()); }
            let shared = *count > 1;
            publish_node_resource(&mut json, remap.node, remap.skin, skin, shared, NodeResource::Skin)?;
            if shared { *count -= 1; }
        }
        for (index, (node, (mesh, draft))) in edited.into_iter().enumerate() {
            if index % 256 == 0 { active(cancel)?; }
            let count = references.get_mut(&mesh).ok_or("缺少源网格引用计数")?;
            if *count == 0 { return Err("源网格引用已失效".into()); }
            let shared = *count > 1;
            publish_node_mesh(&mut json, node, mesh, draft, shared)?;
            if shared { *count -= 1; }
        }
        active(cancel)?;
        // 首 buffer 是外链时由公共编码器新增 data URI，不改变原索引或写回外部文件。
        let mut draft = self.clone();
        draft.adopt_output(json, output)?;
        if let Some((marker, hash)) = self.native_scene_hash(&draft, updates[0].node)? {
            draft.set_node_extra(marker, "feathrise_geometry_hash", Some(hash))?;
        }
        *self = draft;
        Ok(())
    }
}
