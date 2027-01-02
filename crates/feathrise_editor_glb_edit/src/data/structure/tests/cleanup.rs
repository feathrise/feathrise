//! 验证主动清理的原始编号、级联删除与保留范围。用写出的 GLB 独立回读，避免只核对报告。
use super::*;
use crate::{
    data::{ContentItem, ContentKind, MaterialSlot, tests::TemporaryDirectory, writer::take_glb_encodes},
    resources::Edit,
};
use std::sync::atomic::AtomicBool;

const TABLES: [&str; 4] = ["meshes", "materials", "textures", "images"];
static RUN: AtomicBool = AtomicBool::new(false);

/// 编号 0 是已移除对象留下的网格和材质，编号 1 是两个实例共用的保留链。
/// 两材质还共用 1 号贴图。图像故意同名同字节，只能按真实使用关系判断。
fn model() -> GlbStructure {
    let mut glb = animated_mesh();
    glb.chunks.retain(|chunk| chunk.kind != UNKNOWN_CHUNK);
    let j = &mut glb.json;
    for kind in TABLES {
        j[kind][0]["name"] = json!(kind);
        let value = j[kind][0].clone();
        j[kind].as_array_mut().unwrap().push(value);
    }
    j["nodes"][1]["mesh"] = json!(1);
    j["nodes"][2]["mesh"] = json!(1);
    j["meshes"][1]["primitives"][0]["material"] = json!(1);
    j["materials"][0]["emissiveTexture"] = json!({"index":1});
    j["materials"][1]["pbrMetallicRoughness"]["baseColorTexture"]["index"] = json!(1);
    j["samplers"] = json!([{"wrapS":33071},{"wrapS":10497}]);
    j["textures"][0]["sampler"] = json!(0);
    j["textures"][1] = json!({"name":"textures","source":1,"sampler":1});
    glb
}

fn document(glb: &GlbStructure) -> AnimationDocument {
    AnimationDocument::from_glb_bytes(Path::new("资源库.glb"), glb.encode().unwrap()).unwrap()
}

#[test]
fn cleanup_preview_is_read_only_and_shared_chain_survives_delete_save_and_reopen() {
    let mut glb = model();
    // 先证明第三个对象使用 0 号网格时，两条链都可达；再构造移除该对象后的文档。
    glb.json["nodes"].as_array_mut().unwrap().push(json!({"name":"旧对象","mesh":0}));
    glb.json["scenes"][0]["nodes"] = json!([0,2,3]);
    let full = document(&glb);
    take_glb_encodes();
    let empty = full.preview_unused_resources(None, &RUN).unwrap();
    assert!(empty.candidate.is_none() && empty.removed.is_empty() && empty.renumbered.is_empty());
    assert_eq!(take_glb_encodes(), 0, "零项预览不重打包");
    // 原场景移动只摘除层级引用，文件里保留的节点仍使用其网格。实际从节点表删除后才能清理。
    let mut target = model();
    glb.transfer_node_to(3, &mut target, GlbParent::Scene(0)).unwrap();
    assert_eq!(glb.json["scenes"][0]["nodes"], json!([0,2]));
    assert!(document(&glb).preview_unused_resources(None, &RUN).unwrap().candidate.is_none());
    glb.json["nodes"].as_array_mut().unwrap().pop();

    let temp = TemporaryDirectory::new();
    let path = temp.0.join("清理.glb");
    std::fs::write(&path, glb.encode().unwrap()).unwrap();
    let mut original = AnimationDocument::load(&path).unwrap();
    original.clips[0].channels[0].keys[1].value[0] = 7.;
    let saved = original.save_rebased(&path).unwrap();
    let before = std::fs::read(&path).unwrap();
    let disk = GlbStructure::from_bytes(&before).unwrap();
    for kind in TABLES {
        assert_eq!(disk.json[kind], glb.json[kind], "普通保存不能整理 {kind}");
    }
    take_glb_encodes();
    let report = saved.preview_unused_resources(Some(&temp.0), &RUN).unwrap();
    assert_eq!(take_glb_encodes(), 0, "只重排资源的预览不打包整份 GLB");
    assert_eq!(report.removed.len(), 4);
    assert_eq!(report.renumbered.len(), 4);
    for (i, kind) in TABLES.into_iter().enumerate() {
        let (old, kept) = (&report.removed[i], &report.renumbered[i]);
        assert_eq!((old.id.kind, old.id.index, old.new_index, old.name.as_str()), (kind, 0, None, kind));
        assert_eq!((kept.id.kind, kept.id.index, kept.new_index), (kind, 1, Some(0)));
    }
    let next = report.candidate.unwrap();
    assert!(Arc::ptr_eq(&next.source.binary, &saved.source.binary));
    assert_eq!(next.source.original_clips.as_ptr(), saved.source.original_clips.as_ptr());
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(saved.encode().unwrap(), before);
    assert!(Arc::ptr_eq(saved.disk_bytes(), next.disk_bytes()));
    assert!(next.has_structure_draft() && !saved.has_structure_draft());
    next.save(&path).unwrap();
    let reopened = AnimationDocument::load(&path).unwrap();
    assert_eq!(reopened.clips, saved.clips);
    let clean = reopened.source_structure();
    let j = clean.json();
    for kind in TABLES { assert_eq!(list(j, kind).unwrap().len(), 1); }
    for node in [1, 2] { assert_eq!(j["nodes"][node]["mesh"], 0); }
    assert_eq!(j["meshes"][0]["primitives"][0]["material"], 0);
    assert_eq!(j["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"]["index"], 0);
    assert_eq!(j["textures"][0], json!({"name":"textures","source":0,"sampler":1}));
    for kind in ["samplers", "accessors", "bufferViews", "animations"] {
        assert_eq!(j[kind], disk.json[kind], "{kind}");
    }
    assert_eq!(clean.binary, disk.binary);
    assert!(reopened.preview_unused_resources(None, &RUN).unwrap().candidate.is_none());
}

#[test]
fn cleanup_keeps_other_scenes_variants_pointer_suffix_and_distinct_sampler_bindings() {
    let mut glb = model();
    let j = &mut glb.json;
    j["scenes"] = json!([{"nodes":[0]}, {"nodes":[2]}]);
    j["scene"] = json!(0);
    j["extensionsUsed"] = json!(["KHR_materials_variants","KHR_animation_pointer","KHR_materials_clearcoat","EXT_texture_webp"]);
    j["extensions"] = json!({"KHR_materials_variants":{"variants":[{"name":"夜间"}]}});
    j["materials"].as_array_mut().unwrap().extend([
        json!({"name":"仅变体","extensions":{"KHR_materials_clearcoat":{"clearcoatTexture":{"index":2}}}}),
        json!({"name":"仅动画","emissiveFactor":[0.,0.,0.]}),
    ]);
    // WebP 只由扩展源引用，常规回退源仍与第一张纹理共用一个 PNG。
    j["images"].as_array_mut().unwrap().push(json!({
        "name":"备用 WebP","uri":"data:image/webp;base64,UklGRiIAAABXRUJQVlA4IBYAAAAwAQCdASoBAAEADsD+JaQAA3AAAAAA"
    }));
    j["textures"].as_array_mut().unwrap().push(json!({"source":1,"sampler":0,
        "extensions":{"EXT_texture_webp":{"source":2}}}));
    let mut other = j["meshes"][1].clone();
    other["primitives"][0]["extensions"] =
        json!({"KHR_materials_variants":{"mappings":[{"material":2,"variants":[0]}]}});
    j["meshes"].as_array_mut().unwrap().push(other);
    j["nodes"][2]["mesh"] = json!(2);
    j["animations"][0]["channels"].as_array_mut().unwrap().push(json!({
        "sampler":0,"target":{"path":"pointer","extensions":{
            "KHR_animation_pointer":{"pointer":"/materials/3/emissiveFactor"}}}
    }));
    let doc = document(&glb);
    let result = doc.preview_unused_resources(None, &RUN).unwrap().candidate.unwrap();
    let reopened = GlbStructure::from_bytes(&result.encode().unwrap()).unwrap();
    let j = reopened.json();
    assert_eq!(j["scenes"], glb.json["scenes"]);
    assert_eq!(j["nodes"][2]["mesh"], 1);
    assert_eq!(j["meshes"][1]["primitives"][0]["extensions"]["KHR_materials_variants"]["mappings"][0]["material"], 1);
    assert_eq!(j["animations"][0]["channels"][2]["target"]["extensions"]["KHR_animation_pointer"]["pointer"],
        "/materials/2/emissiveFactor");
    assert_eq!(j["materials"][2]["name"], "仅动画");
    assert_eq!(j["materials"][1]["extensions"]["KHR_materials_clearcoat"]["clearcoatTexture"]["index"], 1);
    assert_eq!(j["textures"][0]["sampler"], 1);
    assert_eq!(j["textures"][1], json!({"source":0,"sampler":0,"extensions":{"EXT_texture_webp":{"source":1}}}));
    assert_eq!(j["images"][1]["name"], "备用 WebP");
    assert!(reopened.resource_dependencies(&RUN).unwrap().issues.is_empty());

    // 原图元仍引用变体表，即使普通材质号有效，失效的变体编号也不能静默通过。
    for missing_root in [false, true] {
        let mut bad = glb.clone();
        if missing_root {
            bad.json.as_object_mut().unwrap().remove("extensions");
        } else {
            bad.json["meshes"][2]["primitives"][0]["extensions"]["KHR_materials_variants"]["mappings"][0]["variants"] = json!([5]);
        }
        let invalid = document(&bad);
        let error = invalid.preview_unused_resources(None, &RUN).unwrap_err();
        assert!(error.contains("variant") || error.contains("变体"), "{error}");
        assert_eq!(invalid.encode().unwrap(), bad.encode().unwrap());
    }
}

#[test]
fn cleanup_uses_unsaved_instance_override_and_unpublished_animation() {
    let mut glb = model();
    glb.json["materials"].as_array_mut().unwrap().push(json!({"name":"草稿覆盖","normalTexture":{"index":1}}));
    let mut draft = document(&glb);
    let first = MaterialSlot { node:1, primitive:0 };
    let other = MaterialSlot { node:2, primitive:0 };
    Edit::MaterialSlot(draft.plan_material(first, 2).unwrap()).apply(&mut draft, true).unwrap();
    draft.clips[0].channels[0].keys[1].value[1] = 4.;
    let before = draft.encode().unwrap();
    let report = draft.preview_unused_resources(None, &RUN).unwrap();
    let candidate = report.candidate.unwrap();
    assert_eq!(draft.encode().unwrap(), before);
    assert_eq!(draft.slot_material(first), Some(Some(2)));
    assert_eq!(draft.slot_material(other), Some(Some(1)));
    assert!(!candidate.has_material_draft());
    assert_eq!(candidate.slot_material(first), Some(Some(1)));
    assert_eq!(candidate.slot_material(other), Some(Some(0)));
    let reopened = AnimationDocument::from_glb_bytes(Path::new("重开.glb"), candidate.encode().unwrap()).unwrap();
    assert_eq!(reopened.clips, draft.clips);
    assert_eq!(reopened.slot_material(first), Some(Some(1)));
    assert_eq!(reopened.slot_material(other), Some(Some(0)));
}

#[test]
fn cleanup_of_a_pure_library_requires_explicit_preview_and_omits_empty_tables() {
    let mut glb = model();
    for key in ["nodes", "animations", "scenes", "meshes"] { glb.json.as_object_mut().unwrap().remove(key); }
    let doc = document(&glb);
    let before = doc.encode().unwrap();
    // 仅所选另存应可从未挂载的库资源生成副本，不得顺手清理原文档。
    let bytes = doc.encode_selection(&[ContentItem {kind:ContentKind::Material,id:0}]).unwrap();
    let copy = GlbStructure::from_bytes(&bytes).unwrap();
    assert_eq!(list(copy.json(), "textures").unwrap().len(), 2);
    assert_eq!(list(copy.json(), "images").unwrap().len(), 2);
    let preview = doc.preview_unused_resources(None, &RUN).unwrap();
    assert_eq!(preview.removed.len(), 6);
    assert!(preview.renumbered.is_empty());
    let result = preview.candidate.unwrap();
    let saved = GlbStructure::from_bytes(&result.encode().unwrap()).unwrap();
    for key in TABLES { assert!(saved.json.get(key).is_none(), "{key}"); }
    assert_eq!(saved.json["samplers"], glb.json["samplers"]);
    assert_eq!(doc.encode().unwrap(), before);
}

#[test]
fn cleanup_rejects_broken_and_private_references_and_cancel_without_publishing() {
    for (path, bad, detail) in [
        ("/textures/1/source", json!(42), "images[42]"),
        ("/meshes/0/primitives/0/material", json!(17), "materials[17]"),
        ("/materials/1/pbrMetallicRoughness/baseColorTexture", json!({"index":1,"extensions":{"VENDOR_unknown":{"ref":0}}}), "VENDOR_unknown"),
        ("/meshes/1", json!({"primitives":[{"attributes":{"POSITION":0}}],"extras":{"vendor":{"material":0}}}), "vendor"),
    ] {
        let mut glb = model();
        *glb.json.pointer_mut(path).unwrap() = bad;
        let doc = document(&glb);
        let before = doc.encode().unwrap();
        let error = doc.preview_unused_resources(None, &RUN).unwrap_err();
        assert!(error.contains(detail), "{path}: {error}");
        assert_eq!(doc.encode().unwrap(), before);
    }
    for (fields, detail) in [
        (json!({"extras":{"vendor":{"material":1}}}), "vendor"),
        (json!({"asset":{"version":"2.0","extras":{"vendor":{"texture":1}}}}), "vendor"),
        (json!({"extensions":{"VENDOR_palette":{"image":1}}}), "VENDOR_palette"),
    ] {
        let mut glb = model();
        glb.json.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
        let doc = document(&glb);
        let error = doc.preview_unused_resources(None, &RUN).unwrap_err();
        assert!(error.contains(detail), "{error}");
        assert_eq!(doc.encode().unwrap(), glb.encode().unwrap());
    }
    let mut private = model();
    private.chunks.push(Chunk { kind:UNKNOWN_CHUNK, bytes:Arc::from([1,2,3,4]) });
    assert!(document(&private).preview_unused_resources(None, &RUN).unwrap_err().contains("数据块"));
    let doc = document(&model());
    take_glb_encodes();
    assert!(doc.preview_unused_resources(None, &AtomicBool::new(true)).unwrap_err().contains("取消"));
    assert_eq!(take_glb_encodes(), 0);
}

#[test]
fn cleanup_scene_folders_survive_material_remap_and_reopen() {
    let mut glb = model();
    // 与场景树夹具一样，0 号材质闲置，原图元都要从 1 改到 0。目录只记名称和父级。
    glb.json["meshes"][0]["primitives"][0]["material"] = json!(1);
    let folders = json!({
        "feathrise_object_folders":["验收目标", "空目录"], "feathrise_object_folder_parents":{"空目录":"验收目标"}
    });
    glb.json["extras"] = folders.clone();
    let original = document(&glb);
    assert_eq!(glb.clean_unused_materials().unwrap(), 1);
    let preview = original.preview_unused_resources(None, &RUN).unwrap().candidate.unwrap();
    for bytes in [glb.encode().unwrap(), preview.encode().unwrap()] {
        let saved = GlbStructure::from_bytes(&bytes).unwrap();
        assert_eq!(saved.json["extras"], folders);
        assert_eq!(saved.json["materials"].as_array().unwrap().len(), 1);
        assert_eq!(saved.json["meshes"][0]["primitives"][0]["material"], 0);
    }
}

#[test]
fn cleanup_scene_folders_do_not_hide_opaque_references() {
    let mut glb = model();
    glb.json["meshes"][0]["primitives"][0]["material"] = json!(1);
    for (key, value) in [
        ("feathrise_object_folders", json!(["目录", 0])),
        ("feathrise_object_folder_parents", json!({"目录":{"material":0}})),
        ("feathrise_object_folder_unknown", json!([0])),
    ] {
        glb.json["extras"] = json!({"feathrise_object_folders":["目录"]});
        glb.json["extras"][key] = value;
        let before = glb.encode().unwrap();
        let doc = document(&glb);
        assert!(glb.clean_unused_materials().unwrap_err().contains(key));
        assert!(doc.preview_unused_resources(None, &RUN).unwrap_err().contains(key));
        assert_eq!(doc.encode().unwrap(), before);
        assert_eq!(glb.encode().unwrap(), before);
    }
}

#[test]
fn cleanup_rejects_private_material_references_outside_extras_in_both_commands() {
    let mut source = model();
    // 旧菜单也统计未挂接网格。让两个网格都用 1 号材质，两个入口都会令 0 号改指。
    source.json["meshes"][0]["primitives"][0]["material"] = json!(1);
    source.json["cameras"] = json!([{"type":"perspective", "perspective":{"yfov":0.7, "znear":0.1}}]);
    source.json["materials"][1]["pbrMetallicRoughness"]["baseColorTexture"]["extensions"] =
        json!({"KHR_texture_transform":{"offset":[0.25,0.5]}});
    for (path, reference) in [
        ("/nodes/1", json!({"material":0})),
        ("/cameras/0/perspective", json!("/materials/0")),
        ("/materials/1/pbrMetallicRoughness/baseColorTexture/extensions/KHR_texture_transform", json!(0)),
        ("/nodes/1", json!("/materials/0")),
        ("/meshes/1/primitives/0", json!("#/materials/0")),
        ("/materials/1/pbrMetallicRoughness/baseColorTexture", json!({"material":0})),
    ] {
        let mut glb = source.clone();
        glb.json.pointer_mut(path).unwrap()["vendor"] = reference;
        let before = glb.encode().unwrap();
        let doc = document(&glb);
        let preview = doc.preview_unused_resources(None, &RUN).err();
        let menu = glb.clean_unused_materials().err();
        for (command, error) in [("清理预览", preview), ("材质菜单", menu)] {
            assert!(error.as_ref().is_some_and(|e| e.contains("vendor")), "{command} {path}/vendor {error:?}");
        }
        assert_eq!(doc.encode().unwrap(), before);
        assert_eq!(glb.encode().unwrap(), before);
    }
}

#[test]
fn cleanup_rejects_old_material_command_that_would_retarget_a_private_index() {
    // 特意保留夹具的未知块。旧材质命令原本允许未解析的块，仍须识别 JSON 内的私有编号。
    let source = fixture(&json!({
        "asset":{"version":"2.0"}, "materials":[{},{}],
        "meshes":[{"primitives":[{"attributes":{},"material":1}]}]
    }), &[]);
    for path in ["/meshes/0/extras", "/asset", ""] {
        let mut glb = source.clone();
        glb.json["meshes"][0]["extras"] = json!({});
        glb.json.pointer_mut(path).unwrap()["vendor"] = json!({"material":0});
        let before = glb.encode().unwrap();
        let error = glb.clean_unused_materials().unwrap_err();
        assert!(error.contains("vendor"), "{path}: {error}");
        assert_eq!(glb.encode().unwrap(), before);
    }
}

#[test]
fn cleanup_rejects_external_image_or_bin_outside_the_asset_root() {
    let temp = TemporaryDirectory::new();
    let root = temp.0.join("assets");
    std::fs::create_dir(&root).unwrap();
    for file in ["outside.png", "outside.bin"] {
        let mut glb = model();
        let uri = format!("../{file}");
        if file.ends_with(".png") {
            std::fs::write(temp.0.join(file), include_bytes!("../../../../../../tests/fixtures/scene/albedo.png")).unwrap();
            glb.json["images"][0] = json!({"uri":uri});
        } else {
            std::fs::write(temp.0.join(file), &glb.binary[68..92]).unwrap();
            glb.json["buffers"].as_array_mut().unwrap().push(json!({"byteLength":24,"uri":uri}));
            glb.json["bufferViews"][3] = json!({"buffer":1,"byteLength":24});
        }
        let doc = AnimationDocument::from_glb_bytes(&root.join("source.glb"), glb.encode().unwrap()).unwrap();
        let before = doc.encode().unwrap();
        let error = doc.preview_unused_resources(Some(&root), &RUN).unwrap_err();
        assert!(error.contains(file) && error.contains("资产根"), "{error}");
        assert_eq!(doc.encode().unwrap(), before);
    }
}

#[test]
fn cleanup_preserves_a_trusted_scene_recipe_and_rejects_renumbering_its_authored_mesh() {
    use feathrise_scene_content::{SCENE_SCHEMA_VERSION, ScenePlacementsAsset};
    use feathrise_scene_glb::{read_scene_placements, write_scene_placements_glb};
    let scene: ScenePlacementsAsset = serde_json::from_value(json!({
        "schema_version": SCENE_SCHEMA_VERSION, "scene_id":"SCENE-cleanup", "placements":[{
            "id":"box", "asset_target":{"kind":"cuboid","size_mm":[1000,1000,1000],
                "color_srgb":[128,128,128],"roughness_milli":500,"collision":true},
            "translation":[0,0,0],"yaw_degrees":0,"scale":[1,1,1]
        }]
    })).unwrap();
    let original = write_scene_placements_glb(&scene, "scene.glb", None).unwrap();
    let mut glb = GlbStructure::from_bytes(&original).unwrap();
    let marker = glb.scene_marker().unwrap().unwrap();
    let unused = glb.json["meshes"][0].clone();
    glb.json["meshes"].as_array_mut().unwrap().push(unused);
    let hash = glb.geometry_hash();
    glb.set_node_extra(marker, "feathrise_geometry_hash", Some(json!(hash))).unwrap();
    let preview = document(&glb).preview_unused_resources(None, &RUN).unwrap();
    assert_eq!(preview.removed.len(), 1);
    assert_eq!((preview.removed[0].id.kind, preview.removed[0].id.index), ("meshes", 1));
    let bytes = preview.candidate.unwrap().encode().unwrap();
    assert_eq!(read_scene_placements(&bytes, "scene.glb").unwrap().placements, scene.placements);
    let kept = GlbStructure::from_bytes(&bytes).unwrap();
    assert_eq!(kept.json["nodes"][1]["mesh"], 0);
    assert_eq!(kept.json["nodes"][1]["extras"]["feathrise_builtin_mesh"], 0);
    assert_eq!(kept.node_extra(marker, "feathrise_geometry_hash").unwrap(), Some(&json!(kept.geometry_hash())));

    // 两份网格内容完全相同。把原配方绑定到编号 1 后，清理 0 会改变 SDK 核对的作者身份。
    glb.json["nodes"][1]["mesh"] = json!(1);
    glb.set_node_extra(1, "feathrise_builtin_mesh", Some(json!(1))).unwrap();
    let before = glb.encode().unwrap();
    assert_eq!(read_scene_placements(&before, "scene.glb").unwrap().placements, scene.placements);
    let doc = document(&glb);
    let error = doc.preview_unused_resources(None, &RUN).unwrap_err();
    assert!(error.contains("meshes[1]") && error.contains("作者"), "{error}");
    assert_eq!(doc.encode().unwrap(), before);
}

#[test]
fn cleanup_large_library_preserves_order_and_last_live_binding_without_truncation() {
    let mut glb = model();
    // 这是越过多页列表的回归样本数，产品不以该值限制资源总数。
    let last = 4096;
    glb.json["materials"] = Value::Array(vec![json!({"name":"同名"}); last + 1]);
    glb.json["meshes"][1]["primitives"][0]["material"] = json!(last);
    let doc = document(&glb);
    let preview = doc.preview_unused_resources(None, &RUN).unwrap();
    let deleted: Vec<_> = preview.removed.iter().filter(|r| r.id.kind == "materials").map(|r| r.id.index).collect();
    assert!(deleted.into_iter().eq(0..last));
    let candidate = preview.candidate.unwrap();
    assert_eq!(candidate.material_count(), 1);
    assert_eq!(candidate.slot_material(MaterialSlot {node:1, primitive:0}), Some(Some(0)));
}
