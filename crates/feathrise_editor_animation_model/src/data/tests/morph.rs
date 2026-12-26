//! 两个目标共用一个动画通道，回读检验三次切线顺序及其他 GLB 数据保真。

use super::*;
use crate::data::{GlbStructure, reader::read_accessor, writer::append_accessor};

fn add_meshes(json: &mut Value, binary: &mut Vec<u8>) {
    let position = append_accessor(
        json,
        binary,
        &[0., 0., 0., 1., 0., 0., 0., 1., 0.],
        3,
        false,
    )
    .unwrap();
    let normal = append_accessor(
        json,
        binary,
        &[0., 0., 1., 0., 0., 1., 0., 0., 1.],
        3,
        false,
    )
    .unwrap();
    let delta = append_accessor(
        json,
        binary,
        &[0., 0., 0., 0., 0., 1., 0., 0., 0.],
        3,
        false,
    )
    .unwrap();
    json["accessors"][position]["min"] = json!([0, 0, 0]);
    json["accessors"][position]["max"] = json!([1, 1, 0]);
    json["accessors"][delta]["min"] = json!([0, 0, 0]);
    json["accessors"][delta]["max"] = json!([0, 0, 1]);
    let offset = binary.len();
    for index in [2_u32, 0, 1] {
        binary.extend_from_slice(&index.to_le_bytes());
    }
    let views = json["bufferViews"].as_array_mut().unwrap();
    let view = views.len();
    views.push(json!({"buffer": 0, "byteOffset": offset, "byteLength": 12, "target": 34963}));
    let accessors = json["accessors"].as_array_mut().unwrap();
    let indices = accessors.len();
    accessors
        .push(json!({"bufferView": view, "componentType": 5125, "count": 3, "type": "SCALAR"}));
    json["buffers"][0]["byteLength"] = json!(binary.len());
    let primitive = json!({"attributes": {"POSITION": position, "NORMAL": normal}, "indices": indices, "targets": [
        {"POSITION": delta}, {"POSITION": delta}
    ]});
    json["meshes"] = json!([
        {"weights": [0.25, 0.5], "extras": {"targetNames": ["眨眼", "微笑"]},
         "primitives": [&primitive, &primitive]},
        {"primitives": [primitive]}
    ]);
    json["nodes"][0]["mesh"] = json!(0);
    json["nodes"][0]["weights"] = json!([0.75, -0.25]);
    json["nodes"][1]["mesh"] = json!(0);
    json["nodes"]
        .as_array_mut()
        .unwrap()
        .push(json!({"mesh": 1}));
    json["scenes"] = json!([{"nodes": [0]}, {"nodes": [2], "name": "保留的场景"}]);
}

#[test]
fn mix_bakes_step_morph_and_material_only_outside_the_excluded_bone() {
    use crate::data::MixLayer;
    use std::sync::atomic::AtomicBool;
    let (mut json, mut binary) = fixture_parts();
    add_meshes(&mut json, &mut binary);
    let output = append_accessor(&mut json, &mut binary, &[0., 0.25, 1., 0.75], 1, false).unwrap();
    json["buffers"][0]["byteLength"] = json!(binary.len());
    json["animations"][0]["samplers"][1]["output"] = json!(output);
    let path = Path::new("mix-morph.glb");
    let mut doc = AnimationDocument::from_bytes(path, glb(&json, &binary)).unwrap();
    let mut material = Channel::transform("roughnessFactor", Vec::new());
    material.insert_key(0., vec![0.25]).unwrap();
    doc.clips[0].channels.push(material);
    let layer = MixLayer { root: Some(1), inverted: true, weight: 0.5, ..MixLayer::new(0, 2.) };
    let snapshot = doc.bake_mix(&[layer], 2., &AtomicBool::new(false)).unwrap();
    doc.insert_clip(2, &snapshot.clip, Some(&snapshot)).unwrap();
    let disk = AnimationDocument::from_bytes(path, doc.encode().unwrap()).unwrap();
    let result = &disk.clips[2];
    assert_eq!(result, snapshot.clip.as_ref());
    assert!(result.channels.iter().all(|channel| channel.node == 0));
    let track = |path: &str| result.channels.iter().find(|c| c.path == path).unwrap();
    // 端点前保持阶梯的旧值，端点整帧才切换。低于满权重时，未覆盖分量来自原始节点。
    assert_eq!(track("weights").sample(1.99), [0.375, 0.]);
    assert_eq!(track("weights").sample(2.), [0.875, 0.25]);
    assert_eq!(track("roughnessFactor").sample(1.), [0.625]);
}

#[test]
fn cubic_morph_weights_roundtrip_as_scalar_with_geometry_and_other_clips_intact() {
    let (mut json, mut binary) = fixture_parts();
    add_meshes(&mut json, &mut binary);
    // 每个时间点依次是两项切入、两项值、两项切出。
    let values = [0., 0., 0., 0.25, 0.5, -0.5, 0., 0., 1., 0.75, 0., 0.];
    let output = append_accessor(&mut json, &mut binary, &values, 1, false).unwrap();
    json["buffers"][0]["byteLength"] = json!(binary.len());
    json["animations"][0]["samplers"][1] =
        json!({"input": 0, "output": output, "interpolation": "CUBICSPLINE"});
    let path = Path::new("morph.glb");
    let mut document = AnimationDocument::from_bytes(path, glb(&json, &binary)).unwrap();
    assert!(document.warnings.is_empty());
    assert_eq!(document.morph_weights(0).unwrap(), [0.75, -0.25]);
    assert_eq!(document.morph_weights(1).unwrap(), [0.25, 0.5]);
    assert_eq!(document.morph_weights(2).unwrap(), [0.0, 0.0]);
    assert_eq!(document.morph_target_names(0).unwrap(), ["眨眼", "微笑"]);
    assert_eq!(
        document.morph_target_names(2).unwrap(),
        ["形态键 1", "形态键 2"]
    );
    assert!(document.create_morph_track(&document.clips[0], 0).is_err());
    let mut appended = document.create_morph_track(&document.clips[1], 1).unwrap();
    assert_eq!(appended.keys[0].value, [0.25, 0.5]);
    appended.insert_key(2.0, vec![0.75, 1.0]).unwrap();
    assert_eq!(appended.sample(1.0), [0.5, 0.75]);
    appended.set_interpolation("STEP").unwrap();
    assert_eq!(appended.sample(1.0), [0.25, 0.5]);

    let morph = &mut document.clips[0].channels[2];
    assert_eq!(morph.path, "weights");
    assert_eq!(morph.dimensions(), 2);
    assert_eq!(morph.sample(1.0), [0.625, 0.375]);
    morph.insert_key(1.0, vec![0.3, 0.4]).unwrap();
    assert!(morph.insert_key(1.2, vec![0.5]).is_err());
    let edited = morph.clone();
    let reloaded = AnimationDocument::from_bytes(path, document.encode().unwrap()).unwrap();
    assert_eq!(reloaded.clips[0].channels[2], edited);
    let json_out = &reloaded.source.json;
    let sampler = json_out["animations"][0]["channels"][2]["sampler"]
        .as_u64()
        .unwrap() as usize;
    let output = json_out["animations"][0]["samplers"][sampler]["output"]
        .as_u64()
        .unwrap() as usize;
    assert_eq!(json_out["accessors"][output]["type"], "SCALAR");
    assert_eq!(json_out["accessors"][output]["count"], 18); // 三帧 × 三个向量 × 两个目标。
    for key in ["meshes", "nodes", "scenes", "extras"] {
        assert_eq!(json_out[key], json[key]);
    }
    assert_eq!(json_out["animations"][1], json["animations"][1]);
    assert!(reloaded.source.buffers[0].starts_with(&binary));
    assert_eq!(reloaded.source.chunks[2].bytes.as_ref(), [9, 8, 7, 6]);

    document.clips[1].channels.push(appended.clone());
    let reloaded = AnimationDocument::from_bytes(path, document.encode().unwrap()).unwrap();
    assert_eq!(reloaded.clips[1].channels[1], appended);
}

#[test]
fn invalid_defaults_and_sparse_morph_weights_keep_original_track_read_only() {
    let (mut json, mut binary) = fixture_parts();
    add_meshes(&mut json, &mut binary);
    json["nodes"][0]["weights"] = json!([1.0]);
    json["meshes"][1]["weights"] = json!([0.0, 1.0e50_f64]);
    let path = Path::new("morph.glb");
    let bytes = glb(&json, &binary);
    let document = AnimationDocument::from_bytes(path, bytes.clone()).unwrap();
    assert!(document.morph_weights(0).is_none());
    assert!(document.morph_weights(2).is_none());
    assert_eq!(document.morph_weights(1).unwrap(), [0.25, 0.5]);
    assert_eq!(document.encode().unwrap(), bytes);

    json["nodes"][0]["weights"] = json!([0.25, 0.5]);
    json["accessors"][2]["sparse"] = json!({"count": 1});
    let bytes = glb(&json, &binary);
    let document = AnimationDocument::from_bytes(path, bytes.clone()).unwrap();
    assert_eq!(document.morph_weights(0).unwrap(), [0.25, 0.5]);
    assert_eq!(document.clips[0].channels.len(), 2);
    assert!(
        document
            .warnings
            .iter()
            .any(|warning| warning.contains("sparse"))
    );
    assert!(document.create_morph_track(&document.clips[0], 0).is_err());
    assert_eq!(document.encode().unwrap(), bytes);
}

#[test]
fn new_mesh_target_expands_shared_weights_without_changing_old_curves() {
    let linear = [0., 0.25, 1., 0.75];
    let cubic = [0., 0., 0., 0.25, 0.5, -0.5, 0., 0., 1., 0.75, 0., 0.];
    for (interpolation, values) in [
        ("LINEAR", linear.as_slice()),
        ("STEP", linear.as_slice()),
        ("CUBICSPLINE", cubic.as_slice()),
    ] {
        let (mut json, mut binary) = fixture_parts();
        add_meshes(&mut json, &mut binary);
        let output = append_accessor(&mut json, &mut binary, values, 1, false).unwrap();
        json["buffers"][0]["byteLength"] = json!(binary.len());
        json["animations"][0]["samplers"][1] =
            json!({"input": 0, "output": output, "interpolation": interpolation});
        // 两个节点复用该网格，其中另一个网格沿用同一旧采样器。
        for node in [1, 2] {
            json["animations"][0]["channels"]
                .as_array_mut()
                .unwrap()
                .push(json!({"sampler": 1, "target": {"node": node, "path": "weights"}}));
        }
        let path = Path::new("morph.glb");
        let bytes = glb(&json, &binary);
        let before = AnimationDocument::from_bytes(path, bytes.clone()).unwrap();
        let mut structure = GlbStructure::from_bytes(&bytes).unwrap();
        assert_eq!(structure.primitive_geometry(0, 0).unwrap().1, [2, 0, 1]);
        assert!(
            structure
                .append_triangle_position_morph(0, 0, 0, 8, bevy::math::Vec3::Z)
                .is_err()
        );
        assert_eq!(structure.encode().unwrap(), bytes);
        assert_eq!(
            structure
                .append_triangle_position_morph(0, 0, 0, 0b101, bevy::math::Vec3::Z)
                .unwrap(),
            2
        );
        let after = AnimationDocument::from_bytes(path, structure.encode().unwrap()).unwrap();
        assert_eq!(after.morph_weights(0).unwrap(), [0.75, -0.25, 0.0]);
        assert_eq!(after.morph_weights(1).unwrap(), [0.25, 0.5, 0.0]);
        assert_eq!(
            after.morph_target_names(0).unwrap(),
            ["眨眼", "微笑", "形态键 3"]
        );
        assert_eq!(after.morph_weights(2), before.morph_weights(2));
        for index in [2, 3] {
            let old_channel = &before.clips[0].channels[index];
            let new_channel = &after.clips[0].channels[index];
            assert_eq!(
                new_channel.sample(1.0),
                [old_channel.sample(1.0), vec![0.0]].concat()
            );
            for (old, new) in old_channel.keys.iter().zip(&new_channel.keys) {
                assert_eq!(new.value, [old.value.clone(), vec![0.0]].concat());
                if interpolation == "CUBICSPLINE" {
                    assert_eq!(new.in_tangent, [old.in_tangent.clone(), vec![0.0]].concat());
                    assert_eq!(
                        new.out_tangent,
                        [old.out_tangent.clone(), vec![0.0]].concat()
                    );
                }
            }
        }
        assert_eq!(after.clips[0].channels[4], before.clips[0].channels[4]);
        assert_eq!(after.source.json["scenes"], json["scenes"]);
        assert_eq!(
            after.source.json["animations"][0]["channels"][4],
            json["animations"][0]["channels"][4]
        );
        assert_eq!(
            after.source.json["animations"][0]["samplers"][1],
            json["animations"][0]["samplers"][1]
        );
        assert_eq!(after.source.json["animations"][1], json["animations"][1]);
        assert_eq!(after.source.json["meshes"][1], json["meshes"][1]);
        assert!(after.source.buffers[0].starts_with(&binary));
        for (primitive, expected) in [(0, [0., 0., 0., 0., 0., 1., 0., 0., 1.]), (1, [0.; 9])] {
            let target = &after.source.json["meshes"][0]["primitives"][primitive]["targets"];
            assert_eq!(
                target[0],
                json["meshes"][0]["primitives"][primitive]["targets"][0]
            );
            let position = target[2]["POSITION"].as_u64().unwrap() as usize;
            assert_eq!(
                read_accessor(&after.source.json, &after.source.buffers, position, 3).unwrap(),
                expected
            );
        }
    }
}

#[test]
fn mesh_morph_needs_normals_on_every_indexed_triangle_primitive() {
    let (mut json, mut binary) = fixture_parts();
    add_meshes(&mut json, &mut binary);
    let output = append_accessor(&mut json, &mut binary, &[0., 0.25, 1., 0.75], 1, false).unwrap();
    json["animations"][0]["samplers"][1]["output"] = json!(output);
    json["buffers"][0]["byteLength"] = json!(binary.len());
    for primitive in [0, 1] {
        let mut fixture = json.clone();
        let item = &mut fixture["meshes"][0]["primitives"][primitive];
        item["attributes"].as_object_mut().unwrap().remove("NORMAL");
        let bytes = glb(&fixture, &binary);
        let mut structure = GlbStructure::from_bytes(&bytes).unwrap();
        let error = structure
            .append_triangle_position_morph(0, 0, 0, 0b001, bevy::math::Vec3::Z)
            .unwrap_err();
        assert!(error.contains(&format!("图元 {primitive} 缺少顶点法线")));
        assert_eq!(structure.encode().unwrap(), bytes);

        // 没有索引时，Bevy 仍按源顶点顺序生成平直法线。
        fixture["meshes"][0]["primitives"][primitive]
            .as_object_mut()
            .unwrap()
            .remove("indices");
        let mut structure = GlbStructure::from_bytes(&glb(&fixture, &binary)).unwrap();
        structure
            .append_triangle_position_morph(0, 0, 0, 0b001, bevy::math::Vec3::Z)
            .unwrap();
    }
}

#[test]
fn mesh_morph_failure_preserves_assets_with_uneditable_existing_weight_accessors() {
    let (mut json, mut binary) = fixture_parts();
    add_meshes(&mut json, &mut binary);
    let output = append_accessor(&mut json, &mut binary, &[0., 0.25, 1., 0.75], 1, false).unwrap();
    json["buffers"][0]["byteLength"] = json!(binary.len());
    json["animations"][0]["samplers"][1]["output"] = json!(output);
    for (property, value) in [
        ("sparse", json!({"count": 1})),
        ("extensions", json!({"EXT_custom": {"retain": true}})),
    ] {
        let mut fixture = json.clone();
        fixture["accessors"][output][property] = value;
        let bytes = glb(&fixture, &binary);
        let mut structure = GlbStructure::from_bytes(&bytes).unwrap();
        assert!(
            structure
                .append_position_morph(0, 0, &[1], bevy::math::Vec3::Z)
                .is_err()
        );
        assert_eq!(structure.encode().unwrap(), bytes);
    }
}

#[test]
fn structure_draft_widens_editor_morph_keys_and_keeps_latent_tangents() {
    let (mut json, mut binary) = fixture_parts();
    add_meshes(&mut json, &mut binary);
    let cubic = [0., 0., 0., 0.25, 0.5, -0.5, 0., 0., 1., 0.75, 0., 0.];
    let output = append_accessor(&mut json, &mut binary, &cubic, 1, false).unwrap();
    json["buffers"][0]["byteLength"] = json!(binary.len());
    json["animations"][0]["samplers"][1] = json!({"input": 0, "output": output, "interpolation": "CUBICSPLINE"});
    let path = Path::new("morph.glb");
    let mut source = AnimationDocument::from_bytes(path, glb(&json, &binary)).unwrap();
    source.clips[0].channels[2].set_interpolation("LINEAR").unwrap();
    let mut draft = source.edit_structure(|structure| {
        structure.append_triangle_position_morph(0, 0, 0, 0b001, bevy::math::Vec3::Z).map(drop)
    }).unwrap();
    let channel = &mut draft.clips[0].channels[2];
    assert_eq!(channel.dimensions(), 3);
    assert_eq!(channel.keys[0].value, [0.0, 0.25, 0.0]);
    channel.set_interpolation("CUBICSPLINE").unwrap();
    assert_eq!(channel.keys[0].out_tangent, [0.5, -0.5, 0.0]);
    let encoded = AnimationDocument::from_bytes(path, draft.encode().unwrap()).unwrap();
    assert_eq!(encoded.clips[0].channels[2], draft.clips[0].channels[2]);
}
