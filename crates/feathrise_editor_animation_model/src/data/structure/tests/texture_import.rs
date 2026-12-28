//! 用真实文档候选检查跨文件单槽替换、依赖、材质配方和单笔结构历史。

use super::*;
use crate::{data::TextureSlot, resources::StructureOrigin};
use TextureSlot::*;

const TEXTURE: ContentItem = ContentItem { kind: ContentKind::Texture, id: 0 };

fn replace(doc: &AnimationDocument, source: &GlbStructure, id: usize, channel: TextureSlot)
    -> Result<AnimationDocument, String>
{
    doc.edit_structure(|target| target.import_texture_slot(source, ContentItem { id, ..TEXTURE },
        ROOF, channel, Path::new("."), &AtomicBool::new(false)))
}

fn textured_inn() -> GlbStructure {
    let mut target = inn(true).source_structure().clone();
    target.copy_resource_from(&library(), ContentItem { id: 1, ..TEXTURE }, Path::new("."), &AtomicBool::new(false)).unwrap();
    target.json["extensionsUsed"] = json!(["KHR_texture_transform"]);
    for primitive in target.json["meshes"][0]["primitives"].as_array_mut().unwrap() {
        primitive["attributes"]["TEXCOORD_1"] = json!(1);
    }
    target.json["materials"][0] = json!({
        "name":"原瓦","extras":{"author":"客栈"},"doubleSided":true,"alphaMode":"MASK","alphaCutoff":0.3,
        "pbrMetallicRoughness":{
            "baseColorFactor":[0.3,0.4,0.5,0.8],"metallicFactor":0.1,"roughnessFactor":0.6,
            "baseColorTexture":{"index":0,"texCoord":0,"extensions":{"KHR_texture_transform":{
                "texCoord":1,"rotation":0.5,"offset":[0.2,0.1],"scale":[0.8,0.9]}}},
            "metallicRoughnessTexture":{"index":0,"texCoord":1}},
        "normalTexture":{"index":0,"texCoord":1,"scale":0.4},
        "occlusionTexture":{"index":0,"strength":0.75},
        "emissiveTexture":{"index":0,"texCoord":1},"emissiveFactor":[0.2,0.3,0.1]
    });
    target
}

fn reopen(target: &GlbStructure) -> AnimationDocument {
    AnimationDocument::from_glb_bytes(Path::new("inn.glb"), target.encode().unwrap()).unwrap()
}

fn history(before: &AnimationDocument, after: &AnimationDocument) -> Edit {
    Edit::Structure {
        before: Arc::new(before.clone()), after: Arc::new(after.clone()), origin: StructureOrigin::MaterialImport,
    }
}

#[test]
fn texture_import_refuses_to_activate_a_dangling_material_pointer() {
    let cancel = AtomicBool::new(false);
    let mut target = animated_material("instance").source_structure().clone();
    // 只有材质 0。共享网格换槽需另建材质 1，不能让旧越界轨静默认领它。
    let field = "/animations/0/channels/0/target/extensions/KHR_animation_pointer/pointer";
    *target.json.pointer_mut(field).unwrap() = json!("/materials/1/emissiveFactor");
    let original = reopen(&target);
    let deps = original.source_structure().resource_dependencies(&cancel).unwrap();
    assert!(deps.get("materials", 1).is_none());
    assert!(deps.issues.iter().any(|issue| issue.owner.kind == "animations"
        && issue.reason.contains("materials[1]")));
    assert!(original.preview_unused_resources(None, &cancel).is_err());
    let before = original.encode().unwrap();
    let error = replace_lit(&original).unwrap_err();
    assert!(error.contains("animations[0]") && error.contains("materials[1]"), "{error}");
    assert!(import(&original, &library(), TILE, LIT, false).unwrap_err().contains("materials[1]"));
    assert_eq!(original.encode().unwrap(), before);
    // 越界到 2 的旧轨在本次新增 1 后仍然越界，不能阻止这笔独立的导入。
    *target.json.pointer_mut(field).unwrap() = json!("/materials/2/emissiveFactor");
    let next = replace_lit(&reopen(&target)).unwrap();
    assert_eq!(next.slot_material(LIT), Some(Some(1)));
    assert_eq!(next.source_structure().json["animations"], target.json["animations"]);
}

#[test]
fn slot_import_rejects_only_the_dangling_indices_filled_by_the_candidate() {
    // 材质表为空、无动画。不能让墙面原先的错误编号开始引用新屋顶。
    let mut target = inn(false).source_structure().clone();
    target.json["meshes"][0]["primitives"][0]["material"] = json!(0);
    let doc = reopen(&target);
    for error in [
        replace(&doc, &library(), 0, BaseColor).unwrap_err(),
        import(&doc, &library(), TILE, ROOF, false).unwrap_err(),
    ] {
        assert!(error.contains("meshes[0]") && error.contains("materials[0]"), "{error}");
    }
    assert!(!doc.has_structure_draft());
    // 纹理 1 同理。只有来源确实带入该编号才冲突。
    let mut target = textured_inn();
    target.json["materials"][1]["normalTexture"] = json!({"index":1});
    let doc = reopen(&target);
    let error = replace(&doc, &library(), 0, BaseColor).unwrap_err();
    assert!(error.contains("materials[1]") && error.contains("textures[1]"), "{error}");
    assert!(!doc.has_structure_draft());
}

#[test]
fn texture_import_replaces_only_the_explicit_index_on_one_shared_instance() {
    let target = textured_inn();
    let doc = reopen(&target);
    let source = library();
    let original = source.encode().unwrap();
    for (channel, field) in [
        (BaseColor, "/pbrMetallicRoughness/baseColorTexture/index"),
        (Normal, "/normalTexture/index"),
        (MetallicRoughness, "/pbrMetallicRoughness/metallicRoughnessTexture/index"),
        (Occlusion, "/occlusionTexture/index"),
        (Emissive, "/emissiveTexture/index"),
    ] {
        // 两库都有纹理 0，旧图也使用相同 PNG 字节，但原采样器是 Clamp+Linear。
        let next = replace(&doc, &source, 0, channel).unwrap();
        let saved = reopen(next.source_structure());
        let result = saved.source_structure();
        let json = &result.json;
        let mut expected = target.json["materials"][0].clone();
        *expected.pointer_mut(field).unwrap() = json!(1);
        assert_eq!(json["materials"][2], expected, "{channel:?}");
        assert_eq!(json["materials"][0], target.json["materials"][0]);
        assert_eq!(saved.slot_material(ROOF), Some(Some(2)));
        assert_eq!(saved.slot_material(MaterialSlot { node: 1, ..ROOF }), Some(Some(0)));
        assert_eq!(saved.slot_material(MaterialSlot { primitive: 0, ..ROOF }), Some(Some(0)));
        assert_eq!(json["nodes"][0]["mesh"], 1);
        assert_eq!(json["nodes"][1], target.json["nodes"][1]);
        assert_eq!(json["meshes"][0], target.json["meshes"][0]);
        assert_eq!(json["accessors"], target.json["accessors"]);
        assert_eq!(json["textures"], json!([{"source":0,"sampler":0},{"source":1,"sampler":1}]));
        assert_eq!(json["samplers"][0], source.json["samplers"][1]);
        assert_eq!(json["samplers"][1], source.json["samplers"][0]);
        assert_eq!(json["images"][0], target.json["images"][0]);
        let view = &json["bufferViews"][index_field(&json["images"][1], "bufferView").unwrap()];
        let start = index_field(view, "byteOffset").unwrap();
        let size = index_field(view, "byteLength").unwrap();
        assert_eq!(size, 70);
        assert_eq!(&result.binary[start..start + size], &source.binary[..size]);
        assert_eq!(source.encode().unwrap(), original);
    }
}

#[test]
fn texture_import_default_then_exclusive_survives_history_and_reopen_without_the_library() {
    let mut doc = inn(false);
    let original = doc.encode().unwrap();
    let source = library();
    let first = replace(&doc, &source, 0, BaseColor).unwrap();
    let second = replace(&first, &source, 1, MetallicRoughness).unwrap();
    drop(source);
    let base = history(&doc, &first);
    let factors = history(&first, &second);
    base.apply(&mut doc, true).unwrap();
    factors.apply(&mut doc, true).unwrap();
    factors.replay(&mut doc, false).unwrap();
    assert_eq!(doc.encode().unwrap(), first.encode().unwrap());
    base.replay(&mut doc, false).unwrap();
    assert_eq!(doc.encode().unwrap(), original);
    base.replay(&mut doc, true).unwrap();
    factors.replay(&mut doc, true).unwrap();
    assert_eq!(doc.encode().unwrap(), second.encode().unwrap());
    assert_eq!(doc.disk_bytes().as_ref(), original.as_slice());
    let saved = AnimationDocument::from_glb_bytes(Path::new("inn.glb"), doc.encode().unwrap()).unwrap();
    let json = &saved.source_structure().json;
    assert_eq!(json["materials"], json!([{"pbrMetallicRoughness":{
        "baseColorTexture":{"index":0},"metallicRoughnessTexture":{"index":1}}}]));
    assert_eq!(json["textures"], json!([{"source":0,"sampler":0},{"source":1,"sampler":1}]));
    assert_eq!(json["samplers"], json!([{"magFilter":9728,"wrapS":10497},{"magFilter":9729,"wrapS":33071}]));
    assert_eq!(json["meshes"].as_array().unwrap().len(), 2);
    assert_eq!(saved.slot_material(MaterialSlot { node: 1, ..ROOF }), Some(None));
    assert_eq!(saved.slot_material(MaterialSlot { primitive: 0, ..ROOF }), Some(None));
}

#[test]
fn texture_import_isolates_material_users_even_on_an_exclusive_mesh() {
    for variant in [false, true] {
        let mut target = textured_inn();
        target.json["nodes"][1].as_object_mut().unwrap().remove("mesh");
        let wall = &mut target.json["meshes"][0]["primitives"][0];
        if variant {
            wall["material"] = json!(1);
            wall["extensions"] = json!({"KHR_materials_variants":{"mappings":[{"material":0,"variants":[0]}]}});
            target.json["extensionsUsed"].as_array_mut().unwrap().push(json!("KHR_materials_variants"));
            target.json["extensions"] = json!({"KHR_materials_variants":{"variants":[{"name":"阴天"}]}});
        }
        let next = replace(&reopen(&target), &library(), 2, Normal).unwrap();
        let json = &next.source_structure().json;
        assert_eq!(json["nodes"], target.json["nodes"]);
        assert_eq!(json["meshes"][0]["primitives"][0], target.json["meshes"][0]["primitives"][0]);
        assert_eq!(json["materials"][0], target.json["materials"][0]);
        assert_eq!(json["materials"][2]["normalTexture"], json!({"index":1,"texCoord":1,"scale":0.4}));
        assert_eq!(json["textures"][1], json!({"source":1}));
        assert_eq!(json["samplers"], target.json["samplers"]);
    }
}

#[test]
fn texture_import_keeps_material_referenced_by_opaque_data() {
    for case in ["extension", "declared", "used", "required", "interaction", "extras", "asset",
        "asset_extension", "material", "info", "peer", "primitive", "root_id", "asset_id", "graph_decl"] {
        let mut target = textured_inn();
        target.json["nodes"][1].as_object_mut().unwrap().remove("mesh");
        target.json["meshes"][0]["primitives"][0]["material"] = json!(1);
        match case {
            "root_id" => target.json["vendorMaterial"] = json!(0),
            "asset_id" => target.json["asset"]["vendorMaterial"] = json!(0),
            "graph_decl" => target.json["extensionsUsed"].as_array_mut().unwrap().push(json!("KHR_interactivity")),
            "extras" => target.json["extras"] = json!({"customMaterial":0}),
            "asset" => target.json["asset"]["extras"] = json!({"customMaterial":0}),
            "asset_extension" => target.json["asset"]["extensions"] = json!({"VENDOR_opaque":{"material":0}}),
            "used" => target.json["extensionsUsed"].as_array_mut().unwrap().push(json!("VENDOR_opaque")),
            "required" => target.json["extensionsRequired"] = json!(["VENDOR_opaque"]),
            "interaction" => target.json["extensions"] = json!({"KHR_interactivity":{"graphs":[{"material":0}]}}),
            "material" => target.json["materials"][0]["extras"]["customMaterial"] = json!(0),
            "info" => target.json["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"]["extras"] =
                json!({"customMaterial":0}),
            "peer" => target.json["materials"][1]["extensions"] = json!({"VENDOR_opaque":{"material":0}}),
            "primitive" => target.json["meshes"][0]["primitives"][0]["extensions"] =
                json!({"VENDOR_opaque":{"material":0}}),
            _ => {
                target.json["extensions"] = json!({"VENDOR_opaque":{"material":0}});
                if case == "declared" {
                    target.json["extensionsUsed"].as_array_mut().unwrap().push(json!("VENDOR_opaque"));
                    target.json["extensionsRequired"] = json!(["VENDOR_opaque"]);
                }
            }
        }
        let next = replace(&reopen(&target), &library(), 0, BaseColor).unwrap();
        assert_eq!(next.slot_material(ROOF), Some(Some(2)), "{case}");
        assert_eq!(next.source_structure().json["materials"][0], target.json["materials"][0]);
        let mut expected = target.json["materials"][0].clone();
        expected["pbrMetallicRoughness"]["baseColorTexture"]["index"] = json!(1);
        assert_eq!(next.source_structure().json["materials"][2], expected, "{case}");
        for key in ["extensions", "extensionsUsed", "extensionsRequired", "asset", "extras", "vendorMaterial"] {
            assert_eq!(next.source_structure().json[key], target.json[key]);
        }
    }
}

#[test]
fn texture_import_uses_the_renumbered_material_after_cleanup() {
    let source = library();
    let draft = import(&inn(true), &source, TILE, ROOF, false).unwrap();
    let compact = draft.preview_unused_resources(None, &AtomicBool::new(false)).unwrap().candidate.unwrap();
    let after = replace(&compact, &source, 1, BaseColor).unwrap();
    let result = reopen(after.source_structure());
    let json = &result.source_structure().json;
    let mut expected = compact.source_structure().json["materials"][1].clone();
    expected["pbrMetallicRoughness"]["baseColorTexture"]["index"] = json!(2);
    assert_eq!(json["materials"][1], expected);
    assert_eq!(result.material_count(), 2);
    assert_eq!(result.slot_material(ROOF), Some(Some(1)));
    assert_eq!(result.slot_material(MaterialSlot { node: 1, ..ROOF }), Some(Some(0)));
    assert_eq!(json["textures"][2], json!({"source":1,"sampler":2}));
    assert_eq!(json["samplers"][2], source.json["samplers"][1]);
}

#[test]
fn texture_import_cleanup_remaps_both_replaced_slots_and_keeps_the_wall_image_shared() {
    let cancel = AtomicBool::new(false);
    let source = library();
    let wall = MaterialSlot { primitive: 0, ..ROOF };
    let first = import(&inn(true), &source, TILE, ROOF, false).unwrap();
    let both = import(&first, &source, TILE, wall, false).unwrap();
    // 逆序替换屋顶两槽。原图 0 失去全部使用者，墙面仍用同图不同采样器。
    let factors = replace(&both, &source, 1, MetallicRoughness).unwrap();
    let draft = replace(&factors, &source, 0, BaseColor).unwrap();
    let mut roof = source.json["materials"][0].clone();
    roof["pbrMetallicRoughness"]["baseColorTexture"]["index"] = json!(3);
    roof["pbrMetallicRoughness"]["metallicRoughnessTexture"]["index"] = json!(2);
    let materials = json!([{"name":"青瓦"}, roof, source.json["materials"][0]]);
    drop(source);

    let report = draft.preview_unused_resources(None, &cancel).unwrap();
    assert_eq!(report.removed.iter().map(|r| (r.id.kind, r.id.index)).collect::<Vec<_>>(),
        [("materials", 1), ("textures", 0), ("textures", 1), ("images", 0)]);
    assert_eq!(report.renumbered.iter().map(|r| (r.id.kind, r.id.index, r.new_index)).collect::<Vec<_>>(), [
        ("materials", 2, Some(1)), ("materials", 3, Some(2)),
        ("textures", 2, Some(0)), ("textures", 3, Some(1)), ("textures", 4, Some(2)), ("textures", 5, Some(3)),
        ("images", 1, Some(0)), ("images", 2, Some(1)), ("images", 3, Some(2)),
    ]);
    let bytes = report.candidate.unwrap().encode().unwrap();
    let saved = AnimationDocument::from_glb_bytes(Path::new("inn.glb"), bytes).unwrap();
    for (slot, id) in [(ROOF, 1), (wall, 2)] {
        assert_eq!(saved.slot_material(slot), Some(Some(id)));
        assert_eq!(saved.slot_material(MaterialSlot { node: 1, ..slot }), Some(Some(0)));
    }

    // PNG 字节相同，核对图像的实际视图和纹理的采样器才能识别误合并。
    let before = draft.source_structure();
    let result = saved.source_structure();
    let json = &result.json;
    assert_eq!(json["materials"], materials);
    assert_eq!(json["textures"], json!([
        {"source":0,"sampler":2}, {"source":0,"sampler":3},
        {"source":1,"sampler":4}, {"source":2,"sampler":5}
    ]));
    assert_eq!(json["images"].as_array().unwrap().as_slice(), &before.json["images"].as_array().unwrap()[1..]);
    assert_eq!(json["samplers"][4], json["samplers"][1]);
    assert_eq!(json["samplers"][5], json["samplers"][0]);
    assert_ne!(json["samplers"][4], json["samplers"][5]);
    for key in ["nodes", "accessors", "bufferViews", "samplers"] {
        assert_eq!(json[key], before.json[key], "{key}");
    }
    assert_eq!(result.binary, before.binary);
    assert_eq!(result.resource_dependencies(&cancel).unwrap().get("images", 0).unwrap().users.len(), 2);
    assert!(saved.preview_unused_resources(None, &cancel).unwrap().candidate.is_none());
}

#[test]
fn texture_import_after_paint_preserves_the_canvas_and_source_geometry_stays_out() {
    let source = textured_inn();
    let png = library();
    let mut target = inn(false).source_structure().clone();
    target.paint_base_textures(0, 0, vec![(1, png.binary[..70].to_vec(), true)]).unwrap();
    let before = reopen(&target);
    let after = replace(&before, &source, 0, Normal).unwrap();
    let result = after.source_structure();
    let mut expected = target.json["materials"][0].clone();
    expected["normalTexture"] = json!({"index":1});
    assert_eq!(result.json["materials"], json!([expected]));
    assert_eq!(result.json["textures"][0], target.json["textures"][0]);
    assert_eq!(result.json["images"][0], target.json["images"][0]);
    assert!(result.binary.starts_with(&target.binary));
    for field in ["nodes", "meshes", "accessors"] {
        assert_eq!(result.json[field], target.json[field]);
    }
}

#[test]
fn texture_import_keeps_recipes_except_when_overriding_a_baked_output() {
    for (channel, maps, detached) in [
        (BaseColor, json!([null,null,null]), true),
        (Normal, json!([0,0,0]), false),
        (Occlusion, json!([0,0,0]), false),
        (MetallicRoughness, json!([null,null,0]), false),
        (MetallicRoughness, json!([0,null,null]), true),
        (MetallicRoughness, json!([null,0,null]), true),
        (Emissive, json!([0,0,null]), false),
        (Emissive, json!([null,null,0]), true),
    ] {
        let mut target = textured_inn();
        target.json["nodes"][1].as_object_mut().unwrap().remove("mesh");
        target.json["meshes"][0]["primitives"][0]["material"] = json!(1);
        let recipe = json!({"version":1,"base":0,"maps":maps,
            "nodes":[{"kind":"Color","color":[60,70,80],"inputs":[0,0],"amount":8}]});
        target.json["materials"][0]["extras"]["feathriseMaterialNodes"] = recipe.clone();
        let before = reopen(&target);
        let mut after = replace(&before, &library(), 0, channel).unwrap();
        let id = if detached { 2 } else { 0 };
        assert_eq!(after.slot_material(ROOF), Some(Some(id)));
        assert_eq!(after.material_nodes(0), Some(&recipe));
        assert_eq!(after.material_nodes(id), (!detached).then_some(&recipe));
        assert_eq!(after.source_structure().json["materials"][id]["extras"]["author"], "客栈");
        history(&before, &after).replay(&mut after, false).unwrap();
        assert_eq!(after.encode().unwrap(), before.encode().unwrap());
    }
}

#[test]
fn texture_import_checks_the_targets_base_uv_even_when_the_transform_overrides_it() {
    let source = library();
    let mut target = textured_inn();
    target.json["extensionsRequired"] = json!(["KHR_texture_transform"]);
    let next = replace(&reopen(&target), &source, 0, BaseColor).unwrap();
    assert_eq!(next.source_structure().json["extensionsRequired"], target.json["extensionsRequired"]);
    // 覆盖通道 UV1 始终有效。只查覆盖会漏掉 Bevy 仍会读取的基础 UV0。
    for accessor in [0, 9] {
        target.json["meshes"][0]["primitives"][ROOF.primitive]["attributes"]["TEXCOORD_0"] = json!(accessor);
        let doc = reopen(&target);
        let before = doc.encode().unwrap();
        let error = replace(&doc, &source, 0, BaseColor).unwrap_err();
        assert!(error.contains("TEXCOORD_0"), "{error}");
        assert_eq!(doc.encode().unwrap(), before);
        assert!(!doc.has_structure_draft());
    }
    let no_uv = inn_with_roof(json!({"POSITION":0}));
    assert!(replace(&no_uv, &source, 0, Normal).unwrap_err().contains("TEXCOORD_0"));
}

#[test]
fn texture_import_keeps_the_targets_optional_uv_fallback_even_when_required_at_source() {
    let mut source = library();
    source.json["extensionsUsed"] = json!(["KHR_texture_transform"]);
    source.json["extensionsRequired"] = json!(["KHR_texture_transform"]);
    source.json["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"]["extensions"] =
        json!({"KHR_texture_transform":{"texCoord":1}});
    let mut target = textured_inn();
    let path = "/materials/0/pbrMetallicRoughness/baseColorTexture";
    target.json.pointer_mut(path).unwrap().as_object_mut().unwrap().remove("texCoord");
    let after = replace(&reopen(&target), &source, 0, BaseColor).unwrap();
    assert!(after.source_structure().json.get("extensionsRequired").is_none());
    let mut expected = target.json.pointer(path).unwrap().clone();
    expected["index"] = json!(1);
    assert_eq!(after.source_structure().json["materials"][2]["pbrMetallicRoughness"]["baseColorTexture"], expected);

    // 目标有 UV1 变换且未写基础坐标，仍需检查默认 UV0。只缩短屋顶的 UV0 访问器。
    let mut short = target.json["accessors"][1].clone();
    short["count"] = json!(2);
    target.json["accessors"].as_array_mut().unwrap().push(short);
    target.json["meshes"][0]["primitives"][ROOF.primitive]["attributes"]["TEXCOORD_0"] = json!(2);
    let doc = reopen(&target);
    let before = doc.encode().unwrap();
    assert!(replace(&doc, &source, 0, BaseColor).unwrap_err().contains("TEXCOORD_0"));
    assert_eq!(doc.encode().unwrap(), before);
    assert!(!doc.has_structure_draft());
}

#[test]
fn texture_import_rejects_invalid_slots_uv_dependencies_and_cancellation_without_a_partial_edit() {
    let mut source = library();
    let doc = reopen(&textured_inn());
    let before = doc.encode().unwrap();
    let rejected = |source: &GlbStructure, item, slot, cancelled| {
        assert!(doc.edit_structure(|target| target.import_texture_slot(source, item, slot,
            BaseColor, Path::new("."), &AtomicBool::new(cancelled))).is_err());
        assert_eq!(doc.encode().unwrap(), before);
        assert!(!doc.has_structure_draft());
    };
    rejected(&source, TEXTURE, ROOF, true);
    rejected(&source, TILE, ROOF, false);
    rejected(&source, ContentItem { kind: ContentKind::Image, id: 0 }, ROOF, false);
    rejected(&source, ContentItem { id: 8, ..TEXTURE }, ROOF, false);
    rejected(&source, TEXTURE, MaterialSlot { node: 5, ..ROOF }, false);
    rejected(&source, TEXTURE, MaterialSlot { primitive: 2, ..ROOF }, false);
    let mut missing_uv = textured_inn();
    missing_uv.json["meshes"][0]["primitives"][1]["attributes"].as_object_mut().unwrap().remove("TEXCOORD_1");
    assert!(replace(&reopen(&missing_uv), &source, 0, BaseColor).unwrap_err().contains("UV"));
    for broken in [json!(3), json!({"baseColorTexture":1}), json!({"baseColorTexture":{"index":99}})] {
        let mut target = textured_inn();
        target.json["materials"][0]["pbrMetallicRoughness"] = broken;
        let before = target.encode().unwrap();
        assert!(target.import_texture_slot(&source, TEXTURE, ROOF, BaseColor, Path::new("."),
            &AtomicBool::new(false)).is_err());
        assert_eq!(target.encode().unwrap(), before);
    }
    source.json["textures"][0]["source"] = json!(9);
    rejected(&source, TEXTURE, ROOF, false);
}

// 用已有夹具的 0、1 秒两个 VEC3 键驱动自发光，保留另一条共用采样器的位置通道。
const LIT: MaterialSlot = MaterialSlot { node: 1, primitive: 0 };

fn animated_material(case: &str) -> AnimationDocument {
    let source = animated_mesh();
    let mut file = source.json;
    file["extensionsUsed"] = json!(["KHR_animation_pointer"]);
    file["materials"][0]["emissiveFactor"] = json!([0., 0., 0.]);
    file["animations"][0]["channels"][0]["target"] = json!({"path":"pointer",
        "extensions":{"KHR_animation_pointer":{"pointer":"/materials/0/emissiveFactor"}}});
    if case != "instance" { file["nodes"][2].as_object_mut().unwrap().remove("mesh"); }
    if case == "primitive" {
        let primitives = file["meshes"][0]["primitives"].as_array_mut().unwrap();
        primitives.push(primitives[0].clone());
    } else if case == "recipe" {
        file["materials"][0]["extras"]["feathriseMaterialNodes"] = json!({
            "version":1,"base":0,"maps":[null,null,null],
            "nodes":[{"kind":"Color","color":[60,70,80],"inputs":[0,0],"amount":8}]});
    }
    // 新建正常 GLB，去掉 animated_mesh 专用于其他测试的私有块。
    document("lit.glb", file, &source.binary)
}

fn replace_lit(doc: &AnimationDocument) -> Result<AnimationDocument, String> {
    doc.edit_structure(|target| target.import_texture_slot(&library(), TEXTURE, LIT, BaseColor,
        Path::new("."), &AtomicBool::new(false)))
}

#[test]
fn texture_import_cleanup_preserves_the_material_pointer_through_save_and_reedit() {
    let cancel = AtomicBool::new(false);
    let field = "/animations/0/channels/0/target/extensions/KHR_animation_pointer/pointer";
    for case in ["exclusive", "instance", "primitive", "recipe"] {
        let dir = crate::data::tests::TemporaryDirectory::new();
        let path = dir.0.join("lit.glb");
        // 插入闲置材质，让清理必须同时重排图元和指针。原夹具就是改号后的预期动画。
        let expected = animated_material(case);
        let mut target = expected.source_structure().clone();
        target.json["materials"].as_array_mut().unwrap().insert(0, json!({"name":"闲置"}));
        for primitive in target.json["meshes"][0]["primitives"].as_array_mut().unwrap() {
            primitive["material"] = json!(1);
        }
        *target.json.pointer_mut(field).unwrap() = json!("/materials/1/emissiveFactor");
        std::fs::write(&path, target.encode().unwrap()).unwrap();
        let original = AnimationDocument::load(&path).unwrap();
        let compact = |doc: &AnimationDocument| {
            doc.preview_unused_resources(Some(&dir.0), &cancel).unwrap().candidate.unwrap()
        };
        let cleaned = compact(&original);
        let candidate = if case == "exclusive" {
            let replaced = replace_lit(&original).unwrap();
            assert_eq!(replaced.slot_material(LIT), Some(Some(1)));
            let forward = compact(&replaced);
            let reverse = compact(&replace_lit(&cleaned).unwrap());
            assert_eq!(forward.source_structure().json, reverse.source_structure().json);
            assert_eq!(forward.source_structure().binary, reverse.source_structure().binary);
            forward
        } else {
            assert!(replace_lit(&cleaned).unwrap_err().contains("动画"), "{case}");
            cleaned
        };
        let mut saved = candidate.save_rebased(&path).unwrap();
        let reopened = AnimationDocument::load(&path).unwrap();
        let animations = &expected.source_structure().json["animations"];
        assert_eq!(&reopened.source_structure().json["animations"], animations);
        assert_eq!(reopened.slot_material(LIT), Some(Some(0)));
        if case != "exclusive" {
            assert!(replace_lit(&reopened).unwrap_err().contains("动画"), "{case}");
            assert_eq!(reopened.source_structure().json, expected.source_structure().json);
            continue;
        }

        // 再编辑共用采样器的可写轨，保留只读指针的新材质号及其原采样器。
        saved.clips[0].name = "改号后".into();
        saved.clips[0].channels[0].insert_key(1., vec![2., 3., 4.]).unwrap();
        saved.save(&path).unwrap();
        let edited = AnimationDocument::load(&path).unwrap();
        let json = &edited.source_structure().json;
        let anim = &json["animations"][0];
        assert_eq!(anim["name"], "改号后");
        assert_eq!(anim["channels"].as_array().unwrap().len(), 2);
        assert_eq!(anim["channels"][0], animations[0]["channels"][0]);
        assert_eq!(anim["samplers"][0], animations[0]["samplers"][0]);
        assert_ne!(anim["channels"][1]["sampler"], 0);
        assert_eq!(edited.clips[0].channels[0].keys[1].value, [2., 3., 4.]);
        assert_eq!(edited.slot_material(LIT), Some(Some(0)));
        assert_eq!(json["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"]["index"], 0);
        assert_eq!(json["textures"], json!([{"source":0,"sampler":0}]));
        assert!(json["images"][0]["bufferView"].is_u64());
        assert!(edited.preview_unused_resources(Some(&dir.0), &cancel).unwrap().candidate.is_none());
    }
}

#[test]
fn texture_import_preserves_the_exclusive_material_animation_target_after_reopen() {
    let before = animated_material("exclusive");
    let source = before.source_structure();
    let deps = source.resource_dependencies(&AtomicBool::new(false)).unwrap();
    assert!(deps.issues.is_empty(), "{:?}", deps.issues);
    let users = &deps.get("materials", 0).unwrap().users;
    assert_eq!(users.len(), 2);
    assert!(users.iter().any(|u| u.owner.kind == "animations"));
    let next = replace_lit(&before).unwrap();
    let mut saved = AnimationDocument::from_glb_bytes(Path::new("lit.glb"), next.encode().unwrap()).unwrap();
    // 字节中仍有轨道不能证明图元继续受它驱动，必须同时核对材质号和目标路径。
    assert_eq!(saved.slot_material(LIT), Some(Some(0)));
    let mut expected = source.json["materials"].clone();
    expected[0]["pbrMetallicRoughness"]["baseColorTexture"]["index"] = json!(1);
    assert_eq!(saved.source_structure().json["materials"], expected);
    assert_eq!(saved.source_structure().json["animations"], source.json["animations"]);
    // 再次编辑可写通道时，不能截断只读指针或覆盖它仍引用的共享采样器。
    saved.clips[0].name = "修订".into();
    saved.clips[0].channels[0].insert_key(1., vec![2., 3., 4.]).unwrap();
    let edited = AnimationDocument::from_glb_bytes(Path::new("lit.glb"), saved.encode().unwrap()).unwrap();
    let animation = &edited.source_structure().json["animations"][0];
    assert_eq!(edited.clips[0].channels[0].keys[1].value, [2., 3., 4.]);
    assert_eq!(animation["name"], "修订");
    assert_eq!(animation["channels"][0], source.json["animations"][0]["channels"][0]);
    assert_eq!(animation["samplers"][0], source.json["animations"][0]["samplers"][0]);
    assert_eq!(edited.slot_material(LIT), Some(Some(0)));
}

#[test]
fn texture_import_allows_a_pointer_bound_default_when_a_variant_uses_another_material() {
    // 变体使用材质 2，材质 1 闲置。清理改号只调整变体，不能据此把独占的材质 0 判成共享。
    let mut target = animated_material("exclusive").source_structure().clone();
    target.json["materials"].as_array_mut().unwrap().extend([json!({"name":"闲置"}), json!({"name":"阴天"})]);
    target.json["extensionsUsed"].as_array_mut().unwrap().push(json!("KHR_materials_variants"));
    target.json["extensions"] = json!({"KHR_materials_variants":{"variants":[{"name":"阴天"}]}});
    target.json["meshes"][0]["primitives"][0]["extensions"] =
        json!({"KHR_materials_variants":{"mappings":[{"material":2,"variants":[0]}]}});
    let cancel = AtomicBool::new(false);
    let cleaned = reopen(&target).preview_unused_resources(None, &cancel).unwrap().candidate.unwrap();
    let before = cleaned.source_structure();
    let deps = before.resource_dependencies(&cancel).unwrap();
    assert!(deps.issues.is_empty(), "{:?}", deps.issues);
    assert_eq!(deps.get("materials", 0).unwrap().users.len(), 2);
    let mapping = "/meshes/0/primitives/0/extensions/KHR_materials_variants/mappings/0/material";
    assert_eq!(before.json.pointer(mapping).and_then(Value::as_u64), Some(1));
    let next = replace_lit(&cleaned).unwrap();
    let after = &next.source_structure().json;
    assert_eq!(next.slot_material(LIT), Some(Some(0)));
    assert_eq!(after["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"]["index"], 1);
    assert_eq!(after["materials"][1], before.json["materials"][1]);
    for key in ["meshes", "extensions", "animations"] {
        assert_eq!(after[key], before.json[key]);
    }
}

#[test]
fn texture_import_refuses_to_strand_material_animation_when_a_copy_is_required() {
    for case in ["instance", "primitive", "recipe"] {
        let doc = animated_material(case);
        let before = doc.encode().unwrap();
        let error = replace_lit(&doc).unwrap_err();
        assert!(error.contains("动画") || error.contains("KHR_animation_pointer"), "{case}: {error}");
        assert_eq!(doc.encode().unwrap(), before);
        assert!(!doc.has_structure_draft());
    }
}
