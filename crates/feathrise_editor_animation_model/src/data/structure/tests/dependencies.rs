//! 确认依赖检查、所选另存、整批子树和单资源追加使用同一份可重排引用。

use super::*;
use crate::data::{ContentItem, ContentKind, tests::TemporaryDirectory};
use std::sync::atomic::AtomicBool;

fn model() -> GlbStructure {
    let mut glb = animated_mesh();
    glb.chunks.retain(|chunk| chunk.kind != UNKNOWN_CHUNK);
    glb
}

#[test]
fn whole_file_reports_root_reference_required_extension_and_exact_private_chunk() {
    let mut glb = animated_mesh();
    glb.json["scene"] = json!(99);
    glb.json["extensions"] = json!({"VENDOR_palette":{"material":0}});
    glb.json["extensionsRequired"] = json!(["KHR_texture_transform", "VENDOR_unreadable"]);
    let before = glb.encode().unwrap();
    let private = glb.chunks.iter().position(|c| c.kind == UNKNOWN_CHUNK).unwrap();
    let report = glb.resource_dependencies_in(None, &AtomicBool::new(false)).unwrap();
    for (kind, index, field) in [("chunks", 0, "/scene → scenes[99]"), ("extensionsRequired", 1, "VENDOR_unreadable"),
        ("chunks", 0, "/extensions/VENDOR_palette"),
        ("chunks", private, "0x0AB123CD")] {
        assert!(report.issues.iter().any(|e| e.owner.kind == kind && e.owner.index == index && e.reason.contains(field)),
            "{:?}", report.issues);
    }
    assert!(!report.issues.iter().any(|e| e.owner.kind == "extensionsRequired" && e.owner.index == 0));
    assert_eq!(before, glb.encode().unwrap());
}

fn library() -> GlbStructure {
    let mut glb = model();
    glb.json["samplers"] = json!([{"wrapS":33071}, {"wrapS":10497}]);
    glb.json["textures"] = json!([{"sampler":0,"source":0}, {"sampler":1,"source":0}]);
    glb.json["materials"][0]["normalTexture"] = json!({"index":1,"scale":0.7});
    glb.json["materials"][0]["extensions"] = json!({"KHR_materials_clearcoat":{
        "clearcoatTexture":{"index":0,"extensions":{"KHR_texture_transform":{"offset":[0.25,0.5]}}}
    }});
    glb.json["extensionsUsed"] = json!(["KHR_materials_clearcoat","KHR_texture_transform"]);
    glb.json["extensionsRequired"] = json!(["KHR_texture_transform"]);
    glb
}

fn item(kind: ContentKind, id: usize) -> ContentItem { ContentItem { kind, id } }

#[test]
fn unrelated_pointer_clip_is_left_behind_but_selected_or_mixed_pointers_block_the_whole_copy() {
    let mut source = model();
    let mut target = model();
    let cancel = AtomicBool::new(false);
    let root = Path::new(".");
    source.json["nodes"].as_array_mut().unwrap().push(json!({"name":"独立对象"}));
    let pointer = |path: &str| json!({"sampler":0, "target":{"path":"pointer",
        "extensions":{"KHR_animation_pointer":{"pointer":path}}}});
    let unrelated = pointer("/nodes/3/translation");
    source.json["animations"].as_array_mut().unwrap().push(json!({
        "samplers":[{"input":2,"output":3}],"channels":[unrelated]}));
    let parent = GlbParent::Scene(0);
    target.copy_subtrees_from(&source, &[1,2], parent, root, &cancel).unwrap();
    assert_eq!(list(&target.json, "animations").unwrap().len(), 2);
    let before = target.encode().unwrap();
    for path in ["/nodes/1/translation", "/materials/0/emissiveFactor"] {
        source.json["animations"][1]["channels"][0] = pointer(path);
        let error = target.copy_subtrees_from(&source, &[1,2], parent, root, &cancel).unwrap_err();
        assert!(error.contains("animations[1]") && error.contains("KHR_animation_pointer"), "{error}");
    }
    source.json["animations"].as_array_mut().unwrap().pop();
    source.json["animations"][0]["channels"].as_array_mut().unwrap().push(unrelated);
    let error = target.copy_subtrees_from(&source, &[1,2], parent, root, &cancel).unwrap_err();
    assert!(error.contains("animations[0]") && error.contains("nodes[3]"), "{error}");
    assert_eq!(target.encode().unwrap(), before);
}

#[test]
fn repeated_ranges_count_each_shared_user_once_and_keep_the_snapshot_unencoded() {
    use crate::data::writer::take_glb_encodes;
    let mut source = library();
    let nodes = source.json["nodes"].as_array_mut().unwrap();
    nodes.extend((0..4096).map(|_| json!({"mesh":0})));
    let selected: Vec<_> = (1..nodes.len()).rev().chain(1..nodes.len()).map(|index| item(ContentKind::Node, index)).collect();
    let doc = AnimationDocument::from_glb_bytes(Path::new("instances.glb"), source.encode().unwrap()).unwrap();
    take_glb_encodes();
    let report = doc.selection_dependencies(&selected, &AtomicBool::new(false)).unwrap();
    assert_eq!(report.resources.iter().filter(|r| r.selected).count(), 4098);
    assert_eq!(report.get("meshes", 0).unwrap().users.len(), 4098);
    assert_eq!(report.get("materials", 0).unwrap().users.len(), 1);
    assert_eq!(report.get("images", 0).unwrap().users.len(), 2);
    assert_eq!(take_glb_encodes(), 0);
}

#[test]
fn one_bad_field_does_not_erase_direct_users_in_the_rest_of_the_same_entry() {
    let mut source = library();
    let valid = source.json["meshes"][0]["primitives"][0].clone();
    source.json["meshes"][0]["primitives"] = json!([{"material":"0","attributes":false},valid]);
    source.json["animations"][0]["channels"][0]["target"]["node"] = json!("1");
    source.json["materials"][0]["pbrMetallicRoughness"] = json!(42);
    let report = source.resource_dependencies(&AtomicBool::new(false)).unwrap();
    let uses = |table, index, field| report.get(table, index).unwrap().users.iter().any(|user| user.field == field);
    assert!(uses("materials", 0, "/primitives/1/material"));
    assert!(uses("textures", 1, "/normalTexture/index"));
    assert!(uses("nodes", 2, "/channels/1/target/node"));
    assert!(uses("accessors", 3, "/samplers/0/output"));
    for kind in ["animations", "materials", "meshes"] {
        assert!(report.issues.iter().any(|issue| issue.owner.kind == kind), "{kind}");
    }
}

#[test]
fn broken_unused_sampler_does_not_hide_the_following_used_input() {
    let mut source = model();
    let clip = &mut source.json["animations"][0];
    clip["samplers"].as_array_mut().unwrap().insert(0, json!({"input":0}));
    for channel in clip["channels"].as_array_mut().unwrap() { channel["sampler"] = json!(1); }
    let doc = AnimationDocument::from_glb_bytes(Path::new("unused.glb"), source.encode().unwrap()).unwrap();
    let report = doc.selection_dependencies(&[item(ContentKind::Animation, 0)], &AtomicBool::new(false)).unwrap();
    assert!(!report.get("accessors", 0).unwrap().included);
    assert!(report.get("accessors", 2).unwrap().included);
    assert!(report.issues.iter().any(|e| e.reason.contains("/samplers/0/output")));
}

#[test]
fn exporting_asset_metadata_and_pointer_shaped_extras_never_silently_retargets() {
    let root = Path::new(".");
    let cancel = AtomicBool::new(false);
    let mut source = library();
    source.json["materials"].as_array_mut().unwrap().push(json!({"name":"后一个"}));
    source.json["asset"]["extensions"]["VENDOR_link"] = json!({"material":1});
    source.json["extensionsUsed"].as_array_mut().unwrap().push(json!("VENDOR_link"));
    let chosen = item(ContentKind::Material, 1);
    let doc = AnimationDocument::from_glb_bytes(Path::new("meta.glb"), source.encode().unwrap()).unwrap();
    let report = doc.selection_dependencies(&[chosen], &cancel).unwrap();
    assert!(report.issues.iter().any(|e| e.owner.kind == "asset" && e.reason.contains("VENDOR_link")));
    let error = doc.encode_selection(&[chosen]).unwrap_err();
    assert!(error.contains("asset") && error.contains("VENDOR_link"), "{error}");
    let mut target = model();
    target.copy_resource_from(&source, chosen, root, &cancel).unwrap();
    assert_eq!(target.json["asset"], model().json["asset"]);
    source.json["meshes"][0]["extras"]["note"] = json!("旧材质 /materials/0，供核对");
    target.copy_subtrees_from(&source, &[0, 2], GlbParent::Scene(0), root, &cancel).unwrap();
    assert_eq!(target.json["meshes"][1]["extras"]["note"], source.json["meshes"][0]["extras"]["note"]);
    for pointer in ["/materials/0", "/materials/0/name", "#/textures/1"] {
        source.json["meshes"][0]["extras"]["vendor"] = json!(pointer);
        let before = target.encode().unwrap();
        let error = target.copy_subtrees_from(&source, &[0, 2], GlbParent::Scene(0), root, &cancel).unwrap_err();
        assert!(error.contains("/extras/vendor"), "{error}");
        assert_eq!(target.encode().unwrap(), before);
    }
}

#[test]
fn inspection_distinguishes_unreferenced_samplers_and_modifier_cache_from_exported_geometry() {
    let mut source = model();
    let cancel = AtomicBool::new(false);
    for index in [3, 0] {
        let copy = source.json["accessors"][index].clone();
        source.json["accessors"].as_array_mut().unwrap().push(copy);
    }
    source.json["animations"][0]["samplers"].as_array_mut().unwrap().push(json!({"input":2,"output":4}));
    source.json["meshes"][0]["extras"]["feathriseModifiers"] = json!({
        "result":{"primitives":[{"attributes":{"POSITION":5}}]}, "hash":"unused"
    });
    let doc = AnimationDocument::from_glb_bytes(Path::new("cached.glb"), source.encode().unwrap()).unwrap();
    for (selected, omitted) in [(item(ContentKind::Animation, 0),4), (item(ContentKind::Node, 1),5)] {
        let report = doc.selection_dependencies(&[selected], &cancel).unwrap();
        let row = report.get("accessors", omitted).unwrap();
        assert_eq!(row.users.len(), 1);
        assert!(!row.included, "只报告原文件中的使用者，不带入缓存或未使用的动作采样器");
        let actual = GlbStructure::from_bytes(&doc.encode_selection(&[selected]).unwrap()).unwrap();
        for kind in ["accessors", "bufferViews", "meshes", "animations"] {
            assert_eq!(report.resources.iter().filter(|r| r.included && r.id.kind == kind).count(),
                list(actual.json(), kind).unwrap().len(), "{kind}");
        }
    }
}

#[test]
fn known_scene_metadata_and_variant_links_are_checked_without_discarding_material_users() {
    let mut source = model();
    let cancel = AtomicBool::new(false);
    source.json["nodes"][1]["extras"] = json!({"feathrise_id":"sword","feathrise_builtin_mesh":0});
    source.json["extensions"]["KHR_materials_variants"]["variants"] = json!([{"name":"红色"}]);
    source.json["meshes"][0]["primitives"][0]["extensions"]["KHR_materials_variants"] =
        json!({"mappings":[{"material":0,"variants":[0]}]});
    let report = source.resource_dependencies(&cancel).unwrap();
    assert!(report.issues.is_empty(), "{:?}", report.issues);
    assert_eq!(report.get("meshes",0).unwrap().users.len(), 3);
    source.json["meshes"][0]["primitives"][0]["extensions"]["KHR_materials_variants"]["mappings"][0]["variants"] = json!([5]);
    let report = source.resource_dependencies(&cancel).unwrap();
    assert!(report.issues.iter().any(|e| e.reason.contains("/variants/0") && e.reason.contains('5')));
    assert_eq!(report.get("materials",0).unwrap().users.len(), 2);
    source.json.as_object_mut().unwrap().remove("extensions");
    let report = source.resource_dependencies(&cancel).unwrap();
    assert!(report.issues.iter().any(|e| e.reason.contains("KHR_materials_variants")));
}

#[test]
fn inspection_retains_known_users_when_an_unselected_owner_has_unknown_references() {
    let mut source = library();
    let cancel = AtomicBool::new(false);
    let selection = [item(ContentKind::Material, 0)];
    source.json["meshes"][0]["primitives"][0]["extensions"] =
        json!({"KHR_draco_mesh_compression":{"bufferView":0,"attributes":{"POSITION":0}}});
    let doc = AnimationDocument::from_glb_bytes(Path::new("compressed.glb"), source.encode().unwrap()).unwrap();
    let report = doc.selection_dependencies(&selection, &cancel).unwrap();
    let users = &report.get("materials", 0).unwrap().users;
    assert_eq!(users.len(), 1);
    assert_eq!(users[0].field, "/primitives/0/material");
    assert!(report.issues.iter().any(|e| e.reason.contains("meshes[0]") && e.reason.contains("KHR_draco_mesh_compression")));
    // 只传材质不应因上游压缩网格而失败，传整个网格则不能静默丢掉压缩数据。
    doc.encode_selection(&selection).unwrap();
    assert!(doc.encode_selection(&[item(ContentKind::Node, 1)]).unwrap_err().contains("KHR_draco_mesh_compression"));
}

#[test]
fn private_indices_block_only_the_affected_copy_and_data_views_check_without_a_root() {
    let mut source = model();
    let mut target = model();
    let before = target.encode().unwrap();
    let cancel = AtomicBool::new(false);
    let root = Path::new(".");
    source.json["meshes"][0]["extras"]["vendor"] = json!({"material":0});
    let error = target.copy_subtrees_from(&source, &[0, 2], GlbParent::Scene(0), root, &cancel).unwrap_err();
    assert!(error.contains("meshes[0]") && error.contains("extras/vendor"), "{error}");
    assert_eq!(before, target.encode().unwrap());
    target.copy_resource_from(&source, item(ContentKind::Material, 0), root, &cancel).unwrap();
    source.json["buffers"][0] = json!({"uri":"data:application/octet-stream;base64,AA==","byteLength":1});
    let report = source.resource_dependencies(&cancel).unwrap();
    assert!(report.issues.iter().any(|e| e.reason.contains("bufferViews[0]") && e.reason.contains("buffers[0]")));
}

#[test]
fn selection_preserves_joint_properties_bridge_and_bone_collection_in_skeletal_dependencies() {
    let mut source = model();
    source.json["animations"][0]["extras"]["feathriseRigBaked"] = json!(true);
    source.json["nodes"][0]["extras"] = json!({"feathrise_joint_bridge":true});
    source.json["nodes"][1]["extras"] = json!({"feathrise_joint":true,"feathriseJoint":"LeftArm",
        "feathriseJointLimit":{"axis":[1.,0.,0.],"min":-0.5,"max":1.0}});
    source.json["extras"]["feathriseBoneCollections"] = json!({"groups":[
        {"name":"手臂","color":[1,2,3],"visible":true,"locked":false,"nodes":[1]}]});
    source.json["skins"] = json!([{"joints":[1],"skeleton":0}]);
    let document = AnimationDocument::from_glb_bytes(Path::new("rig.glb"), source.encode().unwrap()).unwrap();
    for kind in [ContentKind::Animation, ContentKind::Skin] {
        let bytes = document.encode_selection(&[item(kind, 0)]).unwrap();
        let result = GlbStructure::from_bytes(&bytes).unwrap();
        for i in [0, 1] {
            assert_eq!(result.json["nodes"][i]["extras"], source.json["nodes"][i]["extras"]);
        }
        assert_eq!(result.json["extras"]["feathriseBoneCollections"], source.json["extras"]["feathriseBoneCollections"]);
        if kind == ContentKind::Animation { assert_eq!(result.json["animations"][0]["extras"]["feathriseRigBaked"], true); }
        assert!(result.json.get("meshes").is_none());
    }
}

#[test]
fn repeated_batch_copy_assigns_unique_scene_clip_id_without_autoplay() {
    let mut source = model();
    source.json["animations"][0]["extras"] = json!({
        "feathrise_scene_animation":true, "feathrise_clip_id":"same", "feathrise_autoplay":true});
    let mut target = source.clone();
    let cancel = AtomicBool::new(false);
    for _ in 0..2 {
        target.copy_subtrees_from(&source, &[0, 2], GlbParent::Scene(0), Path::new("."), &cancel).unwrap();
    }
    let clips = target.json["animations"].as_array().unwrap();
    let ids = clips.iter().map(|clip| clip["extras"]["feathrise_clip_id"].as_str().unwrap()).collect::<HashSet<_>>();
    assert_eq!(ids.len(), 3);
    assert!(clips[1..].iter().all(|c| c["extras"]["feathrise_autoplay"] == false));
    assert_eq!(clips[0], source.json["animations"][0]);
}

#[test]
fn batch_rejects_cycles_alongside_a_valid_root_and_out_of_bounds_attributes() {
    let mut source = model();
    let mut target = model();
    let before = target.encode().unwrap();
    let cancel = AtomicBool::new(false);
    source.json["nodes"].as_array_mut().unwrap().push(json!({"children":[3]}));
    let error = target.copy_subtrees_from(&source, &[0, 2, 3], GlbParent::Scene(0), Path::new("."), &cancel).unwrap_err();
    assert!(error.contains("循环"), "{error}");
    source.json["accessors"][0]["count"] = json!(30);
    let error = target.copy_subtrees_from(&source, &[0, 2], GlbParent::Scene(0), Path::new("."), &cancel).unwrap_err();
    assert!(error.contains("accessors[0]"), "{error}");
    assert!(source.resource_dependencies(&cancel).unwrap().issues.iter().any(|e| e.reason.contains("accessors[0]")));
    assert_eq!(target.encode().unwrap(), before);
}

#[test]
fn dependencies_distinguish_explicit_closure_and_all_direct_users_without_encoding() {
    use crate::data::writer::take_glb_encodes;
    let glb = library();
    let doc = AnimationDocument::from_glb_bytes(Path::new("library.glb"), glb.encode().unwrap()).unwrap();
    let selected = [item(ContentKind::Node, 1), item(ContentKind::Material, 0)];
    let cancel = AtomicBool::new(false);
    take_glb_encodes();
    let report = doc.selection_dependencies(&selected, &cancel).unwrap();
    assert!(report.issues.is_empty(), "{:?}", report.issues);
    assert!(doc.encode_selection_in_cancellable(&selected, None, &AtomicBool::new(true)).is_err());
    assert_eq!(take_glb_encodes(), 0);
    assert!(report.get("materials", 0).unwrap().selected);
    assert!(report.get("nodes", 0).unwrap().included, "保留祖先变换");
    assert!(!report.get("nodes", 2).unwrap().included);
    assert_eq!(report.get("meshes", 0).unwrap().users.len(), 2);
    assert_eq!(report.get("images", 0).unwrap().users.len(), 2);
    assert_eq!(report.get("textures", 0).unwrap().users.len(), 2);
    assert!(report.get("textures", 0).unwrap().users.iter().any(|user| user.field.contains("clearcoatTexture")));
    assert!(report.get("samplers", 1).unwrap().included);
    assert!(!report.get("animations", 0).unwrap().included);
    let encoded = doc.encode_selection_in_cancellable(&selected, None, &cancel).unwrap();
    assert_eq!(encoded, doc.encode_selection(&selected).unwrap());
    let output = GlbStructure::from_bytes(&encoded).unwrap();
    for kind in ["nodes", "meshes", "materials", "textures", "images", "samplers", "accessors", "bufferViews"] {
        let count = report.resources.iter().filter(|r| r.included && r.id.kind == kind).count();
        assert_eq!(count, list(output.json(), kind).unwrap().len(), "{kind}");
    }
    let clips = doc.selection_dependencies(&[item(ContentKind::Animation, 0)], &cancel).unwrap();
    assert!(!clips.get("meshes", 0).unwrap().included, "仅动作不带走普通变换目标的网格");
    assert!(clips.get("accessors", 3).unwrap().included);
    assert_eq!(doc.encode().unwrap(), glb.encode().unwrap());
}

#[test]
fn material_and_texture_copy_only_the_requested_library_entries_and_keep_shared_images() {
    let source = library();
    let cancel = AtomicBool::new(false);
    let root = Path::new(".");
    let mut target = model();
    let before = target.clone();
    let material = target.copy_resource_from(&source, item(ContentKind::Material, 0), root, &cancel).unwrap();
    assert_eq!(material, 1);
    let json = target.json();
    assert_eq!(json["nodes"], before.json["nodes"]);
    assert_eq!(json["meshes"], before.json["meshes"]);
    assert_eq!(json["animations"], before.json["animations"]);
    assert_eq!(json["materials"][material]["normalTexture"], json!({"index":2,"scale":0.7}));
    assert_eq!(json["materials"][material]["extensions"]["KHR_materials_clearcoat"]["clearcoatTexture"]["index"], 1);
    assert_eq!(json["extensionsRequired"], json!(["KHR_texture_transform"]));
    assert_eq!(json["textures"][1], json!({"source":1,"sampler":0}));
    assert_eq!(json["textures"][2], json!({"source":1,"sampler":1}));
    assert_eq!(list(json, "images").unwrap().len(), 2);
    assert_eq!(target.binary, before.binary);
    let mut target = before.clone();
    let id = target.copy_resource_from(&source, item(ContentKind::Texture, 1), root, &cancel).unwrap();
    let reopened = GlbStructure::from_bytes(&target.encode().unwrap()).unwrap();
    assert_eq!(id, 1);
    assert_eq!(reopened.json["materials"], before.json["materials"]);
    assert_eq!(reopened.json["textures"][id], json!({"source":1,"sampler":0}));
    assert_eq!(reopened.json["samplers"], json!([{"wrapS":10497}]));
    assert_eq!(reopened.json["images"][1], source.json["images"][0]);
}

#[test]
fn shared_roots_preserve_complete_clips_distinct_offsets_and_source_bytes() {
    let mut source = model();
    source.json["nodes"].as_array_mut().unwrap().push(json!({"name":"架子","translation":[4,0,0],"children":[2]}));
    source.json["scenes"] = json!([{"nodes":[0,3]}, {"nodes":[0,3]}]);
    source.json["animations"][0]["extras"]["feathrise_material_tracks"] =
        json!({"node:2":{"roughness":[{"time":0.0,"value":[0.35,0.,0.]}]}});
    let original = source.encode().unwrap();
    let mut target = model();
    target.json["scenes"] = json!([{"nodes":[0,2]}, {"nodes":[]}]);
    target.json["scene"] = json!(0);
    let before = target.clone();
    let parent = GlbParent::Scene(1);
    let cancel = AtomicBool::new(false);
    let added = target.copy_subtrees_from(&source, &[1, 2, 1], parent, Path::new("."), &cancel).unwrap();
    assert_eq!(added, [3,4,3]);
    assert_eq!(target.json["scenes"][1]["nodes"], json!([3,4]));
    assert_eq!(target.json["scene"], 0);
    assert_eq!(target.json["meshes"].as_array().unwrap().len(), 2);
    assert_eq!(target.json["nodes"][3]["mesh"], target.json["nodes"][4]["mesh"]);
    assert_eq!(target.json["animations"][1]["samplers"].as_array().unwrap().len(), 2);
    assert_eq!(target.json["animations"][1]["extras"]["feathrise_material_tracks"]["node:4"]["roughness"][0]["time"], 0.);
    assert!(target.binary.starts_with(&before.binary));
    let reopened = AnimationDocument::from_glb_bytes(Path::new("joined.glb"), target.encode().unwrap()).unwrap();
    for (node, x) in [(3, 1.0), (4, 4.0)] {
        let channel = reopened.clips[1].channels.iter().find(|c| c.node == node && c.path == "translation").unwrap();
        assert_eq!(channel.keys[0].value, [x,0.,0.]);
    }
    assert_eq!(source.encode().unwrap(), original);
    let mut empty = GlbStructure::from_bytes(&encode_chunks(&[Chunk { kind:JSON_CHUNK, bytes:Arc::default() }],
        &json!({"asset":{"version":"2.0"}}), &[]).unwrap()).unwrap();
    let ids = empty.copy_subtrees_from(&source, &[0, 1, 2], GlbParent::Scene(0), Path::new("."), &cancel).unwrap();
    assert_eq!(ids, [0,1,2]);
    assert_eq!(empty.json["scenes"][0]["nodes"], json!([0,2]));
    assert_eq!(empty.json["nodes"][0]["children"], json!([1]));
}

#[test]
fn late_errors_and_cancel_never_replace_the_target_or_detach_the_source() {
    let mut target = model();
    let before = target.encode().unwrap();
    let root = Path::new(".");
    let cancel = AtomicBool::new(false);
    let parent = GlbParent::Scene(0);
    let mut source = library();
    let error = target.copy_subtrees_from(&source, &[0], parent, root, &cancel).unwrap_err();
    assert!(error.contains("animations[0]") && error.contains("nodes[2]"), "{error}");
    source.json["nodes"][2]["mesh"] = json!(20);
    let source_before = source.encode().unwrap();
    let error = target.copy_subtrees_from(&source, &[0,2], parent, root, &cancel).unwrap_err();
    assert!(error.contains("nodes[2]") && error.contains("meshes[20]"), "{error}");
    assert_eq!(source.encode().unwrap(), source_before);
    source.json["materials"][0]["normalTexture"]["index"] = json!(99);
    let report = source.resource_dependencies(&cancel).unwrap();
    assert!(report.issues.iter().any(|e| e.reason.contains("materials[0]") && e.reason.contains("normalTexture") && e.reason.contains("textures[99]")));
    let material = item(ContentKind::Material, 0);
    assert!(target.copy_resource_from(&source, material, root, &cancel).is_err());
    let mut source = library();
    source.json["materials"][0]["normalTexture"]["extensions"] = json!({"VENDOR_nested":{"reference":2}});
    assert!(target.copy_resource_from(&source, material, root, &cancel).unwrap_err().contains("VENDOR_nested"));
    let mut source = library();
    source.json["buffers"][0]["extensions"] = json!({"VENDOR_buffer":{"id":0}});
    assert!(target.copy_subtrees_from(&source, &[0,2], parent, root, &cancel).unwrap_err().contains("VENDOR_buffer"));
    let cancelled = AtomicBool::new(true);
    assert!(target.copy_resource_from(&model(), material, root, &cancelled).is_err());
    assert!(target.copy_subtrees_from(&model(), &[0,2], parent, root, &cancelled).is_err());
    assert!(source.resource_dependencies(&cancelled).is_err());
    assert_eq!(target.encode().unwrap(), before);
}

#[test]
fn referenced_external_bin_is_checked_for_selection_and_translated_animation_only() {
    let temp = TemporaryDirectory::new();
    let root = temp.0.join("assets");
    std::fs::create_dir(&root).unwrap();
    let mut original = model();
    // 几何和关键时间保留内嵌，只有需要补偿的平移输出借用工程外的 BIN。
    std::fs::write(temp.0.join("outside.bin"), &original.binary[68..92]).unwrap();
    original.json["buffers"].as_array_mut().unwrap().push(json!({"byteLength":24,"uri":"../outside.bin"}));
    original.json["bufferViews"][3] = json!({"buffer":1,"byteLength":24});
    let doc = AnimationDocument::from_glb_bytes(&root.join("source.glb"), original.encode().unwrap()).unwrap();
    let clip = [item(ContentKind::Animation, 0)];
    let error = doc.encode_selection_in(&clip, Some(&root)).unwrap_err();
    assert!(error.contains("outside.bin") && error.contains("资产根"), "{error}");
    assert!(doc.encode_selection_in(&[item(ContentKind::Material, 0)], Some(&root)).is_ok());
    let mut target = model();
    let before = target.encode().unwrap();
    let cancel = AtomicBool::new(false);
    let source = doc.structure_snapshot().unwrap();
    let error = target.copy_subtrees_from(&source, &[1,2], GlbParent::Scene(0), &root, &cancel).unwrap_err();
    assert!(error.contains("outside.bin") && error.contains("output"), "{error}");
    assert_eq!(target.encode().unwrap(), before);
    std::fs::remove_file(temp.0.join("outside.bin")).unwrap();
    let bytes = doc.encode_selection_in(&clip, Some(&temp.0)).unwrap();
    let independent = AnimationDocument::from_glb_bytes(&root.join("copy.glb"), bytes).unwrap();
    assert!(!independent.has_external_files());
    assert_eq!(independent.clips[0].channels[0].keys[1].value, [0.,1.,0.]);
}
