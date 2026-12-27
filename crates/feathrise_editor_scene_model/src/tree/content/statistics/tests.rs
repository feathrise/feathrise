//! 数字由手工装配的目录推导。真实带 BIN、UV、共享图片和采样器的文件见工程浏览器窗口夹具。

use super::*;
use serde_json::{Value, json};
use std::{io::Read, sync::atomic::Ordering};

fn fixture() -> Value {
    json!({
        "asset":{"version":"2.0"},
        "scenes":[{"nodes":[0,1,2,3,4]},{"nodes":[0]}],
        "nodes":[{"mesh":0,"skin":0},{"mesh":0,"skin":1},{"mesh":1},{},{}],
        "accessors":[
            {"count":4,"componentType":5126,"type":"VEC3"},
            {"count":6,"componentType":5123,"type":"SCALAR"},
            {"count":6,"componentType":5126,"type":"VEC3"},
            {"count":2,"componentType":5126,"type":"SCALAR","max":[1]},
            {"count":2,"componentType":5126,"type":"VEC3"}
        ],
        "meshes":[
            {"primitives":[
                {"attributes":{"POSITION":0},"indices":1,"material":0},
                {"attributes":{"POSITION":0},"mode":5,"material":0},
                {"attributes":{"POSITION":0},"mode":0}
            ]},
            {"primitives":[
                {"attributes":{"POSITION":0},"mode":6},
                {"attributes":{"POSITION":0},"mode":2},
                {"attributes":{"POSITION":0},"mode":3},
                {"attributes":{"POSITION":0},"mode":1}
            ]},
            {"primitives":[{"attributes":{"POSITION":2},"material":1}]}
        ],
        "skins":[{"joints":[3,4]},{"joints":[4]}],
        "animations":[{"name":"A","channels":[{"sampler":0,"target":{"node":3,"path":"translation"}}],
            "samplers":[{"input":3,"output":4}]}],
        "materials":[
            {"name":"M","pbrMetallicRoughness":{"baseColorTexture":{"index":0}},"normalTexture":{"index":0}},
            {"name":"M","extensions":{"KHR_materials_clearcoat":{"clearcoatTexture":{"index":1}}}}
        ],
        "textures":[{"source":0,"sampler":0,"extensions":{"KHR_texture_basisu":{"source":1}}},
            {"source":0,"sampler":1}],
        "images":[{"uri":"color.png"},{"uri":"compressed.ktx2"}],"samplers":[{},{}]
    })
}

fn analyze(value: &Value) -> Result<ModelStatistics, String> {
    model_statistics(&serde_json::to_vec(value).unwrap(), None, &AtomicBool::new(false))
}

#[test]
fn statistics_count_once_by_source_number_and_expand_only_by_node() {
    let source = fixture();
    let s = analyze(&source).unwrap();
    assert_eq!((s.scenes, s.nodes, s.meshes, s.mesh_nodes, s.shared_meshes, s.unused_meshes), (2,5,3,3,1,1));
    assert_eq!((s.skins, s.skinned_nodes, s.joints, s.clips, s.channels), (2,2,2,1,1));
    assert_eq!(s.position_vertices, 10, "七个图元复用同一组四个位置，未挂接网格另有六个");
    assert_eq!(s.definitions, Geometry {
        primitives: 8, indexed: 1, vertices: 34, indices: 6, triangles: 8, lines: 9, points: 4,
    });
    assert_eq!(s.instances, Geometry {
        primitives: 10, indexed: 2, vertices: 40, indices: 12, triangles: 10, lines: 9, points: 8,
    });
    assert_eq!(s.largest_mesh, Some((0, 8)));
    let expected = Usage { total: 2, referenced: 2, shared: 1, references: 3 };
    assert_eq!(s.materials, expected);
    assert_eq!(s.textures, expected);
    assert_eq!(s.images, expected);
}

#[test]
fn statistics_never_treat_draft_or_equal_length_json_as_the_saved_directory() {
    let cancel = AtomicBool::new(false);
    let mut source = fixture();
    let bytes = serde_json::to_vec(&source).unwrap();
    let tree = super::super::decode(&bytes, &cancel).unwrap();
    let cache = tree.disk_summary.as_deref().unwrap();
    let saved = model_statistics(&bytes, Some(cache), &cancel).unwrap();
    assert_eq!(saved, analyze(&source).unwrap());
    let mut draft = feathrise_editor_animation_model::data::tests::test_document();
    draft.clips.clear();
    let overlay = super::super::decode_with_draft(&bytes, Some(&draft), &cancel).unwrap();
    assert!(overlay.details.clips.is_empty());
    assert_eq!(model_statistics(&bytes, overlay.disk_summary.as_deref(), &cancel).unwrap().clips, 1);
    source["nodes"][1]["mesh"] = json!(1);
    let changed = serde_json::to_vec(&source).unwrap();
    assert_eq!(changed.len(), bytes.len());
    let next = model_statistics(&changed, Some(cache), &cancel).unwrap();
    assert_eq!(next.instances.triangles, 8);
    assert_ne!(saved, next);
    assert!(super::super::from_json(&source, None, &cancel).unwrap().disk_summary.is_none());
    assert_eq!(model_statistics(&bytes, Some(cache), &cancel).unwrap(), saved);
}

#[test]
fn statistics_resource_only_files_keep_unused_definitions() {
    let s = analyze(&json!({"materials":[{"normalTexture":{"index":0}},{}],
        "textures":[{"source":0}],"images":[{"uri":"unread.png"}]})).unwrap();
    assert_eq!(s.definitions, Geometry::default());
    assert_eq!(s.instances, Geometry::default());
    assert_eq!((s.materials.total, s.materials.referenced, s.textures.references, s.images.references), (2,0,1,1));
    assert_eq!(s.largest_mesh, None);
}

#[test]
fn statistics_bad_references_abort_with_the_owner_and_field() {
    for (pointer, value, field) in [
        ("/nodes/1/mesh", 99, "nodes[1]/mesh"),
        ("/scenes/1/nodes/0", 99, "scenes[1]/nodes"),
        ("/meshes/0/primitives/0/attributes/POSITION", 99, "attributes/POSITION"),
        ("/meshes/0/primitives/0/indices", 99, "indices"),
        ("/meshes/0/primitives/0/material", 99, "material"),
        ("/meshes/0/primitives/1/mode", 8, "mode 8"),
        ("/accessors/0/componentType", 5125, "POSITION"),
        ("/accessors/1/componentType", 5126, "indices"),
        ("/accessors/1/count", 5, "mode 4"),
        ("/materials/0/normalTexture/index", 99, "/normalTexture/index"),
        ("/textures/0/extensions/KHR_texture_basisu/source", 99, "/extensions/KHR_texture_basisu/source"),
        ("/textures/0/sampler", 99, "textures[0]/sampler"),
        ("/skins/1/joints/0", 99, "skins[1]/joints"),
        ("/animations/0/channels/0/target/node", 99, "channels[0]/target/node"),
        ("/animations/0/samplers/0/output", 99, "samplers[0]"),
    ] {
        let mut doc = fixture();
        *doc.pointer_mut(pointer).unwrap() = json!(value);
        let error = analyze(&doc).unwrap_err();
        assert!(error.contains(field), "{pointer} · {error}");
    }
    let mut doc = fixture();
    doc["materials"][0]["extensions"] = json!({("UNKNOWN_material".repeat(256)):{}});
    let bytes = serde_json::to_vec(&doc).unwrap();
    let cancel = AtomicBool::new(false);
    let tree = super::super::decode(&bytes, &cancel).unwrap();
    assert!(tree.node_row(1).is_some(), "统计失败仍应保留可浏览的目录");
    let error = model_statistics(&bytes, tree.disk_summary.as_deref(), &cancel).unwrap_err();
    assert!(error.contains("materials[0]") && error.chars().count() <= super::super::CAPTION_CHARS);
}

#[test]
fn statistics_overflow_is_not_a_plausible_number() {
    let source = json!({"nodes":[{"mesh":0},{"mesh":0}],"meshes":[{"primitives":[
        {"attributes":{"POSITION":0},"mode":0}]}],
        "accessors":[{"count":u64::MAX,"type":"VEC3","componentType":5126}]});
    assert!(analyze(&source).unwrap_err().contains("64 位"));
}

#[test]
fn statistics_large_directory_uses_counts_and_cancels_inside_json() {
    // 128 个图元的索引总数为 300 万，共用同一个 50 万顶点的 POSITION。没有任何 BIN 或外部读取。
    let primitives: Vec<_> = (0..128).map(|i| json!({
        "attributes":{"POSITION":0},"indices":if i < 64 { 1 } else { 2 }
    })).collect();
    let mut bytes = serde_json::to_vec(&json!({
        "nodes":[{"mesh":0},{"mesh":0}],"meshes":[{"primitives":primitives}],
        "accessors":[{"count":500_000,"componentType":5126,"type":"VEC3"},
            {"count":23439,"componentType":5125,"type":"SCALAR"},
            {"count":23436,"componentType":5125,"type":"SCALAR"}],
        "extras":{"payload":"x".repeat(16 * 1024 * 1024)}
    })).unwrap();
    let cancel = AtomicBool::new(false);
    let s = model_statistics(&bytes, None, &cancel).unwrap();
    assert_eq!((s.position_vertices, s.definitions.primitives, s.definitions.indices), (500_000, 128, 3_000_000));
    assert_eq!((s.definitions.triangles, s.instances.triangles), (1_000_000, 2_000_000));

    // 在读取第一个缓冲后发出取消，无需用机器速度或线程休眠猜测解析进度。
    struct CancelAfterFirst<'a> { bytes: &'a [u8], cancel: &'a AtomicBool }
    impl Read for CancelAfterFirst<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let n = self.bytes.read(buffer)?;
            assert!(!self.cancel.swap(true, Ordering::Release), "取消后仍从底层读取");
            Ok(n)
        }
    }
    let reader = CancelAfterFirst { bytes: &bytes, cancel: &cancel };
    assert!(parse_directory(reader, &cancel).err().unwrap().contains("取消"));
    bytes.clear();
    assert!(model_statistics(&bytes, None, &cancel).unwrap_err().contains("取消"));
}
