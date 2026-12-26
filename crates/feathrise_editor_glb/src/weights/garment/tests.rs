//! 跨文件服装沿用真实 GLB 解码、权重操作、结构历史和保存格式。
use super::*;
use crate::weights::{asset::{chunks, decode}, file::tests::fixture};
use bevy::prelude::Vec3;
use feathrise_editor_animation_model::data::AnimationDocument;
use feathrise_editor_glb_model::weights::{EditRequest, ExternalTransfer, Operation, WeightDocument};
use serde_json::{Value, json};
use std::sync::Arc;

fn model(change: impl FnOnce(&mut Value, &mut Vec<u8>)) -> Vec<u8> {
    let input = fixture(false, false);
    let (header, data) = chunks(&input).unwrap();
    let mut json: Value = serde_json::from_slice(&input[header]).unwrap();
    let mut bin = input[data].to_vec();
    change(&mut json, &mut bin);
    json["buffers"][0]["byteLength"] = json!(bin.len());
    let mut header = serde_json::to_vec(&json).unwrap();
    header.resize(header.len().next_multiple_of(4), b' ');
    bin.resize(bin.len().next_multiple_of(4), 0);
    let mut bytes = b"glTF".to_vec();
    bytes.extend(2u32.to_le_bytes());
    bytes.extend(((28 + header.len() + bin.len()) as u32).to_le_bytes());
    bytes.extend((header.len() as u32).to_le_bytes());
    bytes.extend(b"JSON"); bytes.extend(header);
    bytes.extend((bin.len() as u32).to_le_bytes());
    bytes.extend(b"BIN\0"); bytes.extend(bin);
    bytes
}

fn shirt() -> Vec<u8> {
    model(|json, bin| {
        json.as_object_mut().unwrap().remove("skins");
        json["nodes"] = json!([{"name":"衬衣","mesh":0,"weights":[0.25]},{"translation":[0.25,0.0,0.0],"children":[0]}]);
        json["scenes"][0]["nodes"] = json!([1]);
        json["images"] = json!([{"uri":"data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="}]);
        json["textures"] = json!([{"source":0}]);
        json["materials"] = json!([{"name":"绣花","pbrMetallicRoughness":{"baseColorTexture":{"index":0}}}]);
        let uv = bin.len();
        for value in [0f32,0.,1.,0.,0.,1.] { bin.extend(value.to_le_bytes()); }
        json["bufferViews"].as_array_mut().unwrap().push(json!({"buffer":0,"byteOffset":uv,"byteLength":24}));
        json["accessors"].as_array_mut().unwrap().push(json!({"bufferView":4,"componentType":5126,"count":3,"type":"VEC2"}));
        let piece = json!({"attributes":{"POSITION":0,"TEXCOORD_0":4},"indices":1,"material":0,"targets":[{"POSITION":0}]});
        json["meshes"][0]["primitives"] = json!([piece,piece]);
    })
}

fn open(bytes: &[u8]) -> Arc<Document> {
    decode(Arc::new(GlbStructure::from_bytes(bytes).unwrap()), &AtomicBool::new(false)).unwrap()
}

fn from_body(source: &[u8], target: &[u8], strength: f32) -> Operation {
    let body = open(source);
    let weights = body.surface(0).original.clone();
    let external = ExternalTransfer {
        body,
        source: Arc::new(AnimationDocument::from_glb_bytes(Path::new("身体.glb"), source.to_vec()).unwrap()),
        target: Arc::new(AnimationDocument::from_glb_bytes(Path::new("衣物.glb"), target.to_vec()).unwrap()),
    };
    Operation::Transfer { source: 0, weights, external: Some(external), locks: Arc::new(vec![false; 2]),
        selection_only: true, strength }
}

#[test]
fn copy_unbound_mesh_binds_to_existing_joints_and_round_trips_all_parts() {
    let cancel = AtomicBool::new(false);
    let body = model(|_, bin| {
        // 第二个顶点只受第二根骨影响，便于识别是否真的采样了静置表面。
        bin[84..88].copy_from_slice(&0f32.to_le_bytes());
        bin[88..92].copy_from_slice(&1f32.to_le_bytes());
    });
    let body_mesh = open(&body);
    let before = AnimationDocument::from_glb_bytes(Path::new("角色.glb"), body.clone()).unwrap();
    let garment = GlbStructure::from_bytes(&shirt()).unwrap();
    let unchanged = garment.encode().unwrap();
    let after = before.edit_structure(|draft| body_mesh.bind_garment(0, draft, &garment, 0, Path::new("."), &cancel)).unwrap();
    // 装配文件仍是一份完整 GLB。两个服装图元共享节点属性和角色原关节。
    let marker = feathrise_editor_animation_model::data::Garment {
        hide: vec!["Body".into()], tint: Some([1., 0.5, 0.25, 1.])
    };
    let marked = after.edit_structure(|draft| draft.set_garment(3, Some(marker.clone())).map(drop)).unwrap();
    let encoded = marked.encode().unwrap();
    let result = open(&encoded);
    assert_eq!(result.surfaces.len(), 3);
    assert_eq!(result.structure.garment(3).unwrap(), Some(marker));
    assert_eq!(result.structure.garment(result.surfaces[0].info.node).unwrap(), None);
    assert_eq!(result.structure.json()["nodes"].as_array().unwrap().len(), after.nodes.len());
    assert_eq!(result.structure.json()["skins"], after.source_structure().json()["skins"]);
    let json = result.structure.json();
    assert_eq!(json["nodes"][3]["name"], "衬衣");
    assert_eq!(json["nodes"][3]["weights"], json!([0.25]));
    assert_eq!(json["skins"][1]["joints"], json["skins"][0]["joints"]);
    assert_eq!(json["materials"][0]["name"], "绣花");
    assert_eq!(json["textures"][0]["source"], 0);
    assert_eq!(json["images"][0], garment.json()["images"][0]);
    for part in &result.surfaces[1..] {
        let attributes = &json["meshes"][part.info.mesh]["primitives"][part.info.primitive];
        assert_eq!(attributes["material"], 0);
        assert!(attributes["attributes"]["TEXCOORD_0"].is_number());
        assert_eq!(part.info.original[0].weight(1), 0.25);
        assert_eq!(part.points.positions[0], Vec3::X * 0.25);
        assert_eq!(part.points.positions[1], Vec3::X * 1.5);
        assert!(part.has_position_morph());
    }
    assert_eq!(before.disk_bytes().as_ref(), body);
    assert_eq!(garment.encode().unwrap(), unchanged);
}

#[test]
fn existing_skin_rebinds_without_duplicating_a_matching_skeleton_or_changing_on_failure() {
    let bytes = fixture(false, false);
    let doc = open(&bytes);
    let mut target = doc.structure.as_ref().clone();
    let before = target.encode().unwrap();
    let bind = |target: &mut GlbStructure, cancel| doc.bind_garment(0, target, &doc.structure, 0, Path::new("."), &AtomicBool::new(cancel));
    assert!(bind(&mut target, true).is_err());
    assert_eq!(target.encode().unwrap(), before);
    bind(&mut target, false).unwrap();
    assert_eq!(target.json()["skins"].as_array().unwrap().len(), 1);
    assert_eq!(target.json()["nodes"][3]["skin"], 0);
    assert_eq!(open(&target.encode().unwrap()).surfaces.len(), 2);
}

#[test]
fn rejects_deformed_garment_and_incompatible_mesh_without_mutating_target() {
    let doc = open(&fixture(false, false));
    let mut target = doc.structure.as_ref().clone();
    let before = target.encode().unwrap();
    for bytes in [
        model(|json, _| json["nodes"][1]["translation"] = json!([0.25, 0.0, 0.0])),
        model(|json, _| json["meshes"][0]["primitives"][0]["mode"] = json!(5)),
    ] {
        let source = GlbStructure::from_bytes(&bytes).unwrap();
        assert!(doc.bind_garment(0, &mut target, &source, 0, Path::new("."), &AtomicBool::new(false)).is_err());
        assert_eq!(target.encode().unwrap(), before);
    }
}

#[test]
fn external_transfer_rejects_missing_or_ambiguous_joint_names_even_for_matching_node_numbers() {
    let target = fixture(false, false);
    let doc = open(&target);
    for bytes in [
        model(|json, _| { json["nodes"][1].as_object_mut().unwrap().remove("name"); }),
        model(|json, _| {
            json["nodes"][1]["name"] = json!("Arm.L");
            json["nodes"][2]["name"] = json!("mixamorig:LeftArm");
        }),
    ] {
        let operation = EditRequest { surface:0, before:doc.surface(0).original.clone(), operation:from_body(&bytes, &target, 1.),
            selection:Arc::from([0]), joint:0, heat_peers:Vec::new() };
        let error = doc.prepare(operation, &AtomicBool::new(false)).err().unwrap();
        assert!(error.contains("关节") || error.contains("骨骼"), "{error}");
    }
}

#[test]
fn transfer_uses_saved_animation_joint_profile_even_when_names_do_not_match() {
    let source = model(|j, _| {
        j["nodes"][1]["name"] = json!("mixamorig:LeftArm");
        j["nodes"][2]["name"] = json!("mixamorig:RightArm");
    });
    let key = AnimationDocument::from_glb_bytes(Path::new("身体.glb"), source.clone()).unwrap().humanoid_key(&[1, 2]);
    let target = AnimationDocument::from_glb_bytes(Path::new("衣物.glb"), fixture(false, false).as_ref().clone()).unwrap();
    let profile = feathrise_editor_animation_model::retarget::JointProfile::from([
        ("LeftArm".into(), ["mixamorig:LeftArm".into(), "right".into()]),
        ("RightArm".into(), ["mixamorig:RightArm".into(), "left".into()]),
    ]);
    let saved = target.edit_structure(|s| s.set_humanoid_profile(&key, &profile).map(|_| ())).unwrap().encode().unwrap();
    let doc = open(&saved);
    let request = EditRequest { surface: 0, before: doc.surface(0).original.clone(), operation: from_body(&source, &saved, 1.),
        selection: Arc::from([1]), joint: 0, heat_peers: Vec::new() };
    let applied = doc.prepare(request, &AtomicBool::new(false)).unwrap();
    assert_eq!(applied.weights[1].weight(1), 1.);
    assert_eq!(applied.weights[2].weight(1), 0.);
}

#[test]
fn across_files_maps_names_and_blends_only_selection_then_inspects_and_cleans() {
    let source = model(|j,_| {
        j["nodes"][1]["name"] = json!("mixamorig:LeftArm");
        j["nodes"][2]["name"] = json!("mixamorig:RightArm");
    });
    let target = model(|j,_| {
        j["nodes"][1]["name"] = json!("Arm.R");
        j["nodes"][2]["name"] = json!("Arm.L");
    });
    let doc = open(&target);
    let request = |before, operation| EditRequest { surface:0, before, operation,
        selection: Arc::from([1]), joint:0, heat_peers:Vec::new() };
    let original = doc.surface(0).original.clone();
    let locks = Arc::new(vec![false;2]);
    let cancel = AtomicBool::new(false);
    let no_change = doc.prepare(request(original.clone(), from_body(&source, &target, 0.)), &cancel).unwrap();
    assert!(Arc::ptr_eq(&no_change.weights, &original));
    let transfer = from_body(&source, &target, 0.2);
    let part = doc.prepare(request(original.clone(), transfer), &cancel).unwrap();
    assert_eq!(part.changed, 1);
    assert_eq!(part.weights[1].weight(1), 0.2);
    assert_eq!(part.weights[0], original[0]);
    assert_eq!(part.weights[2], original[2]);
    let clean = |inspect: bool| Operation::Clean { threshold:0.25, locks:locks.clone(), selection_only:!inspect, inspect };
    let inspection = doc.prepare(request(part.weights.clone(), clean(true)), &cancel).unwrap();
    assert_eq!(inspection.selection.as_ref(), &[1]);
    assert!(Arc::ptr_eq(&part.weights, &inspection.weights));
    let cleaned = doc.prepare(request(part.weights, clean(false)), &cancel).unwrap();
    assert_eq!(cleaned.changed, 1);
    assert_eq!(cleaned.weights[1].weight(0), 1.);
    assert_eq!(cleaned.weights[2], original[2]);
    let expected = cleaned.weights.clone();
    let saved = doc.encode_bytes(&[cleaned.weights], &cancel).unwrap();
    let reopened = open(&saved);
    assert_eq!(reopened.surface(0).original.as_ref(), expected.as_ref());
}

#[test]
fn bind_in_selected_scene_keeps_the_other_scene_unchanged_after_reopen() {
    use crate::weights::asset::decode_scene;
    let cancel = AtomicBool::new(false);
    let bytes = model(|json, _| {
        json["nodes"].as_array_mut().unwrap().push(json!({"name":"其他场景"}));
        json["scenes"] = json!([{"nodes":[3]}, {"nodes":[0,1,2]}]);
    });
    let mut target = GlbStructure::from_bytes(&bytes).unwrap();
    let body = decode_scene(Arc::new(target.clone()), 1, &cancel).unwrap();
    let garment = GlbStructure::from_bytes(&shirt()).unwrap();
    body.bind_garment(0, &mut target, &garment, 0, Path::new("."), &cancel).unwrap();
    let saved = GlbStructure::from_bytes(&target.encode().unwrap()).unwrap();
    assert_eq!(saved.json()["scenes"][0]["nodes"], json!([3]));
    assert_eq!(saved.json()["scenes"][1]["nodes"], json!([0,1,2,4]));
    assert_eq!(decode_scene(Arc::new(saved), 1, &cancel).unwrap().surfaces.len(), 3);
}
