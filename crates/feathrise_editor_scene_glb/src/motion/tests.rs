//! 普通场景网格的材质轨道与标准变换、原始 PBR 数据在同一份 GLB 中往返。

use super::*;
use feathrise_editor_scene_model::motion::keys::{Channel, supports_material};
use feathrise_scene_content::{SceneMotionAsset, ScenePlacementAssetTarget};
use feathrise_scene_glb::read_scene_placements;

const PATH: &str = "scenes/fixture/scene.glb";

fn modify(bytes: &[u8], edit: impl FnOnce(&mut Value)) -> Vec<u8> {
    let (raw, tail) = split_json(bytes).unwrap();
    let mut document: Value = serde_json::from_slice(raw).unwrap();
    edit(&mut document);
    let mut rewritten = Vec::new();
    feathrise_editor_assets::glb_metadata::write_json_prefix(&mut rewritten, &document, tail.len() as u64).unwrap();
    rewritten.extend_from_slice(tail);
    rewritten
}

fn mixed() -> Vec<u8> {
    modify(&fixture(1, false, "cube"), |doc| {
        doc["scenes"].as_array_mut().unwrap().push(json!({"name":"作者场景","nodes":[2]}));
        doc["nodes"].as_array_mut().unwrap().extend([
            json!({"name":"其他场景的物体"}), json!({"name":"已脱离的父节点","children":[4]}),
            json!({"name":"已脱离的子节点"}),
        ]);
        let clip = &mut doc["animations"][0];
        clip["samplers"][0]["extras"] = json!({"vendor":"原平移通道"});
        clip["channels"][0]["target"]["extras"] = json!({"precision":"fine"});
        let sampler = json!({"input":1,"output":2,"extras":{"vendor":true}});
        clip["samplers"].as_array_mut().unwrap().push(sampler.clone());
        clip["channels"].as_array_mut().unwrap().extend([
            json!({"sampler":1,"target":{"node":2,"path":"translation"},"extras":{"vendor":"留存"}}),
            json!({"sampler":0,"target":{"node":4,"path":"translation"}}),
        ]);
        doc["animations"].as_array_mut().unwrap().push(json!({
            "name":"只读动作","extras":{(OWNER):true,(CLIP_ID):"external"},
            "channels":[{"sampler":0,"target":{"node":2,"path":"translation"}}],"samplers":[sampler]
        }));
    })
}

#[test]
fn mixed_motion_preserves_inactive_and_archived_targets_across_saves() {
    let path = Path::new(PATH);
    let mut bytes = mixed();
    let json = |bytes: &[u8]| serde_json::from_slice::<Value>(split_json(bytes).unwrap().0).unwrap();
    let original = json(&bytes);
    let placements = read_scene_placements(&bytes, PATH).unwrap();
    for position in [4., 8.] {
        let mut motion = SceneMotionDocument::from_glb(path, bytes.clone(), &placements).unwrap();
        assert_eq!(motion.clip_count(), 1);
        let (_, old) = motion.track_snapshot().unwrap();
        let mut tracks = old.clone();
        Arc::make_mut(&mut Arc::make_mut(&mut tracks)[0]).position[0].value[0] = position;
        motion.replace_tracks("play", &old, &tracks, None).unwrap();
        (bytes, _) = motion.encode_glb(path, bytes, &placements, false).unwrap();
        let saved = json(&bytes);
        assert_eq!(saved["scene"], original["scene"]);
        assert_eq!(saved["nodes"], original["nodes"]);
        assert_eq!(&saved["scenes"].as_array().unwrap()[..2], original["scenes"].as_array().unwrap());
        assert_eq!(saved["scenes"].as_array().unwrap().len(), 3);
        assert_eq!(saved["scenes"][2]["nodes"], json!([3]));
        assert_eq!(saved["animations"][1], original["animations"][1]);
        let clip = &saved["animations"][0];
        assert_eq!(clip["samplers"].as_array().unwrap().len(), 3);
        assert_eq!(&clip["samplers"].as_array().unwrap()[..2], original["animations"][0]["samplers"].as_array().unwrap());
        assert_eq!(clip["channels"][0]["target"], original["animations"][0]["channels"][0]["target"]);
        assert_eq!(clip["samplers"][2]["extras"], original["animations"][0]["samplers"][0]["extras"]);
        assert_eq!(&clip["channels"].as_array().unwrap()[1..],
            &original["animations"][0]["channels"].as_array().unwrap()[1..]);
        feathrise_scene_glb::references::validate_glb_references(&bytes).unwrap();
        let reopened = SceneMotionDocument::from_glb(path, bytes.clone(), &placements).unwrap();
        assert_eq!(reopened.get("cube").unwrap().position[0].value[0], position);
    }
}

#[test]
fn missing_replaced_or_mixed_read_only_tracks_block_scene_motion_save() {
    let path = Path::new(PATH);
    let bytes = mixed();
    let placements = read_scene_placements(&bytes, PATH).unwrap();
    let mut motion = SceneMotionDocument::from_glb(path, bytes.clone(), &placements).unwrap();
    let missing = modify(&bytes, |doc| { doc["animations"][0]["channels"].as_array_mut().unwrap().pop(); });
    assert!(motion.encode_glb(path, missing, &placements, false).is_err_and(|e| e.contains("play")));
    let missing = modify(&bytes, |doc| { doc["scenes"][0]["nodes"] = json!([0]); });
    assert!(motion.encode_glb(path, missing, &placements, true).is_err_and(|e| e.contains("cube")));
    motion.remove("play").unwrap();
    assert!(motion.encode_glb(path, bytes, &placements, false).is_err_and(|e| e.contains("只读轨道")));
}

fn fixture(count: usize, draft: bool, target: &str) -> Vec<u8> {
    let binary: Vec<_> = [0.0, 0., 0., 1., 0., 0., 0., 1., 0., 1.0, 0., 0., 0.]
        .into_iter().flat_map(f32::to_le_bytes).collect();
    let keys = json!({(target):{
        "color":[{"time":1.6666666269302368,"value":[1.0,0.21960784494876862,0.0]}],
        "roughness":[{"time":1.6666666269302368,"value":[1.0,0.0,0.0]}],
    }});
    let mut json = json!({
        "asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0,1]}],
        "nodes":[{"extras":{"feathrise_scene_id":"fixture",
            "feathrise_scene_version":feathrise_scene_content::SCENE_SCHEMA_VERSION,
            "feathrise_scene_animation":true}},
            {"name":"立方体.001","mesh":0,"extras":{"feathrise_id":"cube"}}],
        "meshes":[{"primitives":vec![json!({"attributes":{"POSITION":0},"material":0}); count]}],
        "materials":[{"pbrMetallicRoughness":{"baseColorFactor":[0.2,0.3,0.4,0.5],"roughnessFactor":0.65}}],
        "buffers":[{"byteLength":binary.len()}],
        "bufferViews":[{"buffer":0,"byteLength":36},{"buffer":0,"byteOffset":36,"byteLength":4},
            {"buffer":0,"byteOffset":40,"byteLength":12}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]},
            {"bufferView":1,"componentType":5126,"count":1,"type":"SCALAR","min":[1],"max":[1]},
            {"bufferView":2,"componentType":5126,"count":1,"type":"VEC3"}],
    });
    if draft {
        json["nodes"][0]["extras"][SCENE_ANIMATION_DRAFT_EXTRA] = json!({
            "id":"play","name":"材质","duration_seconds":2.0,"playback":"once","auto_play":false,(MATERIALS):keys,
        });
    } else {
        json["animations"] = json!([{
            "name":"材质","extras":{(OWNER):true,(CLIP_ID):"play",(DURATION):2.0,(MATERIALS):keys},
            "channels":[{"sampler":0,"target":{"node":1,"path":"translation"}}],
            "samplers":[{"input":1,"output":2}],
        }]);
    }
    let mut bytes = Vec::new();
    feathrise_editor_assets::glb_metadata::write_json_prefix(&mut bytes, &json, (8 + binary.len()) as u64).unwrap();
    bytes.extend((binary.len() as u32).to_le_bytes());
    bytes.extend(b"BIN\0");
    bytes.extend(binary);
    bytes
}

#[test]
fn direct_material_tracks_survive_reopen_and_sdk_sampling() {
    let path = Path::new(PATH);
    for (count, draft) in [(1, true), (6, false), (6, true)] {
        let bytes = fixture(count, draft, "cube");
        let json = |bytes: &[u8]| serde_json::from_slice::<Value>(split_json(bytes).unwrap().0).unwrap();
        let source = json(&bytes);
        let placements = read_scene_placements(&bytes, PATH).unwrap();
        let record = &placements.placements[0];
        assert!(supports_material(record));
        assert!(Channel::MaterialRoughness.supported_by(record));
        let document = SceneMotionDocument::from_glb(path, bytes.clone(), &placements).unwrap();
        let track = document.get("cube").unwrap();
        assert!(track.supports_material && !track.material.is_empty());
        assert_eq!(track.material.color.len(), 1);
        assert_eq!(track.material.roughness.len(), 1);
        assert_eq!(track.has_transform_keys(), !draft);
        let (saved, receipt) = document.encode_glb(path, bytes, &placements, false).unwrap();
        let after = json(&saved);
        assert_eq!(source["materials"], after["materials"]);
        assert_eq!(source["meshes"], after["meshes"]);
        assert_eq!(&receipt.get("cube").unwrap().material, &track.material);
        let glb = bevy::gltf::gltf::Gltf::from_slice(&saved).unwrap();
        let sdk = SceneMotionAsset::from_standard_glb(&glb, Default::default());
        let runtime = &sdk.clips.placement("cube").unwrap()[0].track;
        assert!(runtime.has_material());
        assert_eq!(runtime.sample_material(1.0), track.material.sample(1.0));
        let reopened = SceneMotionDocument::from_glb(path, saved, &placements).unwrap();
        assert_eq!(reopened.get("cube").unwrap().material, track.material);
    }
}

#[test]
fn stale_or_incompatible_material_target_blocks_read_and_save() {
    let path = Path::new(PATH);
    for draft in [false, true] {
        let bytes = fixture(6, draft, "missing");
        let mut placements = read_scene_placements(&bytes, PATH).unwrap();
        assert!(SceneMotionDocument::from_glb(path, bytes, &placements).is_err_and(|e| e.contains("missing")));
        let bytes = fixture(6, draft, "cube");
        let document = SceneMotionDocument::from_glb(path, bytes.clone(), &placements).unwrap();
        placements.placements[0].asset_target = ScenePlacementAssetTarget::Scene0;
        assert!(!supports_material(&placements.placements[0]));
        assert!(document.encode_glb(path, bytes.clone(), &placements, true).is_err_and(|e| e.contains("cube")));
        assert!(SceneMotionDocument::from_glb(path, bytes, &placements).is_err_and(|e| e.contains("cube")));
    }
}
