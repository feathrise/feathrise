//! 通过完整文档候选写入目标。先重映射来源编号，再写指定的实例槽。

use super::*;
use crate::data::{ContentItem, ContentKind, MaterialSlot};
use crate::resources::Edit;
use std::sync::atomic::AtomicBool;

#[path = "texture_import.rs"]
mod texture_import;

const ROOF: MaterialSlot = MaterialSlot { node: 0, primitive: 1 };
const TILE: ContentItem = ContentItem { kind: ContentKind::Material, id: 0 };

fn document(name: &str, json: Value, binary: &[u8]) -> AnimationDocument {
    let bytes = encode_chunks(&[Chunk { kind: JSON_CHUNK, bytes: Arc::default() }], &json, binary).unwrap();
    AnimationDocument::from_glb_bytes(Path::new(name), bytes).unwrap()
}

fn inn(local: bool) -> AnimationDocument {
    let mut primitive = json!({"attributes":{"POSITION":0,"TEXCOORD_0":1}});
    if local { primitive["material"] = json!(0); }
    let mut file = json!({
        "asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0,1]}],
        "nodes":[{"mesh":0,"name":"客栈"},{"mesh":0,"name":"分店"}],
        "meshes":[{"primitives":[primitive,primitive]}],
        "buffers":[{"byteLength":60}],"bufferViews":[{"buffer":0,"byteLength":36},{"buffer":0,"byteOffset":36,"byteLength":24}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]},
                     {"bufferView":1,"componentType":5126,"count":3,"type":"VEC2"}]
    });
    if local { file["materials"] = json!([{"name":"青瓦"},{"name":"原墙面"}]); }
    let values = [0_f32,0.,0., 1.,0.,0., 0.,1.,0., 0.,0.,1.,0.,0.,1.];
    document("inn.glb", file, &values.into_iter().flat_map(f32::to_le_bytes).collect::<Vec<_>>())
}

fn library() -> GlbStructure {
    // 1×1 RGBA PNG，颜色与金粗纹理共用图像，采样器不同。
    const PNG: &[u8] = &[137,80,78,71,13,10,26,10,0,0,0,13,73,72,68,82,0,0,0,1,0,0,0,1,8,6,0,0,0,31,21,196,137,0,0,0,13,73,68,65,84,120,156,99,80,110,152,255,31,0,4,78,2,66,236,7,34,80,0,0,0,0,73,69,78,68,174,66,96,130];
    let doc = document("tiles.glb", json!({
        "asset":{"version":"2.0"},
        "buffers":[{"byteLength":PNG.len()}],"bufferViews":[{"buffer":0,"byteLength":PNG.len()}],
        "images":[{"mimeType":"image/png","bufferView":0}],
        "samplers":[{"magFilter":9728,"wrapS":10497},{"magFilter":9729,"wrapS":33071}],
        "textures":[{"source":0,"sampler":0},{"source":0,"sampler":1},{"source":0}],
        "materials":[{"name":"青瓦","doubleSided":true,"pbrMetallicRoughness":{
            "baseColorTexture":{"index":0},"metallicRoughnessTexture":{"index":1},
            "metallicFactor":0.21,"roughnessFactor":0.73
        }},{"name":"不应导入"}]
    }), PNG);
    doc.structure_snapshot().unwrap().as_ref().clone()
}

fn import(doc: &AnimationDocument, source: &GlbStructure, item: ContentItem, slot: MaterialSlot, cancel: bool)
    -> Result<AnimationDocument, String>
{
    doc.edit_structure(|target| target.import_material_slot(source, item, slot, Path::new("."), &AtomicBool::new(cancel)))
}

fn inn_with_roof(attributes: Value) -> AnimationDocument {
    let doc = inn(true);
    let glb = doc.source_structure();
    let mut json = glb.json.clone();
    // 墙面始终保留 UV0，不能用旁边图元的属性替代所选屋顶。
    json["meshes"][0]["primitives"][ROOF.primitive]["attributes"] = attributes;
    document("inn.glb", json, &glb.binary)
}

fn reject_uv(doc: &AnimationDocument, source: &GlbStructure) {
    let before = doc.encode().unwrap();
    assert!(import(doc, source, TILE, ROOF, false).is_err(), "不兼容的 UV 生成了导入候选");
    assert!(!doc.has_structure_draft());
    assert_eq!(doc.encode().unwrap(), before);
}

#[test]
fn material_import_uv_checks_default_accessor_only_for_textured_materials() {
    let source = library();
    let doc = inn_with_roof(json!({"POSITION":0}));
    let plain = ContentItem { id: 1, ..TILE };
    let next = import(&doc, &source, plain, ROOF, false).unwrap();
    assert_eq!(next.slot_material(ROOF), Some(Some(2)));
    assert_eq!(next.slot_material(MaterialSlot { node: 1, ..ROOF }), Some(Some(0)));
    reject_uv(&doc, &source);
    // 纯色材质已让客栈独占新网格，失败重试同样不能改写其引用或分店原网格。
    let saved = AnimationDocument::from_glb_bytes(Path::new("inn.glb"), next.encode().unwrap()).unwrap();
    reject_uv(&saved, &source);
    for accessor in [0, 9] { // 0 指向 POSITION 的 VEC3，9 越界。
        reject_uv(&inn_with_roof(json!({"POSITION":0,"TEXCOORD_0":accessor})), &source);
    }
}

#[test]
fn material_import_uv_validates_the_referenced_data_and_accepts_quantized_coordinates() {
    let source = library();
    let target = inn(true);
    let glb = target.source_structure();
    // 保持属性号和 VEC2 类型正确，分别损坏计数、缓冲视图和分量声明。
    for (path, invalid) in [
        ("/accessors/1/count", 2),
        ("/accessors/1/bufferView", 99),
        ("/bufferViews/1/byteLength", 16),
        ("/accessors/1/componentType", 5125),
        ("/accessors/1/componentType", 5123),
    ] {
        let mut file = glb.json.clone();
        *file.pointer_mut(path).unwrap() = json!(invalid);
        reject_uv(&document("inn.glb", file, &glb.binary), &source);
    }
    let mut file = glb.json.clone();
    file["accessors"][1]["componentType"] = json!(5123);
    file["accessors"][1]["normalized"] = json!(true);
    import(&document("inn.glb", file.clone(), &glb.binary), &source, TILE, ROOF, false).unwrap();
    file["extensionsUsed"] = json!(["KHR_mesh_quantization"]);
    file["extensionsRequired"] = json!(["KHR_mesh_quantization"]);
    file["accessors"][1]["componentType"] = json!(5122);
    file["accessors"][1]["normalized"] = json!(false);
    import(&document("inn.glb", file, &glb.binary), &source, TILE, ROOF, false).unwrap();
}

#[test]
fn material_import_uv_checks_each_texture_including_material_extensions() {
    let mut source = library();
    let doc = inn(true);
    let both = inn_with_roof(json!({"POSITION":0,"TEXCOORD_0":1,"TEXCOORD_1":1}));
    // 基础色仍用 UV0；第二张纹理和扩展各自声明的坐标也必须满足。
    source.json["materials"][0]["pbrMetallicRoughness"]["metallicRoughnessTexture"]["texCoord"] = json!(1);
    reject_uv(&doc, &source);
    import(&both, &source, TILE, ROOF, false).unwrap();
    source.json["materials"][0]["pbrMetallicRoughness"]["metallicRoughnessTexture"]["texCoord"] = json!(0);
    // 金粗和清漆共用纹理 1，清漆单独使用 UV1。按纹理编号跳过重复项会漏查。
    source.json["extensionsUsed"] = json!(["KHR_materials_clearcoat"]);
    source.json["materials"][0]["extensions"] = json!({"KHR_materials_clearcoat":{
        "clearcoatTexture":{"index":1,"texCoord":1}
    }});
    reject_uv(&doc, &source);
    let next = import(&both, &source, TILE, ROOF, false).unwrap();
    assert_eq!(next.source_structure().json["materials"][2], source.json["materials"][0]);
}

#[test]
fn material_import_uv_checks_explicit_texcoord_even_with_required_transform() {
    let doc = inn(true);
    let mut source = library();
    source.json["extensionsUsed"] = json!(["KHR_texture_transform"]);
    let path = "/materials/0/pbrMetallicRoughness/baseColorTexture";
    let info = source.json.pointer_mut(path).unwrap();
    info["texCoord"] = json!(1);
    info["extensions"] = json!({"KHR_texture_transform":{"texCoord":0}});
    reject_uv(&doc, &source);
    // 即使扩展必需，Bevy 0.20.1 仍按基础 texCoord 选通道，Khronos 也检查显式引用。
    source.json["extensionsRequired"] = json!(["KHR_texture_transform"]);
    reject_uv(&doc, &source);
    let both = inn_with_roof(json!({"POSITION":0,"TEXCOORD_0":1,"TEXCOORD_1":1}));
    let next = import(&both, &source, TILE, ROOF, false).unwrap();
    assert_eq!(next.source_structure().json["extensionsRequired"], source.json["extensionsRequired"]);
    assert_eq!(next.source_structure().json["materials"][2], source.json["materials"][0]);
    source.json.pointer_mut(path).unwrap()["extensions"] = json!({"KHR_texture_transform":{"offset":[0.1,0.2]}});
    reject_uv(&doc, &source);
    let info = source.json.pointer_mut(path).unwrap();
    info["texCoord"] = json!(0);
    info["extensions"] = json!({"KHR_texture_transform":{"texCoord":1}});
    reject_uv(&doc, &source);
    source.json.as_object_mut().unwrap().remove("extensionsRequired");
    reject_uv(&doc, &source);
}

#[test]
fn material_import_reopens_only_one_instance_even_with_default_material_or_equal_indices() {
    for local in [false, true] {
        let doc = inn(local);
        let source = library();
        let original = source.encode().unwrap();
        let before = doc.structure_snapshot().unwrap();
        let old = local.then_some(0);
        assert!(doc.can_replace_material(0));
        assert!(!doc.can_replace_material(2));
        assert_eq!(doc.slot_material(ROOF), Some(old));
        assert!(doc.plan_material(ROOF, 0).is_err());
        let next = import(&doc, &source, TILE, ROOF, false).unwrap();
        let moved = doc.material_count();
        assert_eq!(next.disk_bytes(), doc.disk_bytes());
        assert_eq!(next.slot_material(ROOF), Some(Some(moved)));
        let saved = AnimationDocument::from_glb_bytes(Path::new("inn.glb"), next.encode().unwrap()).unwrap();
        let result = saved.structure_snapshot().unwrap();
        let json = &result.json;
        assert_eq!(saved.slot_material(ROOF), Some(Some(moved)));
        assert_eq!(saved.slot_material(MaterialSlot { node: 1, ..ROOF }), Some(old));
        assert_eq!(saved.slot_material(MaterialSlot { primitive: 0, ..ROOF }), Some(old));
        assert_eq!(json["nodes"][0]["mesh"], 1);
        assert_eq!(json["nodes"][1], before.json["nodes"][1]);
        assert_eq!(json["meshes"][0], before.json["meshes"][0]);
        assert_eq!(json["accessors"], before.json["accessors"]);
        assert_eq!(json["materials"][moved], source.json["materials"][0]);
        assert_eq!(saved.material_count(), moved + 1);
        assert_eq!(json["textures"], json!([{"source":0,"sampler":0},{"source":0,"sampler":1}]));
        assert_eq!(json["samplers"], source.json["samplers"]);
        assert_eq!(json["images"].as_array().unwrap().len(), 1);
        assert!(result.binary.starts_with(&before.binary));
        let view = &json["bufferViews"][json["images"][0]["bufferView"].as_u64().unwrap() as usize];
        let offset = view["byteOffset"].as_u64().unwrap() as usize;
        let count = view["byteLength"].as_u64().unwrap() as usize;
        assert_eq!(count, 70);
        assert_eq!(&result.binary[offset..offset+count], &source.binary[..count]);
        assert_eq!(source.encode().unwrap(), original);
        assert_eq!(doc.slot_material(ROOF), Some(old));
    }
}

#[test]
fn material_import_ignores_source_geometry_preserves_local_draft_and_appends_per_operation() {
    let mut doc = inn(true);
    let wall = MaterialSlot { primitive: 0, ..ROOF };
    Edit::MaterialSlot(doc.plan_material(wall, 1).unwrap()).apply(&mut doc, true).unwrap();
    let source = inn(true).structure_snapshot().unwrap();
    let first = import(&doc, &source, TILE, ROOF, false).unwrap();
    let next = import(&first, &source, TILE, ROOF, false).unwrap();
    let after = next.structure_snapshot().unwrap();
    assert_eq!(next.slot_material(wall), Some(Some(1)));
    assert_eq!(first.slot_material(ROOF), Some(Some(2)));
    assert_eq!(next.slot_material(ROOF), Some(Some(3)));
    assert_eq!(doc.slot_material(ROOF), Some(Some(0)));
    for key in ["nodes", "meshes", "accessors", "bufferViews"] {
        assert_eq!(after.json[key].as_array().unwrap().len(), 2, "{key}");
    }
    assert_eq!(after.binary, source.binary);
}

#[test]
fn material_import_survives_cleanup_renumbering_without_changing_the_shared_inn() {
    let draft = import(&inn(true), &library(), TILE, ROOF, false).unwrap();
    let cancel = AtomicBool::new(false);
    let preview = draft.preview_unused_resources(None, &cancel).unwrap();
    assert_eq!(preview.removed.len(), 1);
    assert_eq!((preview.removed[0].id.kind, preview.removed[0].id.index), ("materials", 1));
    let compact = preview.candidate.unwrap();
    assert_eq!(draft.slot_material(ROOF), Some(Some(2)));
    assert_eq!(compact.slot_material(ROOF), Some(Some(1)));
    assert_eq!(compact.slot_material(MaterialSlot { node: 1, ..ROOF }), Some(Some(0)));
    let glb = compact.source_structure();
    assert_eq!(glb.json["textures"], json!([{"source":0,"sampler":0},{"source":0,"sampler":1}]));
    let data = glb.resource_dependencies(&cancel).unwrap();
    assert!(data.issues.is_empty(), "{:?}", data.issues);
    assert_eq!(data.get("images", 0).unwrap().users.len(), 2);
    for id in 0..2 {
        assert_eq!(data.get("textures", id).unwrap().users.len(), 1);
    }
}

#[test]
fn material_import_rename_rejects_a_stale_preview_when_cleanup_reuses_a_same_named_slot() {
    use crate::{
        host::AnimationProjectIdentity,
        resources::{AnimationEditorState, Session, StructureOrigin, TransferFile, TransferWork},
    };

    let cancel = AtomicBool::new(false);
    let source = library();
    let wall = MaterialSlot { primitive: 0, ..ROOF };
    let first = import(&inn(true), &source, TILE, ROOF, false).unwrap();
    let mut session = Session::new(import(&first, &source, TILE, wall, false).unwrap());
    let original = session.document.clone();
    let path = original.source_path().to_owned();
    let work = Arc::new(TransferWork {
        project: AnimationProjectIdentity { asset_root: Default::default(), context: None },
        target: TransferFile::capture(1, &path, &session),
        model: (None, None), live_source: None, cancel: Default::default(),
    });
    let preview = |doc: &AnimationDocument, id| {
        let items = [ContentItem { id, ..TILE }, ContentItem { kind: ContentKind::Texture, id: 0 }];
        let rows = doc.preview_content_renames(&items, |item, old| {
            if item.kind == ContentKind::Material { format!("屋顶{old}") } else { "屋顶底色".into() }
        }, &cancel).unwrap();
        assert_eq!(rows[0].old_name, "青瓦");
        assert!(rows.iter().all(|row| row.conflict.is_none()));
        rows
    };
    assert_eq!(original.slot_material(ROOF), Some(Some(2)));
    let rows = preview(&original, 2);
    let renamed = original.rename_content(&rows, &cancel).unwrap();
    let rename_first = renamed.preview_unused_resources(None, &cancel).unwrap().candidate.unwrap();

    // 未用材质 1 消失后，屋顶 2→1、墙面 3→2。旧编号和原名仍同时命中，必须由文档版本挡住。
    let compact = original.preview_unused_resources(None, &cancel).unwrap().candidate.unwrap();
    assert_eq!(compact.slot_material(ROOF), Some(Some(1)));
    assert_eq!(compact.slot_material(wall), Some(Some(2)));
    assert_eq!(compact.material_name(2), Some(rows[0].old_name.as_str()));
    session.document = compact.clone();
    let mut state = AnimationEditorState::default();
    state.active = Some(path.clone());
    state.sessions.insert(path.clone(), session);
    assert!(state.can_freeze_transfer(&path));
    let token = work.cancel.clone();
    let error = state.queue_local_document_edit(work, StructureOrigin::BatchRename, 1, move |doc| {
        doc.rename_content(&rows, &token).map(|next| Some(Arc::new(next)))
    }).unwrap_err();
    assert!(error.contains("已变化"), "{error}");
    assert!(!state.busy() && state.current().unwrap().history.is_empty());
    assert!(Arc::ptr_eq(&state.current().unwrap().document, &compact));

    // 重新预览只改屋顶及其基础色纹理。整份结果应与先改名再清理一致，分店与墙面均保留原名。
    let fresh = compact.rename_content(&preview(&compact, 1), &cancel).unwrap();
    let bytes = fresh.encode().unwrap();
    assert_eq!(bytes, rename_first.encode().unwrap());
    let saved = AnimationDocument::from_glb_bytes(&path, bytes).unwrap();
    let mut expected = compact.source_structure().json.clone();
    expected["materials"][1]["name"] = json!("屋顶青瓦");
    expected["textures"][0]["name"] = json!("屋顶底色");
    assert_eq!(saved.source_structure().json, expected);
    assert_eq!(saved.source_structure().binary, original.source_structure().binary);
    assert_eq!(saved.slot_material(MaterialSlot { node: 1, ..ROOF }), Some(Some(0)));
    assert_eq!(original.material_name(2), Some("青瓦"));
    assert_eq!(source.json["materials"][0]["name"], "青瓦");
}

#[test]
fn material_import_never_uses_an_old_mesh_index_to_claim_another_instance() {
    use crate::resources::{AnimationDocumentVersion, Session, StructureOrigin};
    let mut session = Session::new(inn(true));
    let before = session.document.clone();
    session.material_target = Some((AnimationDocumentVersion::capture(&session), ROOF));
    assert_eq!(session.projected_material_slot(0, 1), Some(ROOF));
    let after = Arc::new(import(&before, &library(), TILE, ROOF, false).unwrap());
    session.history.push(Edit::Structure { before, after: after.clone(), origin: StructureOrigin::MaterialImport });
    session.cursor = 1;
    session.document = after;
    assert_eq!(session.projected_material_slot(0, 1), None);
    session.material_target = Some((AnimationDocumentVersion::capture(&session), ROOF));
    assert_eq!(session.projected_material_slot(1, 1), Some(ROOF));
    assert_eq!(session.projected_material_slot(0, 1), None, "未保存的分店仍使用原网格");
    assert_eq!(session.projected_material_slot(1, 0), None);
    session.material_target = None;
    assert_eq!(session.projected_material_slot(0, 1), None);
    let peer = MaterialSlot { node: 1, ..ROOF };
    session.material_target = Some((AnimationDocumentVersion::capture(&session), peer));
    assert_eq!(session.projected_material_slot(0, 1), Some(peer));
    assert_eq!(session.projected_material_slot(1, 1), None);
}

#[test]
fn material_import_rejects_stale_slots_invalid_dependencies_and_cancellation_as_one_edit() {
    let doc = inn(false);
    let before = doc.encode().unwrap();
    let mut source = library();
    assert!(import(&doc, &source, TILE, ROOF, true).is_err());
    assert!(import(&doc, &source, ContentItem { kind: ContentKind::Texture, id: 0 }, ROOF, false).is_err());
    assert!(import(&doc, &source, ContentItem { id: 7, ..TILE }, ROOF, false).is_err());
    for slot in [MaterialSlot { node: 7, ..ROOF }, MaterialSlot { primitive: 2, ..ROOF }] {
        assert!(import(&doc, &source, TILE, slot, false).is_err());
    }
    source.json["textures"][1]["source"] = json!(9);
    assert!(import(&doc, &source, TILE, ROOF, false).is_err());
    assert_eq!(doc.encode().unwrap(), before);
    assert!(!doc.has_structure_draft());
    assert_eq!(doc.slot_material(ROOF), Some(None));
}
