//! 把受检权重草稿交给公共 GLB 结构编码，保留未修改的资源与数据块。

use super::{asset::Document, skin_partition::{self, PartitionDraft, validate_row}};
use crate::files::active;
use feathrise_editor_animation_model::data::{GlbSkinRemap, GlbWeightUpdate};
use feathrise_editor_glb_model::{
    joint_palette::{AuthorOrder, author_order},
    weights::{Skin, VertexWeights},
};
use std::{collections::{BTreeMap, BTreeSet}, sync::{Arc, atomic::AtomicBool}};

#[cfg(test)]
#[path = "file/partition_tests.rs"]
mod partition_tests;
#[cfg(test)]
#[path = "file/partition_mixed_tests.rs"]
mod partition_mixed_tests;

struct Encoded {
    node: usize,
    mesh: usize,
    skin: usize,
    primitive: usize,
    count: usize,
    bytes: Vec<u8>,
}

struct Remap {
    node: usize,
    mesh: usize,
    skin: Arc<Skin>,
    order: Vec<usize>,
}

/// 已有图元修权和新增服装共用关节槽检查和 GLB 交错编码。
pub(super) fn encode_rows(weights: &[VertexWeights], count: usize, slot_map: Option<&[usize]>,
    cancel: &AtomicBool) -> Result<Vec<u8>, String> {
    let length = weights.len().checked_mul(24).ok_or("GLB 权重长度溢出")?;
    let mut bytes = Vec::new();
    bytes.try_reserve(length).map_err(|_| "无法为权重缓冲分配空间")?;
    for block in weights.chunks(4096) {
        active(cancel)?;
        for row in block {
            validate_row(row, count)?;
            for (joint, weight) in row.joints.into_iter().zip(row.weights) {
                let mapped = slot_map.map_or(joint, |slots| slots[joint]);
                let local = match u16::try_from(mapped) {
                    Ok(local) => local,
                    Err(_) if weight == 0.0 => 0,
                    Err(_) => return Err("实际关节影响需要自动分片".into()),
                };
                bytes.extend(local.to_le_bytes());
            }
            for weight in row.weights { bytes.extend(weight.to_le_bytes()); }
        }
    }
    Ok(bytes)
}

pub(super) fn encode_bytes(doc: &Document, draft: &[Arc<[VertexWeights]>], cancel: &AtomicBool) -> Result<Arc<Vec<u8>>, String> {
    if draft.len() != doc.surfaces.len() {
        return Err("草稿与蒙皮图元数量不一致".into());
    }
    let mut nodes = BTreeMap::<usize, Vec<usize>>::new();
    for (index, surface) in doc.surfaces.iter().enumerate() {
        if index % 256 == 0 { active(cancel)?; }
        nodes.entry(surface.info.node).or_default().push(index);
    }
    let mut encoded = Vec::new();
    let mut remaps = Vec::new();
    let mut structure = (*doc.structure).clone();
    if doc.fallback_reason.is_some() {
        // 同一冻结来源中的其他作者节点仍可持有有效映射。仅移除已判定失效的分组。
        structure.retain_verified_skin_partitions(cancel)?;
    }
    let already_partitioned = structure.partitioned_skin_sources()?.into_iter()
        .map(|(node, _, _)| node).collect::<BTreeSet<_>>();
    let authored = if already_partitioned.is_empty() { None } else { Some(structure.author_skin_parts(cancel)?) };
    let mut partitions = Vec::new();
    for (node, surfaces) in nodes {
        active(cancel)?;
        let mut changed = false;
        for (position, &index) in surfaces.iter().enumerate() {
            if position % 256 == 0 { active(cancel)?; }
            changed |= !Arc::ptr_eq(&doc.surfaces[index].info.original, &draft[index]);
        }
        if !changed { continue; }
        let first = &doc.surfaces[surfaces[0]].info;
        let mut offsets = Vec::new();
        offsets.try_reserve_exact(surfaces.len()).map_err(|_| "无法为图元索引分配空间")?;
        let mut rows = 0usize;
        for &index in &surfaces {
            let info = &doc.surfaces[index].info;
            if info.mesh != first.mesh || info.skin.index != first.skin.index
                || draft[index].len() != info.original.len()
            { return Err("同一节点的网格、蒙皮或顶点数量已变化".into()); }
            offsets.push(rows);
            rows = rows.checked_add(draft[index].len()).ok_or("权重顶点数量溢出")?;
        }
        // 一个节点的所有图元使用同一 skin；重排时连同未编辑图元一起映射，不能改变其关节身份。
        let order = author_order(first.skin.joints.len(), rows, 4, cancel, |row, slot| {
            let group = offsets.partition_point(|&offset| offset <= row).checked_sub(1)?;
            let vertex = draft.get(*surfaces.get(group)?)?.get(row - offsets[group])?;
            Some((vertex.joints[slot], vertex.weights[slot]))
        })?;
        if already_partitioned.contains(&node) || matches!(&order, AuthorOrder::Split) {
            partitions.push(PartitionDraft::prepare(doc, draft, &surfaces,
                authored.as_ref().and_then(|parts| parts.nodes.get(&node)), cancel)?);
            continue;
        }
        let (slot_map, reorder) = match order {
            AuthorOrder::Original => (None, None),
            AuthorOrder::Reordered { order, slot } => (Some(slot), Some(order)),
            AuthorOrder::Split => unreachable!("超出单片能力已交给公共分组"),
        };
        for &index in &surfaces {
            active(cancel)?;
            let surface = &doc.surfaces[index];
            let weights = &draft[index];
            if slot_map.is_none() && Arc::ptr_eq(&surface.info.original, weights) { continue; }
            let bytes = encode_rows(weights, first.skin.joints.len(), slot_map.as_deref(), cancel)?;
            encoded.push(Encoded { node, mesh: surface.info.mesh, skin: surface.info.skin.index,
                primitive: surface.info.primitive, count: weights.len(), bytes });
        }
        if let Some(order) = reorder {
            remaps.push(Remap { node, mesh: first.mesh, skin: first.skin.clone(), order });
        }
    }
    drop(authored);
    let updates: Vec<_> = encoded.iter().map(|part| GlbWeightUpdate {
        node: part.node, mesh: part.mesh, skin: part.skin, primitive: part.primitive, count: part.count, bytes: &part.bytes,
    }).collect();
    let skins: Vec<_> = remaps.iter().map(|part| GlbSkinRemap {
        node: part.node, mesh: part.mesh, skin: part.skin.index, order: &part.order,
        inverse_bindposes: &part.skin.inverse_bindposes,
    }).collect();
    if !updates.is_empty() {
        structure.replace_skin_weights(&updates, &skins, cancel)?;
    } else if partitions.is_empty() {
        return Err("当前模型没有待保存的权重修改".into());
    }
    skin_partition::apply(&mut structure, &partitions, cancel)?;
    // 标准节点可能共享访问器或蒙皮，提交前复验仍保留的作者组。
    structure.author_skin_parts(cancel)?;
    active(cancel)?;
    let bytes = structure.encode()?;
    active(cancel)?;
    Ok(Arc::new(bytes))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use super::super::asset::decode;
    use feathrise_editor_animation_model::{
        data::{AnimationDocument, GlbExternalSnapshot, GlbStructure},
        resources::Edit,
    };
    use serde_json::{Value, json};
    use std::sync::atomic::AtomicBool;

    fn structure(bytes: &[u8]) -> Arc<GlbStructure> {
        Arc::new(GlbStructure::from_bytes(bytes).unwrap())
    }

    pub(in crate::weights) fn fixture(extra_influences: bool, morph: bool) -> Arc<Vec<u8>> {
        let mut bin = Vec::new();
        for position in [[0.0_f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for value in position { bin.extend(value.to_le_bytes()); }
        }
        for index in [0_u16, 1, 2, 0] { bin.extend(index.to_le_bytes()); }
        for _ in 0..3 { for index in [0_u16, 1, 0, 0] { bin.extend(index.to_le_bytes()); } }
        for _ in 0..3 { for value in [1.0_f32, 0.0, 0.0, 0.0] { bin.extend(value.to_le_bytes()); } }
        let mut primitive = json!({"attributes": {"POSITION": 0, "JOINTS_0": 2, "WEIGHTS_0": 3}, "indices": 1});
        if extra_influences {
            primitive["attributes"]["JOINTS_1"] = json!(2);
            primitive["attributes"]["WEIGHTS_1"] = json!(3);
        }
        if morph { primitive["targets"] = json!([{"POSITION": 0}]); }
        let json = json!({
            "asset": {"version": "2.0"}, "scene": 0,
            "scenes": [{"nodes": [0, 1, 2]}],
            "nodes": [{"mesh": 0, "skin": 0, "extras": {"author": "preserved"}}, {"name": "left"}, {"name": "right"}],
            "skins": [{"joints": [1, 2]}], "meshes": [{"primitives": [primitive]}],
            "buffers": [{"byteLength": bin.len()}],
            "bufferViews": [
                {"buffer": 0, "byteOffset": 0, "byteLength": 36},
                {"buffer": 0, "byteOffset": 36, "byteLength": 6},
                {"buffer": 0, "byteOffset": 44, "byteLength": 24},
                {"buffer": 0, "byteOffset": 68, "byteLength": 48}
            ],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0,0,0], "max": [1,1,0]},
                {"bufferView": 1, "componentType": 5123, "count": 3, "type": "SCALAR"},
                {"bufferView": 2, "componentType": 5123, "count": 3, "type": "VEC4"},
                {"bufferView": 3, "componentType": 5126, "count": 3, "type": "VEC4"}
            ]
        });
        let mut json = serde_json::to_vec(&json).unwrap();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut bytes = Vec::new();
        bytes.extend(b"glTF"); bytes.extend(2_u32.to_le_bytes());
        bytes.extend(((28 + json.len() + bin.len()) as u32).to_le_bytes());
        bytes.extend((json.len() as u32).to_le_bytes()); bytes.extend(b"JSON"); bytes.extend(json);
        bytes.extend((bin.len() as u32).to_le_bytes()); bytes.extend(b"BIN\0"); bytes.extend(bin);
        Arc::new(bytes)
    }

    #[test]
    fn scene_snapshot_round_trips_weights_and_preserves_source_metadata() {
        let cancel = AtomicBool::new(false);
        let bytes = fixture(false, false);
        let source = structure(&bytes);
        let doc = decode(source.clone(), &cancel).unwrap();
        assert!(Arc::ptr_eq(&source, &doc.structure));
        let mut edited = doc.surfaces[0].info.original.to_vec();
        edited[0].weights = [0.4, 0.6, 0.0, 0.0];
        let result = encode_bytes(&doc, &[edited.into()], &cancel).unwrap();
        let (json, _) = super::super::asset::chunks(&result).unwrap();
        let json: Value = serde_json::from_slice(&result[json]).unwrap();
        assert_eq!(json["nodes"][0]["extras"]["author"], "preserved");
        let decoded = decode(structure(&result), &cancel).unwrap();
        assert_eq!(decoded.surfaces[0].info.original[0].weights, [0.4, 0.6, 0.0, 0.0]);
        assert_eq!(decoded.surfaces[0].geometry().0[1], [1.0, 0.0, 0.0]);
    }

    #[test]
    fn selected_scene_weights_round_trip_without_changing_other_scene() {
        let cancel = AtomicBool::new(false);
        let bytes = fixture(false, false);
        let (json_chunk, binary) = super::super::asset::chunks(&bytes).unwrap();
        let mut json: Value = serde_json::from_slice(&bytes[json_chunk]).unwrap();
        json["nodes"].as_array_mut().unwrap().extend([
            json!({"mesh": 0, "skin": 1}), json!({"name": "other-left"}), json!({"name": "other-right"}),
        ]);
        json["skins"].as_array_mut().unwrap().push(json!({"joints": [4, 5]}));
        json["scenes"] = json!([{"nodes": [3, 4, 5]}, {"nodes": [0, 1, 2]}]);
        json["scene"] = json!(1); // 场景作者入口必须使用实际的活动场景，而非固定 Scene0。
        let mut json = serde_json::to_vec(&json).unwrap();
        json.resize(json.len().next_multiple_of(4), b' ');
        let binary = &bytes[binary];
        let mut source = Vec::new();
        source.extend(b"glTF"); source.extend(2_u32.to_le_bytes());
        source.extend(u32::try_from(28 + json.len() + binary.len()).unwrap().to_le_bytes());
        source.extend(u32::try_from(json.len()).unwrap().to_le_bytes()); source.extend(b"JSON"); source.extend(json);
        source.extend(u32::try_from(binary.len()).unwrap().to_le_bytes()); source.extend(b"BIN\0"); source.extend(binary);
        let source = structure(&source);
        let scene0 = super::super::asset::decode_scene(source.clone(), 0, &cancel).unwrap();
        let scene1 = super::super::asset::decode_scene(source.clone(), 1, &cancel).unwrap();
        assert_eq!((scene0.surfaces[0].info.node, scene0.surfaces[0].info.skin.index), (3, 1));
        assert_eq!((scene1.surfaces[0].info.node, scene1.surfaces[0].info.skin.index), (0, 0));
        assert!(super::super::asset::decode_scene(source, 2, &cancel).is_err());
        let original_other = scene0.surfaces[0].info.original.clone();
        let mut changed = scene1.surfaces[0].info.original.to_vec();
        changed[0].weights = [0.4, 0.6, 0.0, 0.0];
        let saved = encode_bytes(&scene1, &[changed.into()], &cancel).unwrap();
        let reopened = structure(&saved);
        let other = super::super::asset::decode_scene(reopened.clone(), 0, &cancel).unwrap();
        let edited = super::super::asset::decode_scene(reopened, 1, &cancel).unwrap();
        assert_eq!(other.surfaces[0].info.original.as_ref(), original_other.as_ref());
        assert_eq!(edited.surfaces[0].info.original[0].weights, [0.4, 0.6, 0.0, 0.0]);
    }

    #[test]
    fn unsupported_extra_influences_leave_source_untouched() {
        let cancel = AtomicBool::new(false);
        let bytes = fixture(true, false);
        let error = decode(structure(&bytes), &cancel).err().unwrap();
        assert!(error.contains("骨骼影响"), "{error}");
        assert_eq!(*bytes, *fixture(true, false));
    }

    #[test]
    fn many_valid_nodes_and_surfaces_are_not_rejected_by_fixed_budgets() {
        let source = fixture(false, false);
        let (json_chunk, binary) = super::super::asset::chunks(&source).unwrap();
        let mut json: Value = serde_json::from_slice(&source[json_chunk]).unwrap();
        let primitive = json["meshes"][0]["primitives"][0].clone();
        json["meshes"][0]["primitives"] = Value::Array(vec![primitive; 129]);
        json["nodes"].as_array_mut().unwrap().extend((0..8192).map(|_| json!({})));
        let mut json = serde_json::to_vec(&json).unwrap();
        json.resize(json.len().next_multiple_of(4), b' ');
        let bin = &source[binary];
        let size = (28 + json.len() + bin.len()) as u32;
        let json_size = json.len() as u32;
        let binary_size = bin.len() as u32;
        let mut bytes = Vec::new();
        bytes.extend(b"glTF"); bytes.extend(2_u32.to_le_bytes()); bytes.extend(size.to_le_bytes());
        bytes.extend(json_size.to_le_bytes()); bytes.extend(b"JSON"); bytes.extend(json);
        bytes.extend(binary_size.to_le_bytes()); bytes.extend(b"BIN\0"); bytes.extend(bin);
        let doc = decode(structure(&bytes), &AtomicBool::new(false)).unwrap();
        assert_eq!(doc.surfaces.len(), 129);
    }

    #[test]
    fn large_skin_edits_and_reopens_high_joint_weights() {
        use feathrise_editor_glb_model::weights::{EditRequest, Operation};
        let source = fixture(false, false);
        let (json_chunk, binary) = super::super::asset::chunks(&source).unwrap();
        let mut json: Value = serde_json::from_slice(&source[json_chunk]).unwrap();
        json["nodes"].as_array_mut().unwrap().extend((2..300).map(|i| json!({"name":format!("extra{i}")})));
        json["scenes"][0]["nodes"] = json!((0..301).collect::<Vec<_>>());
        json["skins"][0]["joints"] = json!((1..301).collect::<Vec<_>>());
        let mut json = serde_json::to_vec(&json).unwrap();
        json.resize(json.len().next_multiple_of(4), b' ');
        let bin = &source[binary];
        let mut bytes = b"glTF".to_vec();
        bytes.extend(2_u32.to_le_bytes());
        bytes.extend(((28 + json.len() + bin.len()) as u32).to_le_bytes());
        bytes.extend((json.len() as u32).to_le_bytes()); bytes.extend(b"JSON"); bytes.extend(json);
        bytes.extend((bin.len() as u32).to_le_bytes()); bytes.extend(b"BIN\0"); bytes.extend(bin);
        let cancel = AtomicBool::new(false);
        let doc = decode(structure(&bytes), &cancel).unwrap();
        assert_eq!(doc.surfaces[0].info.skin.joints.len(), 300);
        let edited = super::super::edit::prepare(&doc, EditRequest {
            surface: 0, before: doc.surfaces[0].info.original.clone(), selection: vec![0].into(),
            joint: 299, operation: Operation::Set { joint: 299, amount: 0.5, locks: vec![false; 300].into() },
            heat_peers: Vec::new(),
        }, &cancel).unwrap();
        assert_eq!(edited.changed, 1);
        assert_eq!(edited.weights[0].weight(299), 0.5);
        let saved = encode_bytes(&doc, &[edited.weights], &cancel).unwrap();
        let reopened = decode(structure(&saved), &cancel).unwrap();
        assert_eq!(reopened.surfaces[0].info.skin.joints.len(), 300);
        assert_eq!(reopened.surfaces[0].info.original[0].weight(299), 0.5);
    }

    #[test]
    fn frozen_external_buffers_round_trip_without_rewriting_original_resources() {
        for embedded_first in [false, true] {
            let folder = std::env::temp_dir().join(format!("feathrise-weight-external-{}-{}-{embedded_first}",
                std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
            std::fs::create_dir(&folder).unwrap();
            let path = folder.join("model.glb");
            let fixture = fixture(false, false);
            let (json_chunk, binary) = super::super::asset::chunks(&fixture).unwrap();
            let mut json: Value = serde_json::from_slice(&fixture[json_chunk]).unwrap();
            let bin = &fixture[binary];
            let mut skin = bin[44..].to_vec();
            for _ in 0..2 {
                for row in 0..4 { for column in 0..4 {
                    skin.extend((if row == column { 1.0_f32 } else { 0.0 }).to_le_bytes());
                }}
            }
            for time in [0.0_f32, 1.0] { skin.extend(time.to_le_bytes()); }
            for value in [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0] { skin.extend(value.to_le_bytes()); }
            let skin_path = folder.join("skin.bin");
            let image_path = folder.join("texture.png");
            let image = b"\x89PNG\r\n\x1a\nfixture";
            std::fs::write(&skin_path, &skin).unwrap();
            std::fs::write(&image_path, image).unwrap();
            json["images"] = json!([{"uri": "texture.png", "extras": {"author": "image"}}]);
            if embedded_first {
                json["buffers"] = json!([{"byteLength": bin.len()}, {"uri": "skin.bin", "byteLength": skin.len()}]);
            } else {
                std::fs::write(folder.join("geometry.bin"), &bin[..44]).unwrap();
                json["buffers"] = json!([{"uri": "geometry.bin", "byteLength": 44},
                    {"uri": "skin.bin", "byteLength": skin.len()}]);
            }
            json["bufferViews"][2] = json!({"buffer": 1, "byteOffset": 0, "byteLength": 24});
            json["bufferViews"][3] = json!({"buffer": 1, "byteOffset": 24, "byteLength": 48});
            json["bufferViews"].as_array_mut().unwrap().push(json!({"buffer": 1, "byteOffset": 72, "byteLength": 128}));
            json["bufferViews"].as_array_mut().unwrap().push(json!({"buffer": 1, "byteOffset": 200, "byteLength": 8}));
            json["bufferViews"].as_array_mut().unwrap().push(json!({"buffer": 1, "byteOffset": 208, "byteLength": 24}));
            json["accessors"].as_array_mut().unwrap().push(json!({"bufferView": 4, "componentType": 5126, "count": 2, "type": "MAT4"}));
            json["accessors"].as_array_mut().unwrap().push(json!({"bufferView": 5, "componentType": 5126, "count": 2,
                "type": "SCALAR", "min": [0], "max": [1]}));
            json["accessors"].as_array_mut().unwrap().push(json!({"bufferView": 6, "componentType": 5126, "count": 2, "type": "VEC3"}));
            json["skins"][0]["inverseBindMatrices"] = json!(4);
            json["animations"] = json!([{"name": "move", "extras": {"author": "animation"},
                "samplers": [{"input": 5, "output": 6}],
                "channels": [{"sampler": 0, "target": {"node": 1, "path": "translation"}}]}]);
            let mut json_bytes = serde_json::to_vec(&json).unwrap();
            json_bytes.resize(json_bytes.len().next_multiple_of(4), b' ');
            let mut bytes = b"glTF".to_vec();
            bytes.extend(2_u32.to_le_bytes());
            let bin_size = if embedded_first { 8 + bin.len() } else { 0 };
            bytes.extend(((20 + json_bytes.len() + bin_size) as u32).to_le_bytes());
            bytes.extend((json_bytes.len() as u32).to_le_bytes()); bytes.extend(b"JSON"); bytes.extend(&json_bytes);
            if embedded_first {
                bytes.extend((bin.len() as u32).to_le_bytes()); bytes.extend(b"BIN\0"); bytes.extend(bin);
            }
            std::fs::write(&path, &bytes).unwrap();
            let snapshot = bevy::tasks::block_on(GlbExternalSnapshot::capture_async(&path, Arc::new(bytes.clone()))).unwrap();
            let mut author = AnimationDocument::load(&path).unwrap();
            author.clips[0].name = "未保存的动作".into();
            let author = Arc::new(author);
            // 外部文件在冻结后变化时，读取仍使用旧版本，保存事务会检测到冲突。
            let changed = vec![0x55; skin.len()];
            std::fs::write(&skin_path, &changed).unwrap();
            assert!(snapshot.check_disk().is_err());
            let frozen = Arc::new(snapshot.open_structure(&bytes).unwrap());
            let cancel = AtomicBool::new(false);
            let doc = decode(frozen, &cancel).unwrap();
            assert_eq!(doc.surfaces[0].geometry().0[1], [1.0, 0.0, 0.0]);
            assert_eq!(doc.surfaces[0].info.original[0].weights, [1.0, 0.0, 0.0, 0.0]);
            let mut edited = doc.surfaces[0].info.original.to_vec();
            edited[0].weights = [0.4, 0.6, 0.0, 0.0];
            let result = encode_bytes(&doc, &[edited.into()], &cancel).unwrap();
            let json_len = u32::from_le_bytes(result[12..16].try_into().unwrap()) as usize;
            let saved: Value = serde_json::from_slice(&result[20..20 + json_len]).unwrap();
            assert_eq!(saved["buffers"][0]["uri"], json["buffers"][0]["uri"]);
            assert_eq!(saved["buffers"][1], json["buffers"][1]);
            assert_eq!(saved["images"], json["images"]);
            assert_eq!(saved["animations"], json["animations"]);
            assert_eq!(saved["nodes"][0]["extras"], json["nodes"][0]["extras"]);
            assert_eq!(&saved["bufferViews"].as_array().unwrap()[..7], json["bufferViews"].as_array().unwrap());
            if embedded_first {
                let (_, binary) = super::super::asset::chunks(&result).unwrap();
                assert_eq!(&result[binary.start..binary.start + bin.len()], bin);
            } else {
                assert!(saved["buffers"][2]["uri"].as_str().unwrap().starts_with("data:application/octet-stream;base64,"));
                assert_eq!(std::fs::read(folder.join("geometry.bin")).unwrap(), &bin[..44]);
            }
            assert_eq!(std::fs::read(&skin_path).unwrap(), changed);
            assert_eq!(std::fs::read(&image_path).unwrap(), image);
            let reopened = decode(Arc::new(snapshot.open_structure(&result).unwrap()), &cancel).unwrap();
            assert_eq!(reopened.surfaces[0].info.original[0].weights, [0.4, 0.6, 0.0, 0.0]);

            // 覆盖独立编辑页的实际事务：完整动画草稿先编码，再交由权重写入与文档历史重解析。
            let structure = Arc::new(author.inspect_structure(|structure| Ok(structure.clone())).unwrap());
            let weight_doc = decode(structure, &cancel).unwrap();
            let mut draft = weight_doc.surfaces[0].info.original.to_vec();
            draft[0].weights = [0.4, 0.6, 0.0, 0.0];
            let weight_bytes = encode_bytes(&weight_doc, &[draft.into()], &cancel).unwrap();
            let after = Arc::new(author.edit_structure(|structure| {
                *structure = GlbStructure::from_bytes(&weight_bytes)?;
                Ok(())
            }).unwrap());
            let read_weights = |document: &AnimationDocument| {
                let structure = Arc::new(document.inspect_structure(|structure| Ok(structure.clone())).unwrap());
                decode(structure, &cancel).unwrap().surfaces[0].info.original[0].weights
            };
            assert_eq!(after.clips[0].name, "未保存的动作");
            assert_eq!(read_weights(&after), [0.4, 0.6, 0.0, 0.0]);
            assert!(after.save_rebased(&path).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), bytes);

            let history = Edit::Structure { before: author, after: after.clone(),
                origin: feathrise_editor_animation_model::resources::StructureOrigin::Weights };
            let mut current = (*after).clone();
            history.apply(&mut current, false).unwrap();
            assert_eq!(read_weights(&current), [1.0, 0.0, 0.0, 0.0]);
            history.apply(&mut current, true).unwrap();
            assert_eq!(read_weights(&current), [0.4, 0.6, 0.0, 0.0]);
            std::fs::write(&skin_path, &skin).unwrap();
            let mut saved = current.save_rebased(&path).unwrap();
            assert_eq!(saved.clips[0].name, "未保存的动作");
            assert_eq!(read_weights(&saved), [0.4, 0.6, 0.0, 0.0]);
            history.apply(&mut saved, false).unwrap();
            assert!(saved.disk_unchanged(&path).unwrap());
            assert_eq!(read_weights(&saved), [1.0, 0.0, 0.0, 0.0]);
            history.apply(&mut saved, true).unwrap();
            assert_eq!(read_weights(&saved), [0.4, 0.6, 0.0, 0.0]);
            if !embedded_first { std::fs::remove_file(folder.join("geometry.bin")).unwrap(); }
            std::fs::remove_file(path).unwrap();
            std::fs::remove_file(skin_path).unwrap();
            std::fs::remove_file(image_path).unwrap();
            std::fs::remove_dir(folder).unwrap();
        }
    }

    #[test]
    fn high_author_joint_saves_and_reopens_by_node_identity_with_other_primitives_intact() {
        use bevy::prelude::{Mat4, Vec3};
        let source = fixture(false, false);
        let (json_chunk, binary_chunk) = super::super::asset::chunks(&source).unwrap();
        let mut json: Value = serde_json::from_slice(&source[json_chunk]).unwrap();
        let mut binary = source[binary_chunk].to_vec();
        let primitive = json["meshes"][0]["primitives"][0].clone();
        json["meshes"][0]["primitives"].as_array_mut().unwrap().push(primitive);
        json["nodes"].as_array_mut().unwrap().extend((3..=70_000).map(|index| json!({"name": format!("bone{index}")})));
        json["scenes"][0]["nodes"] = json!((0..=70_000).collect::<Vec<_>>());
        json["skins"][0]["joints"] = json!((1..=70_000).collect::<Vec<_>>());
        let offset = binary.len();
        for joint in 0..70_000 {
            for value in Mat4::from_translation(Vec3::new(joint as f32, 0.0, 0.0)).to_cols_array() {
                binary.extend(value.to_le_bytes());
            }
        }
        json["bufferViews"].as_array_mut().unwrap().push(json!({"buffer": 0, "byteOffset": offset, "byteLength": 70_000 * 64}));
        json["accessors"].as_array_mut().unwrap().push(json!({"bufferView": 4, "componentType": 5126, "count": 70_000, "type": "MAT4"}));
        json["skins"][0]["inverseBindMatrices"] = json!(4);
        let times = binary.len();
        for time in [0.0_f32, 0.5, 1.0] { binary.extend(time.to_le_bytes()); }
        json["bufferViews"].as_array_mut().unwrap().push(json!({"buffer": 0, "byteOffset": times, "byteLength": 12}));
        json["accessors"].as_array_mut().unwrap().push(json!({"bufferView": 5, "componentType": 5126, "count": 3, "type": "SCALAR", "min": [0.0], "max": [1.0]}));
        json["buffers"][0]["byteLength"] = json!(binary.len());
        json["animations"] = json!([{"name": "high", "samplers": [{"input": 5, "output": 0}],
            "channels": [{"sampler": 0, "target": {"node": 70_000, "path": "translation"}}]}]);
        let mut header = serde_json::to_vec(&json).unwrap();
        header.resize(header.len().next_multiple_of(4), b' ');
        let mut bytes = b"glTF".to_vec();
        bytes.extend(2_u32.to_le_bytes()); bytes.extend(((28 + header.len() + binary.len()) as u32).to_le_bytes());
        bytes.extend((header.len() as u32).to_le_bytes()); bytes.extend(b"JSON"); bytes.extend(header);
        bytes.extend((binary.len() as u32).to_le_bytes()); bytes.extend(b"BIN\0"); bytes.extend(&binary);
        let cancel = AtomicBool::new(false);
        let doc = decode(structure(&bytes), &cancel).unwrap();
        assert_eq!(doc.surfaces.len(), 2);
        assert_eq!(doc.surfaces[0].info.skin.joints.len(), 70_000);
        let mut changed = doc.surfaces[0].info.original.to_vec();
        changed[0] = VertexWeights { joints: [0, 69_999, 0, 0], weights: [0.25, 0.75, 0.0, 0.0] };
        let saved = encode_bytes(&doc, &[changed.into(), doc.surfaces[1].info.original.clone()], &cancel).unwrap();
        let (saved_json, _) = super::super::asset::chunks(&saved).unwrap();
        let saved_json: Value = serde_json::from_slice(&saved[saved_json]).unwrap();
        assert_eq!(saved_json["animations"], json["animations"]);
        assert_eq!(saved_json["skins"][0]["joints"].as_array().unwrap().len(), 70_000);
        assert_eq!(saved_json["skins"][0]["joints"][1], 70_000);
        let reopened = decode(structure(&saved), &cancel).unwrap();
        let first = &reopened.surfaces[0].info;
        let high_slot = first.original[0].joints[1];
        assert_eq!(first.skin.joints[high_slot].node, 70_000);
        assert_eq!(first.original[0].weights[1], 0.75);
        assert_eq!(first.skin.inverse_bindposes[high_slot], Mat4::from_translation(Vec3::new(69_999.0, 0.0, 0.0)));
        let untouched = &reopened.surfaces[1].info;
        assert_eq!(untouched.skin.joints[untouched.original[0].joints[0]].node, 1);
        assert_eq!(untouched.original[0].weights, [1.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn shared_mesh_weight_updates_isolate_nodes_skins_and_rigid_instances_after_reopen() {
        let source = fixture(false, false);
        let (json_chunk, binary_chunk) = super::super::asset::chunks(&source).unwrap();
        let mut json: Value = serde_json::from_slice(&source[json_chunk]).unwrap();
        let mut binary = source[binary_chunk].to_vec();
        let time_offset = binary.len();
        for time in [0.0_f32, 0.5, 1.0] { binary.extend(time.to_le_bytes()); }
        json["buffers"][0]["byteLength"] = json!(binary.len());
        json["bufferViews"].as_array_mut().unwrap().push(json!({
            "buffer": 0, "byteOffset": time_offset, "byteLength": 12
        }));
        json["accessors"].as_array_mut().unwrap().push(json!({
            "bufferView": 4, "componentType": 5126, "count": 3, "type": "SCALAR", "min": [0.0], "max": [1.0]
        }));
        let primitive = json["meshes"][0]["primitives"][0].clone();
        json["meshes"][0]["primitives"].as_array_mut().unwrap().push(primitive);
        json["meshes"][0]["extras"] = json!({"shared": "保留"});
        json["skins"].as_array_mut().unwrap().push(json!({"joints": [2, 1]}));
        json["nodes"].as_array_mut().unwrap().push(json!({"mesh": 0, "skin": 1, "translation": [4, 0, 0]}));
        json["nodes"].as_array_mut().unwrap().push(json!({"mesh": 0, "translation": [8, 0, 0]}));
        json["nodes"].as_array_mut().unwrap().push(json!({"mesh": 0, "skin": 0, "translation": [12, 0, 0]}));
        json["scenes"][0]["nodes"].as_array_mut().unwrap().extend([json!(3), json!(4), json!(5)]);
        json["animations"] = json!([{"name": "关节动作", "samplers": [{"input": 4, "output": 0}],
            "channels": [{"sampler": 0, "target": {"node": 1, "path": "translation"}}]}]);
        let mut header = serde_json::to_vec(&json).unwrap();
        header.resize(header.len().next_multiple_of(4), b' ');
        let mut bytes = b"glTF".to_vec();
        bytes.extend(2_u32.to_le_bytes());
        bytes.extend(((28 + header.len() + binary.len()) as u32).to_le_bytes());
        bytes.extend((header.len() as u32).to_le_bytes()); bytes.extend(b"JSON"); bytes.extend(header);
        bytes.extend((binary.len() as u32).to_le_bytes()); bytes.extend(b"BIN\0"); bytes.extend(&binary);
        let row_bytes = |weight: f32| {
            let mut output = Vec::new();
            for _ in 0..3 {
                for joint in [0_u16, 1, 0, 0] { output.extend(joint.to_le_bytes()); }
                for weight in [weight, 1.0 - weight, 0.0, 0.0] { output.extend(weight.to_le_bytes()); }
            }
            output
        };
        let first = row_bytes(0.4);
        let second = row_bytes(0.7);
        let updates = [
            GlbWeightUpdate { node: 0, mesh: 0, skin: 0, primitive: 0, count: 3, bytes: &first },
            GlbWeightUpdate { node: 3, mesh: 0, skin: 1, primitive: 1, count: 3, bytes: &second },
        ];
        // 即使另一个节点共用同一 skin，关节顺序重排也只改变目标节点。
        let mut remapped = GlbStructure::from_bytes(&bytes).unwrap();
        let order = [1, 0];
        let inverse = [bevy::prelude::Mat4::IDENTITY; 2];
        let skin = [GlbSkinRemap { node: 0, mesh: 0, skin: 0, order: &order, inverse_bindposes: &inverse }];
        let cancel = AtomicBool::new(false);
        remapped.replace_skin_weights(&updates[..1], &skin, &cancel).unwrap();
        let remapped = remapped.encode().unwrap();
        let (remapped_json, _) = super::super::asset::chunks(&remapped).unwrap();
        let remapped_json: Value = serde_json::from_slice(&remapped[remapped_json]).unwrap();
        let changed_skin = remapped_json["nodes"][0]["skin"].as_u64().unwrap() as usize;
        assert_ne!(changed_skin, 0);
        assert_eq!(remapped_json["skins"][changed_skin]["joints"], json!([2, 1]));
        assert_eq!(remapped_json["skins"][0], json["skins"][0]);
        assert_eq!(remapped_json["nodes"][5], json["nodes"][5]);
        assert_eq!(remapped_json["animations"], json["animations"]);

        let mut structure = GlbStructure::from_bytes(&bytes).unwrap();
        let cancel = AtomicBool::new(true);
        assert!(structure.replace_skin_weights(&updates, &[], &cancel).is_err());
        assert_eq!(structure.encode().unwrap(), bytes, "取消不能采用部分结果");
        cancel.store(false, std::sync::atomic::Ordering::Release);
        let stale_skin = [GlbWeightUpdate { node: 3, mesh: 0, skin: 0, primitive: 1, count: 3, bytes: &second }];
        assert!(structure.replace_skin_weights(&stale_skin, &[], &cancel).is_err(), "同网格不同蒙皮不得认领迟到结果");
        assert_eq!(structure.encode().unwrap(), bytes);
        structure.replace_skin_weights(&updates, &[], &cancel).unwrap();
        let saved = structure.encode().unwrap();
        let (saved_json, saved_binary) = super::super::asset::chunks(&saved).unwrap();
        let saved_json: Value = serde_json::from_slice(&saved[saved_json]).unwrap();
        assert_eq!(saved_json["skins"], json["skins"]);
        assert_eq!(saved_json["animations"], json["animations"]);
        assert_eq!(saved_json["meshes"][0], json["meshes"][0]);
        assert_eq!(saved_json["nodes"][3]["skin"], 1);
        assert_eq!(saved_json["nodes"][4], json["nodes"][4]);
        assert_ne!(saved_json["nodes"][0]["mesh"], saved_json["nodes"][3]["mesh"]);
        assert_ne!(saved_json["nodes"][0]["mesh"], saved_json["nodes"][4]["mesh"]);
        assert_ne!(saved_json["nodes"][3]["mesh"], saved_json["nodes"][4]["mesh"]);
        assert!(saved[saved_binary].starts_with(&binary));
        let gltf = gltf::Gltf::from_slice(&saved).unwrap();
        let weights = |node: usize, primitive: usize| {
            let node = gltf.nodes().find(|candidate| candidate.index() == node).unwrap();
            let mesh = node.mesh().unwrap();
            let part = mesh.primitives().nth(primitive).unwrap();
            part.reader(|_| gltf.blob.as_deref()).read_weights(0).unwrap().into_f32().collect::<Vec<_>>()
        };
        assert_eq!(weights(0, 0)[0], [0.4, 0.6, 0.0, 0.0]);
        assert_eq!(weights(0, 1)[0], [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(weights(3, 0)[0], [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(weights(3, 1)[0], [0.7, 0.3, 0.0, 0.0]);
        assert_eq!(weights(4, 0)[0], [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(weights(4, 1)[0], [1.0, 0.0, 0.0, 0.0]);
    }
}
