//! 验证网格历史是否只改变一个节点的几何，供原实体的有界表面换代使用。

use super::{GlbStructure, index_field, list, object_at};
use serde_json::{Map, Value};

fn same_except(left: &Value, right: &Value, ignored: &[&str]) -> bool {
    let (Some(left), Some(right)) = (left.as_object(), right.as_object()) else { return false; };
    left.iter().filter(|(key, _)| !ignored.contains(&key.as_str()))
        .all(|(key, value)| right.get(key) == Some(value))
        && right.keys().filter(|key| !ignored.contains(&key.as_str())).all(|key| left.contains_key(key))
}

/// 新增通道必须来自本次追加的正确格式访问器，且与输出顶点数量一致。
fn appended_attribute(value: Option<&Value>, accessors: &[Value], old_count: usize,
    count: u64, component: u64, dimensions: &[&str]) -> bool {
    let Some(index) = value.and_then(Value::as_u64).and_then(|index| usize::try_from(index).ok()) else { return false; };
    let Some(accessor) = accessors.get(index).filter(|_| index >= old_count) else { return false; };
    accessor["componentType"].as_u64() == Some(component)
        && accessor["count"].as_u64() == Some(count)
        && accessor["type"].as_str().is_some_and(|value| dimensions.contains(&value))
        && accessor.get("normalized").is_none_or(|value| value.as_bool() == Some(false))
}

fn vertex_count(attributes: &Map<String, Value>, accessors: &[Value]) -> Option<u64> {
    let index = attributes.get("POSITION")?.as_u64().and_then(|index| usize::try_from(index).ok())?;
    accessors.get(index)?.get("count")?.as_u64()
}

/// 原图元属性不得删除；新颜色只接受旧网格的实际颜色槽，蒙皮仅接受完整的附加组。
fn geometry_attributes(old: &Value, new: &Value, primitives: &[Value], old_accessors: usize, accessors: &[Value]) -> bool {
    let (Some(old), Some(new)) = (old.as_object(), new.as_object()) else { return false; };
    if old.keys().any(|key| !new.contains_key(key)) { return false; }
    let added = new.keys().filter(|key| !old.contains_key(*key)).collect::<Vec<_>>();
    if added.is_empty() { return true; }
    let Some(count) = vertex_count(new, accessors) else { return false; };

    let skin_slot = |key: &str| {
        let suffix = key.strip_prefix("JOINTS_").or_else(|| key.strip_prefix("WEIGHTS_"))?;
        let slot = suffix.parse::<usize>().ok()?;
        (suffix == slot.to_string()).then_some(slot)
    };
    let mut old_slots = Vec::new();
    for key in old.keys().filter(|key| key.starts_with("JOINTS_") || key.starts_with("WEIGHTS_")) {
        let Some(slot) = skin_slot(key) else { return false; };
        if !old.contains_key(&format!("JOINTS_{slot}")) || !old.contains_key(&format!("WEIGHTS_{slot}")) {
            return false;
        }
        old_slots.push(slot);
    }
    let mut slots = Vec::new();
    for key in added {
        if key == "NORMAL" {
            // 无原法线的网格可通过平滑着色增加本次生成的等长浮点法线表。
            if !appended_attribute(new.get(key), accessors, old_accessors, count, 5126, &["VEC3"]) { return false; }
            continue;
        }
        if let Some(suffix) = key.strip_prefix("COLOR_") {
            let valid = suffix.parse::<usize>().ok().is_some_and(|slot| suffix == slot.to_string());
            let source = primitives.iter().any(|primitive| primitive.get("attributes").and_then(|attributes| attributes.get(key)).is_some());
            if !valid || !source || !appended_attribute(new.get(key), accessors, old_accessors, count, 5126, &["VEC3", "VEC4"]) {
                return false;
            }
            continue;
        }
        let Some(last) = old_slots.iter().copied().max() else { return false; };
        let Some(slot) = skin_slot(key) else { return false; };
        let component = if key.starts_with("JOINTS_") { 5123 } else { 5126 };
        if slot <= last || !appended_attribute(new.get(key), accessors, old_accessors, count, component, &["VEC4"])
            || old.contains_key(&format!("JOINTS_{slot}")) || old.contains_key(&format!("WEIGHTS_{slot}"))
            || !new.contains_key(&format!("JOINTS_{slot}")) || !new.contains_key(&format!("WEIGHTS_{slot}"))
        { return false; }
        slots.push(slot);
    }
    if slots.is_empty() { return true; }
    let Some(last) = old_slots.into_iter().max() else { return false; };
    slots.sort_unstable();
    slots.dedup();
    slots.into_iter().try_fold(last, |previous, slot|
        previous.checked_add(1).filter(|next| *next == slot)).is_some()
}

/// 仅接受原目标已有来源的新形态通道，不允许删除旧通道或把任意访问器伪装为新数据。
fn geometry_target(old: &Value, new: &Value, target_index: usize, attributes: &Value,
    primitives: &[Value], old_accessors: usize, accessors: &[Value]) -> bool {
    let (Some(old), Some(new)) = (old.as_object(), new.as_object()) else { return false; };
    if old.keys().any(|key| !new.contains_key(key)) { return false; }
    let Some(attributes) = attributes.as_object() else { return false; };
    let Some(count) = vertex_count(attributes, accessors) else { return false; };
    for name in new.keys().filter(|key| !old.contains_key(*key)) {
        if !matches!(name.as_str(), "POSITION" | "NORMAL" | "TANGENT") || attributes.get(name).is_none()
            || !appended_attribute(new.get(name), accessors, old_accessors, count, 5126, &["VEC3"]) {
            return false;
        }
        let source = primitives.iter().filter_map(|primitive| primitive.get("targets").and_then(Value::as_array)
            .and_then(|targets| targets.get(target_index))).any(|target| {
                target.get(name).is_some() || name != "POSITION" && target.get("POSITION").is_some()
            });
        if !source { return false; }
    }
    true
}

fn appended(left: &[Value], right: &[Value]) -> bool {
    right.len() >= left.len() && right[..left.len()] == *left
}

/// 三角条带/扇形和省略 mode 的三角列表，拓扑重建后统一写成显式三角列表。
fn geometry_mode(old: &Value, new: &Value, old_accessors: usize) -> bool {
    if old.get("mode") == new.get("mode") { return true; }
    let source = old.get("mode").map(Value::as_u64).unwrap_or(Some(4));
    let appended_accessor = |value: Option<&Value>| value.and_then(Value::as_u64)
        .and_then(|value| usize::try_from(value).ok()).is_some_and(|index| index >= old_accessors);
    matches!(source, Some(4..=6)) && new.get("mode").and_then(Value::as_u64) == Some(4)
        && appended_accessor(new.get("indices"))
        && appended_accessor(new.get("attributes").and_then(|attributes| attributes.get("POSITION")))
}

/// 作者节点只能沿用原材质；以正式事务精确重放，证明其余结构和所有字节均未被改动。
fn verified_author_geometry(before: &GlbStructure, after: &GlbStructure, node: usize) -> Result<bool, String> {
    // 普通 GLB 不走作者读取器，避免对非作者文件施加额外的场景约束。
    if before.json["nodes"][node]["extras"]["feathrise_builtin"].as_str().is_none() {
        return Ok(false);
    }
    let before_bytes = before.encode()?;
    let Some(old) = feathrise_scene_content::read_scene_author_mesh_node(&before_bytes, node)? else { return Ok(false); };
    let Some(new) = feathrise_scene_content::read_scene_author_mesh_node(&after.encode()?, node)? else { return Ok(false); };
    let Some(geometry) = new.asset_target.editable_geometry() else { return Ok(false); };
    if old.id != new.id || old.asset_target.with_editable_geometry(geometry)? != new.asset_target {
        return Ok(false);
    }
    let Some(replayed) = feathrise_scene_content::replace_scene_author_mesh(
        &before_bytes, node, &old.id, &old.asset_target, &new.asset_target)? else { return Ok(false); };
    let replayed = GlbStructure::from_bytes(&replayed)?;
    Ok(replayed.json == after.json && replayed.binary == after.binary)
}

/// 只允许受信场景根的摘要字段随几何换代；完整配方核验留在文件交接边界。
fn verified_scene_hash(before: &GlbStructure, after: &GlbStructure, old_nodes: &[Value], new_nodes: &[Value], target: usize)
    -> Result<Option<usize>, String> {
    let mut changed = old_nodes.iter().zip(new_nodes).enumerate()
        .filter(|(index, (old, new))| *index != target && old != new);
    let Some((marker, (old, new))) = changed.next() else { return Ok(None); };
    if changed.next().is_some() || !same_except(old, new, &["extras"])
        || !same_except(&old["extras"], &new["extras"], &["feathrise_geometry_hash"])
        || old["extras"]["feathrise_scene_id"].as_str().is_none()
        || old["extras"]["feathrise_geometry_hash"].as_str().is_none()
        || new["extras"]["feathrise_geometry_hash"].as_str().is_none()
    { return Ok(None); }
    let Some((root, hash)) = before.native_scene_hash(after, target)? else { return Ok(None); };
    Ok((root == marker && hash == new["extras"]["feathrise_geometry_hash"]).then_some(marker))
}

impl GlbStructure {
    /// 后台验证追加式变更；未知字段、动画、材质、骨架及其他节点必须逐项保持。
    pub fn verify_mesh_geometry_transition(before: &[u8], after: &[u8], node: usize) -> Result<(), String> {
        Self::from_bytes(before)?.verify_mesh_geometry_change(&Self::from_bytes(after)?, node)
    }

    /// 预览、提交与文件核验共用同一组约束，普通节点直接比对已冻结的结构和缓冲。
    pub fn verify_mesh_geometry_change(&self, after: &Self, node: usize) -> Result<(), String> {
        let before = self;
        let reject = || "网格结果包含其他结构变更，无法安全沿用原模型根".to_owned();
        let before_chunks = before.chunks.iter().filter(|chunk| !matches!(chunk.kind, super::super::JSON_CHUNK | super::super::BIN_CHUNK));
        let after_chunks = after.chunks.iter().filter(|chunk| !matches!(chunk.kind, super::super::JSON_CHUNK | super::super::BIN_CHUNK));
        if !before_chunks.map(|chunk| (chunk.kind, &chunk.bytes)).eq(after_chunks.map(|chunk| (chunk.kind, &chunk.bytes))) {
            return Err(reject());
        }
        if verified_author_geometry(before, after, node)? { return Ok(()); }
        if !same_except(&before.json, &after.json, &["nodes", "meshes", "accessors", "bufferViews", "buffers"])
            || !after.binary.starts_with(&before.binary)
            || !appended(list(&before.json, "accessors")?, list(&after.json, "accessors")?)
            || !appended(list(&before.json, "bufferViews")?, list(&after.json, "bufferViews")?)
        { return Err(reject()); }
        let old_buffers = list(&before.json, "buffers")?;
        let new_buffers = list(&after.json, "buffers")?;
        let separate = old_buffers.first().is_some_and(|buffer| buffer.get("uri").is_some());
        let output = if separate {
            // 外链首缓冲不可覆盖：旧定义逐字不变，只接受一个新建的内嵌数据缓冲。
            if new_buffers.len() != old_buffers.len() + 1 || !appended(old_buffers, new_buffers)
                || before.binary != after.binary
            { return Err(reject()); }
            let buffer = &new_buffers[old_buffers.len()];
            if buffer.as_object().is_none_or(|object| object.len() != 2)
                || !buffer["uri"].as_str().is_some_and(|uri| uri.starts_with("data:application/octet-stream;base64,"))
                || index_field(buffer, "byteLength")? != after.buffer(old_buffers.len())?.len()
            { return Err(reject()); }
            old_buffers.len()
        } else {
            if old_buffers.len() != new_buffers.len()
                || old_buffers.iter().zip(new_buffers).enumerate().any(|(index, (old, new))|
                    if index == 0 { !same_except(old, new, &["byteLength"]) } else { old != new })
            { return Err(reject()); }
            0
        };
        let first_view = list(&before.json, "bufferViews")?.len();
        let minimum_offset = if separate { 0 } else { before.binary.len() };
        for view in &list(&after.json, "bufferViews")?[first_view..] {
            let offset = view.get("byteOffset").map(super::index_value).transpose()?.unwrap_or(0);
            let end = offset.checked_add(index_field(view, "byteLength")?).ok_or_else(reject)?;
            if index_field(view, "buffer")? != output || offset < minimum_offset
                || end > after.buffer(output)?.len()
            { return Err(reject()); }
        }

        let old_nodes = list(&before.json, "nodes")?;
        let new_nodes = list(&after.json, "nodes")?;
        if old_nodes.len() != new_nodes.len() || node >= old_nodes.len() { return Err(reject()); }
        let other_nodes_changed = old_nodes.iter().zip(new_nodes).enumerate()
            .any(|(index, (old, new))| index != node && old != new);
        let marker = if other_nodes_changed {
            verified_scene_hash(before, after, old_nodes, new_nodes, node)?
        } else { None };
        if old_nodes.iter().zip(new_nodes).enumerate().any(|(index, (old, new))|
            if index == node { !same_except(old, new, &["mesh"]) }
            else { old != new && Some(index) != marker }) { return Err(reject()); }
        let old_index = index_field(&old_nodes[node], "mesh")?;
        let new_index = index_field(&new_nodes[node], "mesh")?;
        let old_meshes = list(&before.json, "meshes")?;
        let new_meshes = list(&after.json, "meshes")?;
        let copied = new_index == old_meshes.len();
        if (copied && new_meshes.len() != old_meshes.len() + 1)
            || (!copied && (new_index != old_index || new_meshes.len() != old_meshes.len()))
            || old_meshes.iter().enumerate().any(|(index, old)| {
                (copied || index != old_index) && new_meshes.get(index) != Some(old)
            })
            || (!copied && old_nodes.iter().enumerate().any(|(index, item)|
                index != node && index_field(item, "mesh").ok() == Some(old_index)))
        { return Err(reject()); }
        let old_mesh = object_at(&before.json, "meshes", old_index)?;
        let new_mesh = object_at(&after.json, "meshes", new_index)?;
        if !same_except(old_mesh, new_mesh, &["primitives", "extras"]) { return Err(reject()); }
        // 面、接缝与修改器按各自协议校验，其他插件的 extras 仍必须逐项一致。
        let mappings = [super::polygons::KEY, super::seams::KEY];
        let modifier = super::modifiers::KEY;
        if old_mesh.get("extras") != new_mesh.get("extras") {
            let empty = Value::Object(Map::new());
            if !same_except(old_mesh.get("extras").unwrap_or(&empty), new_mesh.get("extras").unwrap_or(&empty),
                &[mappings[0], mappings[1], modifier]) {
                return Err(reject());
            }
        }
        // 坐标或索引已变却沿用旧摘要时，extras 字节可能完全相同，仍须按实际输出复核。
        if mappings.iter().any(|key| new_mesh["extras"].get(*key).is_some())
            && after.mesh_editing_metadata(new_index, &after.polygon_parts(new_index)?)?.stale {
            return Err(reject());
        }
        // 恢复原始图元可以合法地引用较早的访问器，须按上次已核验的基础架构校验。
        // 显式应用只清除配方时不接触旧引用，因此也能安全地接管失效配方的当前结果。
        let clear_only = old_mesh["extras"].get(modifier).is_some() && new_mesh["extras"].get(modifier).is_none()
            && old_mesh["primitives"] == new_mesh["primitives"]
            && mappings.iter().all(|&key| old_mesh["extras"].get(key) == new_mesh["extras"].get(key));
        let mut restored;
        let baseline = if !clear_only && before.read_modifiers(old_mesh, None)?.is_some_and(|o| !o.show_base) {
            restored = old_mesh.clone();
            super::modifiers::restore(&mut restored, &old_mesh["extras"][modifier]["base"])?;
            &restored
        } else { old_mesh };
        if after.read_modifiers(new_mesh, None)?.is_some_and(|o| !o.show_base)
            && new_mesh["extras"][modifier]["base"] != super::modifiers::base_geometry(baseline)? {
            return Err(reject());
        }
        // 从编辑基础切回未改变的结果时，旧访问器同样合法。只接受已校验缓存逐项还原的那组图元。
        let mut cached;
        let baseline = if !clear_only && old_mesh["extras"][modifier].get("result").is_some()
            && let Some(options) = before.read_modifiers(old_mesh, None)?
            && before.reusable_result(node, old_mesh, options, None)?
            && super::modifiers::base_geometry(new_mesh)? == old_mesh["extras"][modifier]["result"] {
            cached = old_mesh.clone();
            super::modifiers::restore(&mut cached, &old_mesh["extras"][modifier]["result"])?;
            &cached
        } else { baseline };
        let old_primitives = list(baseline, "primitives")?;
        let new_primitives = list(new_mesh, "primitives")?;
        if old_primitives.len() != new_primitives.len() { return Err(reject()); }
        let old_accessors = list(&before.json, "accessors")?.len();
        let accessors = list(&after.json, "accessors")?;
        for (old, new) in old_primitives.iter().zip(new_primitives) {
            if !same_except(old, new, &["attributes", "indices", "targets", "mode"])
                || !geometry_mode(old, new, old_accessors)
                || !geometry_attributes(&old["attributes"], &new["attributes"], old_primitives, old_accessors, accessors)
            { return Err(reject()); }
            let old_targets = list(old, "targets")?;
            let new_targets = list(new, "targets")?;
            if old_targets.len() != new_targets.len()
                || old_targets.iter().zip(new_targets).enumerate().any(|(index, (before, after))|
                    !geometry_target(before, after, index, &new["attributes"], old_primitives, old_accessors, accessors))
            { return Err(reject()); }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{reader::JSON_CHUNK, types::Chunk};
    use crate::data::structure::mesh::{PrimitivePositionEdit, PrimitivePositionTransform, PrimitiveTopologyEdit, VertexSource};
    use bevy::prelude::{Mat3, Vec3};
    use serde_json::json;
    use std::sync::Arc;

    #[test]
    fn geometry_receipt_proves_copy_on_write_and_rejects_unrelated_changes() {
        let positions = [Vec3::ZERO, Vec3::X, Vec3::Y];
        let bytes: Vec<u8> = positions.iter().flat_map(|point| point.to_array()).flat_map(f32::to_le_bytes).collect();
        let source = GlbStructure {
            json: json!({ "asset": {"version": "2.0"},
                "nodes": [{"mesh": 0}, {"mesh": 0, "translation": [1, 0, 0]}],
                "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "material": 0}]}],
                "materials": [{"doubleSided": true}], "animations": [{"name": "保留"}],
                "buffers": [{"byteLength": 36}], "bufferViews": [{"buffer": 0, "byteLength": 36}],
                "accessors": [{"bufferView": 0, "type": "VEC3", "componentType": 5126, "count": 3}] }),
            chunks: vec![Chunk { kind: JSON_CHUNK, bytes: Arc::default() }], binary: bytes.into(), buffers: Vec::new(), external: Arc::default(),
        };
        let before = source.encode().unwrap();
        let mut changed = GlbStructure::from_bytes(&before).unwrap();
        let moved = [Vec3::Z, Vec3::X, Vec3::Y];
        assert!(changed.replace_mesh_positions(0, 0, &[PrimitivePositionEdit {
            primitive: 0, expected_positions: &positions, expected_indices: &[0, 1, 2], positions: &moved,
        }]).unwrap());
        let after = changed.encode().unwrap();
        GlbStructure::verify_mesh_geometry_transition(&before, &after, 0).unwrap();
        assert_ne!(changed.json["nodes"][0]["mesh"], changed.json["nodes"][1]["mesh"]);

        for (path, value) in [
            ("/nodes/1/translation/0", json!(2)),
            ("/materials/0/doubleSided", json!(false)),
            ("/animations/0/name", json!("丢失")),
            ("/accessors/0/count", json!(2)),
        ] {
            let mut altered = GlbStructure::from_bytes(&after).unwrap();
            *altered.json.pointer_mut(path).unwrap() = value;
            assert!(GlbStructure::verify_mesh_geometry_transition(&before, &altered.encode().unwrap(), 0).is_err(), "{path}");
        }
        let mut altered = GlbStructure::from_bytes(&after).unwrap();
        Arc::make_mut(&mut altered.binary)[0] ^= 1;
        assert!(GlbStructure::verify_mesh_geometry_transition(&before, &altered.encode().unwrap(), 0).is_err());
    }

    #[test]
    fn geometry_receipt_accepts_unsaved_animation_on_a_skinned_document() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../feathrise_editor_animation/tests/fixtures/animation_preview/skinned_animated_rig.glb");
        let mut document = crate::data::AnimationDocument::load(&path).unwrap();
        document.clips[0].name = "尚未保存的动作".into();
        let before = document.encode().unwrap();
        let structure = GlbStructure::from_bytes(&before).unwrap();
        let node = (0..document.nodes.len()).find(|&node| structure.primitive_count(node).is_ok()).unwrap();
        let mesh = structure.node(node).unwrap().mesh.unwrap();
        let (positions, indices) = structure.primitive_geometry(node, 0).unwrap();
        let moved = positions.iter().map(|point| *point + Vec3::new(0.25, 0.5, 0.75)).collect::<Vec<_>>();
        let affected = (0..positions.len() as u32).collect::<Vec<_>>();
        let after = document.edit_structure_if_changed(|structure| structure.replace_mesh_positions_transformed(node, mesh,
            &[PrimitivePositionEdit { primitive: 0, expected_positions: &positions,
                expected_indices: &indices, positions: &moved }],
            &[PrimitivePositionTransform { primitive: 0, local_linear: Mat3::IDENTITY, affected: &affected, mirrored: &[], weighted: &[] }])).unwrap().unwrap();
        GlbStructure::verify_mesh_geometry_transition(&before, &after.encode().unwrap(), node).unwrap();
        assert_eq!(after.clips[0].name, "尚未保存的动作");
    }

    #[test]
    fn geometry_receipt_accepts_subdivision_of_nonindexed_morph_triangles() {
        use crate::data::structure::mesh::position::tests::fixture;
        for source_mode in [None, Some(5), Some(6)] {
            let mut source = fixture();
            for index in 0..=7 { source.json["accessors"][index]["count"] = json!(3); }
            let primitive = source.json["meshes"][0]["primitives"][0].as_object_mut().unwrap();
            primitive.remove("indices");
            if let Some(mode) = source_mode { primitive.insert("mode".into(), json!(mode)); }
            else { primitive.remove("mode"); }
            let before = source.encode().unwrap();
            let (old, indices) = source.primitive_geometry(0, 0).unwrap();
            let vertices = [VertexSource::Original(0), VertexSource::Original(1), VertexSource::Original(2),
                VertexSource::Interpolated(vec![(0, 0.5), (1, 0.5)])];
            let positions = [old[0], old[1], old[2], (old[0] + old[1]) * 0.5];
            assert!(source.replace_mesh_topology(0, 0, &[PrimitiveTopologyEdit {
                primitive: 0, expected_positions: &old, expected_indices: &indices,
                vertices: &vertices, positions: &positions, indices: &[0, 3, 2, 3, 1, 2],
            }]).unwrap());
            let after = source.encode().unwrap();
            GlbStructure::verify_mesh_geometry_transition(&before, &after, 0).unwrap();
            assert!(source.json["meshes"][1]["primitives"][0]["targets"][0].get("POSITION").is_some());
            for (key, value) in [("mode", json!(1)), ("material", json!(1))] {
                let mut tampered = GlbStructure::from_bytes(&after).unwrap();
                tampered.json["meshes"][1]["primitives"][0][key] = value;
                assert!(GlbStructure::verify_mesh_geometry_transition(&before, &tampered.encode().unwrap(), 0).is_err(), "{key}");
            }
            let mut tampered = GlbStructure::from_bytes(&after).unwrap();
            tampered.json["meshes"][1]["primitives"][0]["targets"][0]["NORMAL"] = json!(0);
            assert!(GlbStructure::verify_mesh_geometry_transition(&before, &tampered.encode().unwrap(), 0).is_err());
        }
    }

    #[test]
    fn geometry_receipt_accepts_only_complete_appended_skin_sets() {
        use crate::data::structure::mesh::position::tests::fixture;
        let mut source = fixture();
        let binary = Arc::make_mut(&mut source.binary);
        for (vertex, ids) in [[0_u16, 1, 2, 3], [4, 5, 6, 7]].into_iter().enumerate() {
            for (component, id) in ids.into_iter().enumerate() {
                let offset = 208 + vertex * 8 + component * 2;
                binary[offset..offset + 2].copy_from_slice(&id.to_le_bytes());
                let offset = 240 + vertex * 16 + component * 4;
                binary[offset..offset + 4].copy_from_slice(&0.25_f32.to_le_bytes());
            }
        }
        let before = source.encode().unwrap();
        let (old, indices) = source.primitive_geometry(0, 0).unwrap();
        let vertices = [VertexSource::Original(0), VertexSource::Original(1), VertexSource::Original(2),
            VertexSource::Original(3), VertexSource::Interpolated(vec![(0, 0.5), (1, 0.5)])];
        let mut positions = old.clone();
        positions.push((old[0] + old[1]) * 0.5);
        assert!(source.replace_mesh_topology(0, 0, &[PrimitiveTopologyEdit {
            primitive: 0, expected_positions: &old, expected_indices: &indices,
            vertices: &vertices, positions: &positions, indices: &[0, 4, 2, 4, 1, 2],
        }]).unwrap());
        let after = source.encode().unwrap();
        GlbStructure::verify_mesh_geometry_transition(&before, &after, 0).unwrap();

        for tamper in 0..5 {
            let mut altered = GlbStructure::from_bytes(&after).unwrap();
            let attributes = altered.json["meshes"][1]["primitives"][0]["attributes"].as_object_mut().unwrap();
            match tamper {
                0 => { attributes.remove("WEIGHTS_1"); }
                1 => { attributes.insert("JOINTS_1".into(), json!(0)); }
                2 => { attributes.insert("_UNRELATED".into(), json!(0)); }
                3 => { attributes.remove("JOINTS_0"); }
                _ => {
                    let joints = attributes.remove("JOINTS_1").unwrap();
                    let weights = attributes.remove("WEIGHTS_1").unwrap();
                    attributes.insert("JOINTS_3".into(), joints);
                    attributes.insert("WEIGHTS_3".into(), weights);
                }
            }
            assert!(GlbStructure::verify_mesh_geometry_transition(&before, &altered.encode().unwrap(), 0).is_err(),
                "异常属性 {tamper} 不得发布几何回执");
        }
    }

    #[test]
    fn geometry_receipt_only_accepts_a_verified_scene_author_hash() {
        use feathrise_scene_content::{ScenePlacementsAsset, SCENE_SCHEMA_VERSION, write_scene_placements_glb};
        let placements = ["author", "native"].into_iter().map(|id| json!({
            "id": id, "asset_target": {"kind":"cuboid", "size_mm":[1000,1000,1000],
                "color_srgb":[128,128,128], "roughness_milli":500, "collision":true},
            "translation":[0,0,0], "yaw_degrees":0, "scale":[1,1,1]
        })).collect::<Vec<_>>();
        let scene: ScenePlacementsAsset = serde_json::from_value(json!({
            "schema_version": SCENE_SCHEMA_VERSION, "scene_id": "SCENE-receipt", "placements": placements
        })).unwrap();
        let mut original = GlbStructure::from_bytes(&write_scene_placements_glb(&scene, "scene.glb", None).unwrap()).unwrap();
        // 第二节点是普通 GLB 网格，并故意共享第一节点的作者网格以覆盖写时复制。
        original.set_node_extra(2, "feathrise_builtin", None).unwrap();
        original.set_node_extra(2, "feathrise_builtin_mesh", None).unwrap();
        original.json["nodes"][2]["mesh"] = original.json["nodes"][1]["mesh"].clone();
        let before = original.encode().unwrap();
        assert!(feathrise_scene_content::read_scene_placements(&before, "scene.glb").unwrap()
            .placements.iter().any(|record| record.asset_target.is_builtin_mesh()));
        let mesh = original.node(2).unwrap().mesh.unwrap();
        let (positions, indices) = original.primitive_geometry(2, 0).unwrap();
        let moved = positions.iter().map(|position| *position + Vec3::X).collect::<Vec<_>>();
        assert!(original.replace_mesh_positions(2, mesh, &[PrimitivePositionEdit {
            primitive: 0, expected_positions: &positions, expected_indices: &indices, positions: &moved,
        }]).unwrap());
        let unbound = original.encode().unwrap();
        let after = feathrise_scene_content::rebind_scene_native_geometry_hash(&before, &unbound, 2).unwrap().unwrap();
        let previous = GlbStructure::from_bytes(&before).unwrap();
        crate::data::writer::take_glb_encodes();
        previous.finish_mesh_geometry_change(&mut original, 2).unwrap();
        previous.verify_mesh_geometry_change(&original, 2).unwrap();
        assert_eq!(crate::data::writer::take_glb_encodes(), 0);
        assert_eq!(original.json, GlbStructure::from_bytes(&after).unwrap().json);
        feathrise_scene_content::verify_scene_author_geometry_preserved(&before, &original.encode().unwrap()).unwrap();
        GlbStructure::verify_mesh_geometry_transition(&before, &after, 2).unwrap();

        for (path, value) in [
            ("/nodes/0/extras/feathrise_geometry_hash", json!("forged")),
            ("/nodes/0/extras/feathrise_scene_id", json!("SCENE-other")),
            ("/nodes/1/extras/feathrise_builtin", json!("changed")),
        ] {
            let mut altered = GlbStructure::from_bytes(&after).unwrap();
            *altered.json.pointer_mut(path).unwrap() = value;
            assert!(GlbStructure::verify_mesh_geometry_transition(&before, &altered.encode().unwrap(), 2).is_err(), "{path}");
        }
        let mut plain = GlbStructure::from_bytes(&before).unwrap();
        plain.set_node_extra(0, "feathrise_scene_id", None).unwrap();
        let before_plain = plain.encode().unwrap();
        let mut forged = GlbStructure::from_bytes(&after).unwrap();
        forged.set_node_extra(0, "feathrise_scene_id", None).unwrap();
        assert!(GlbStructure::verify_mesh_geometry_transition(&before_plain, &forged.encode().unwrap(), 2).is_err());
    }

    #[test]
    fn geometry_receipt_replays_only_the_selected_author_geometry() {
        use crate::data::AnimationDocument;
        use crate::resources::Edit;
        use feathrise_scene_content::{ScenePlacementsAsset, SCENE_SCHEMA_VERSION, write_scene_placements_glb};
        let placements = ["a", "b"].into_iter().map(|id| json!({
                "id": id, "asset_target": {"kind":"cuboid", "size_mm":[1000,1000,1000],
                    "color_srgb":[100,120,140], "roughness_milli":500, "collision":true},
                "translation":[0,0,0], "yaw_degrees":0, "scale":[1,1,1]
            })).collect::<Vec<_>>();
        let scene: ScenePlacementsAsset = serde_json::from_value(json!({
            "schema_version": SCENE_SCHEMA_VERSION, "scene_id": "SCENE-author-receipt", "placements": placements
        })).unwrap();
        let mut bytes = write_scene_placements_glb(&scene, "scene.glb", None).unwrap();
        bytes.extend_from_slice(&4_u32.to_le_bytes());
        bytes.extend_from_slice(b"EXT1abcd");
        let length = bytes.len() as u32;
        bytes[8..12].copy_from_slice(&length.to_le_bytes());
        let mut document = AnimationDocument::from_glb_bytes(std::path::Path::new("scene.glb"), bytes).unwrap();
        let creation = Edit::AppendClip(Arc::new(document.create_clip().unwrap()));
        creation.apply(&mut document, true).unwrap();
        document.clips[0].name = "未保存动作".into();
        let before = document.encode().unwrap();
        let original = &scene.placements[0].asset_target;
        let geometry = original.editable_geometry().unwrap();
        let points = geometry.vertices().iter().map(|point| [point[0] + 100, point[1], point[2]]).collect();
        let target = original.with_editable_geometry(geometry.with_vertices(points).unwrap()).unwrap();
        let after = document.edit_author_mesh_if_changed(1, "a", original, &target).unwrap().unwrap().encode().unwrap();
        GlbStructure::verify_mesh_geometry_transition(&before, &after, 1).unwrap();

        for (path, value) in [
            ("/nodes/2/name", json!("篡改其他节点")),
            ("/animations/0/name", json!("篡改未保存动作")),
            ("/materials/0/doubleSided", json!(true)),
        ] {
            let mut altered = GlbStructure::from_bytes(&after).unwrap();
            match path {
                "/nodes/2/name" => altered.json["nodes"][2]["name"] = value,
                "/animations/0/name" => altered.json["animations"][0]["name"] = value,
                _ => altered.json["materials"][0]["doubleSided"] = value,
            }
            assert!(GlbStructure::verify_mesh_geometry_transition(&before, &altered.encode().unwrap(), 1).is_err(), "{path}");
        }
        let mut altered = GlbStructure::from_bytes(&after).unwrap();
        let chunk = altered.chunks.iter_mut().find(|chunk| chunk.kind == u32::from_le_bytes(*b"EXT1")).unwrap();
        Arc::make_mut(&mut chunk.bytes)[0] ^= 1;
        assert!(GlbStructure::verify_mesh_geometry_transition(&before, &altered.encode().unwrap(), 1).is_err());

        let mut recolored = target.clone();
        match &mut recolored {
            feathrise_scene_content::ScenePlacementAssetTarget::EditableCuboid { color_srgb, .. } => *color_srgb = [1, 2, 3],
            _ => panic!("夹具应保留立方体拓扑"),
        }
        let recolored = feathrise_scene_content::replace_scene_author_mesh(&before, 1, "a", original, &recolored).unwrap().unwrap();
        // 节点级表面沿用原材质，不能把材质变更误认成纯几何。
        assert!(GlbStructure::verify_mesh_geometry_transition(&before, &recolored, 1).is_err());
    }
}
