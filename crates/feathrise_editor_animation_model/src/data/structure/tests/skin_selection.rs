//! 显式选择骨架可带入同源网格、资源和完整动作，不能借此给目标网格换绑。

use super::*;
use crate::data::{
    ContentItem, ContentKind,
    bone_collections::KEY,
    tests::{TemporaryDirectory, skin_partition_fixture},
    writer::{append_accessor, take_glb_encodes},
};
use bevy::gltf::gltf::Gltf;
use std::{fs, sync::atomic::AtomicBool};

const SKIN: ContentItem = ContentItem { kind: ContentKind::Skin, id: 0 };
const SECOND: ContentItem = ContentItem { kind: ContentKind::Skin, id: 1 };
const MOTION: ContentItem = ContentItem { kind: ContentKind::Animation, id: 1 };

/// 沿用带真实顶点权重的夹具。关节槽倒序，根有平移，两个关节间有桥接节点。
fn rig() -> GlbStructure {
    let mut glb = GlbStructure::from_bytes(&skin_partition_fixture::original()).unwrap();
    let mut doc = glb.json.clone();
    doc["scenes"][0]["nodes"] = json!([0, 4]);
    doc["nodes"] = json!([
        {"mesh":0,"skin":0,"name":"身体"},
        {"name":"肩","translation":[0,1,0],"children":[3]},
        {"name":"手","translation":[1,0,0]},
        {"name":"桥","children":[2],"extras":{"feathrise_joint_bridge":true}},
        {"name":"根","translation":[3,0,0],"children":[1]}
    ]);
    doc["extras"][KEY] = json!({"groups":[
        {"name":"手臂","nodes":[1,2],"color":[20,40,60],"visible":true,"locked":false}
    ],"solo":0});
    let mut output = glb.append_output().unwrap();
    let matrices = [Mat4::from_translation(Vec3::new(-4., -1., 0.)), Mat4::from_translation(Vec3::new(-3., -1., 0.))];
    let inverse =
        weights::append_inverses(&mut doc, &mut output, None, matrices.into_iter(), &AtomicBool::new(false)).unwrap();
    doc["skins"][0] = json!({"skeleton":1,"joints":[2,1],"inverseBindMatrices":inverse});
    let input = append_accessor(&mut doc, &mut output.bytes, &[0., 1.], 1, true).unwrap();
    let values = append_accessor(
        &mut doc,
        &mut output.bytes,
        &[0., 0., 0., 0., 1., 0., 0., 2., 0., 0., -1., 0., 1., 0., 0., 0., 0., 0.],
        3,
        false,
    )
    .unwrap();
    for name in ["待机", "挥手"] {
        push(
            &mut doc,
            "animations",
            json!({"name":name,
                "samplers":[{"input":input,"output":values,"interpolation":"CUBICSPLINE"}],
                "channels":[{"sampler":0,"target":{"node":1,"path":"translation"}},
                            {"sampler":0,"target":{"node":2,"path":"translation"}}]
            }),
        );
    }
    glb.adopt_output(doc, output).unwrap();
    glb
}

fn document(glb: &GlbStructure) -> AnimationDocument {
    AnimationDocument::from_glb_bytes(Path::new("source.glb"), glb.encode().unwrap()).unwrap()
}

#[test]
fn shared_skins_and_selected_clip_append_once_without_rebinding_the_target() {
    let mut target = rig();
    target.json["nodes"][4]["name"] = json!("原根");
    let before = target.clone();
    let mut glb = rig();
    let shared = glb.json["skins"][0].clone();
    push(&mut glb.json, "skins", shared);
    glb.json["nodes"][1]["extras"] = json!({"feathrise_joint":true,
        "feathriseJointLimit":{"axis":"X","min":-15.0,"max":115.0}});
    glb.json["nodes"][2]["extras"] = json!({"feathrise_joint":true});
    glb.json["extras"][KEY]["groups"][0]["locked"] = json!(true);
    let mut source = document(&glb);
    source.clips.reverse();
    source.clips[0].name = "挥手草稿".into();
    let original = source.encode().unwrap();
    let items = [SECOND, MOTION, SKIN, SKIN, MOTION];
    take_glb_encodes();
    target.copy_selection_from(&source, &items, GlbParent::Scene(0), Path::new("."), &AtomicBool::new(false)).unwrap();
    assert_eq!(take_glb_encodes(), 0, "不得先导出临时 GLB 再导入");
    assert_eq!(source.encode().unwrap(), original);
    assert_eq!(source.clips[0].source_index, 1);
    assert!(target.binary.starts_with(&before.binary));
    for table in ["nodes", "meshes", "skins", "animations", "accessors", "bufferViews"] {
        let old = list(&before.json, table).unwrap();
        assert_eq!(&list(&target.json, table).unwrap()[..old.len()], old, "{table}");
    }

    // 源 0 是未选的蒙皮网格。目标保留原 0..4，源 1..4 只映射到 5..8 一次。
    let bytes = target.encode().unwrap();
    let parsed = Gltf::from_slice(&bytes).unwrap();
    assert_eq!((parsed.nodes().count(), parsed.meshes().count(), parsed.skins().count()), (9, 1, 3));
    assert_eq!(parsed.nodes().next().unwrap().skin().unwrap().index(), 0);
    assert_eq!(target.json["scenes"][0]["nodes"], json!([0, 4, 8]));
    assert_eq!(target.node_path_in_scene(0, 6).unwrap(), ["根", "肩", "桥", "手"]);
    for table in ["accessors", "bufferViews"] {
        assert_eq!(list(&target.json, table).unwrap().len(), list(&before.json, table).unwrap().len() + 3);
    }
    let bind = index_field(&target.json["skins"][1], "inverseBindMatrices").unwrap();
    assert!(bind >= list(&before.json, "accessors").unwrap().len());
    assert_eq!(target.json["skins"][2]["inverseBindMatrices"], bind);
    for skin in parsed.skins().skip(1) {
        assert_eq!(skin.skeleton().unwrap().index(), 5);
        assert_eq!(skin.joints().map(|n| n.index()).collect::<Vec<_>>(), [6, 5]);
        let offsets = skin.reader(|_| parsed.blob.as_deref()).read_inverse_bind_matrices().unwrap();
        assert_eq!(offsets.len(), 2);
        for (node, offset) in skin.joints().zip(offsets) {
            let world = target.node_world_matrix(node.index()).unwrap();
            assert_eq!(world, glb.node_world_matrix(node.index() - 4).unwrap());
            assert_eq!(world * Mat4::from_cols_array_2d(&offset), Mat4::IDENTITY);
        }
    }
    let saved = AnimationDocument::from_glb_bytes(Path::new("joined.glb"), bytes).unwrap();
    assert_eq!(saved.bone_solo(), Some(0));
    assert_eq!(saved.bone_collections().len(), 2);
    assert_eq!(saved.bone_collections()[1].name, "手臂.001");
    assert_eq!(&*saved.bone_collections()[1].nodes, &[5, 6]);
    assert!(!saved.bone_locked(1) && saved.bone_locked(5) && saved.bone_locked(6));
    for id in 1..=3 {
        assert_eq!(target.json["nodes"][id + 4]["extras"], glb.json["nodes"][id]["extras"]);
    }
    assert_eq!(saved.joint_limit(5).unwrap().max, 115.);
    assert_eq!(saved.content_count(ContentKind::Skin), 3);
    assert_eq!(saved.clips.len(), 3);
    let clip = &saved.clips[2];
    assert_eq!(clip.name, "挥手草稿");
    assert_eq!(list(&target.json["animations"][2], "samplers").unwrap().len(), 1);
    assert_eq!(clip.channels.len(), 2);
    for (new, old) in clip.channels.iter().zip(&source.clips[0].channels) {
        assert_eq!(new.node, old.node + 4);
        assert_eq!(new.interpolation, "CUBICSPLINE");
        assert_eq!(new.keys, old.keys);
    }
}

#[test]
fn standard_skin_keeps_its_collection_and_frozen_bind_data_after_real_save() {
    let temp = TemporaryDirectory::new();
    let folder = temp.0.join("source");
    fs::create_dir(&folder).unwrap();
    let mut glb = rig();
    // 标准 joints 没有手工关节标记。仅逆绑定矩阵在来源目录的独立 BIN 中。
    let accessor = index_field(&glb.json["skins"][0], "inverseBindMatrices").unwrap();
    let view = index_field(&glb.json["accessors"][accessor], "bufferView").unwrap();
    let start = index_field(&glb.json["bufferViews"][view], "byteOffset").unwrap();
    let len = index_field(&glb.json["bufferViews"][view], "byteLength").unwrap();
    fs::write(folder.join("bind.bin"), &glb.binary[start..start + len]).unwrap();
    push(&mut glb.json, "buffers", json!({"uri":"bind.bin","byteLength":len}));
    glb.json["bufferViews"][view] = json!({"buffer":1,"byteLength":len});
    let path = folder.join("rig.glb");
    fs::write(&path, glb.encode().unwrap()).unwrap();
    let source = AnimationDocument::load(&path).unwrap();
    assert!(source.has_external_files());
    let mut target = rig();
    push(&mut target.json, "scenes", json!({"nodes":[]}));
    let file = temp.0.join("target.glb");
    fs::write(&file, target.encode().unwrap()).unwrap();
    let before = AnimationDocument::load(&file).unwrap();
    let next = before
        .edit_structure(|draft| {
            draft.copy_selection_from(&source, &[SKIN], GlbParent::Scene(1), &temp.0, &AtomicBool::new(false))
        })
        .unwrap();
    assert_eq!(fs::read(&path).unwrap(), glb.encode().unwrap());
    assert_eq!(fs::read(&file).unwrap(), before.encode().unwrap());
    let (receipt, published) = next.save_rebased_with_publication(&file);
    let expected = receipt.unwrap().encode().unwrap();
    assert!(published);
    drop(source);
    fs::rename(&folder, temp.0.join("moved")).unwrap();
    let reopened = AnimationDocument::load(&file).unwrap();
    assert_eq!(reopened.encode().unwrap(), expected);
    assert!(!reopened.has_external_files());
    assert_eq!(reopened.clips, before.clips);
    assert_eq!(&*reopened.bone_collections()[1].nodes, &[5, 6]);
    let json = reopened.source_structure().json();
    assert_eq!(json["scene"], 0);
    assert_eq!(json["scenes"][0], target.json["scenes"][0]);
    assert_eq!(json["scenes"][1]["nodes"], json!([8]));
    let parsed = Gltf::from_slice(&fs::read(&file).unwrap()).unwrap();
    assert_eq!((parsed.meshes().count(), parsed.skins().count()), (1, 2));
    let skin = parsed.skins().nth(1).unwrap();
    let inverse = skin.reader(|_| parsed.blob.as_deref()).read_inverse_bind_matrices().unwrap();
    assert_eq!(inverse.map(|matrix| matrix[3]).collect::<Vec<_>>(), [[-4., -1., 0., 1.], [-3., -1., 0., 1.]]);
}

#[test]
fn implicit_identity_bind_and_missing_skeleton_are_valid_in_an_empty_target() {
    let mut glb = rig();
    glb.json["skins"][0] = json!({"joints":[2,1]});
    let mut target = fixture(&json!({"asset":{"version":"2.0"}}), &[]);
    target.chunks.retain(|chunk| chunk.kind != UNKNOWN_CHUNK);
    target
        .copy_selection_from(&document(&glb), &[SKIN], GlbParent::Scene(0), Path::new("."), &AtomicBool::new(false))
        .unwrap();
    let parsed = Gltf::from_slice(&target.encode().unwrap()).unwrap();
    assert_eq!(parsed.default_scene().unwrap().nodes().next().unwrap().index(), 3);
    assert_eq!(target.json["skins"], json!([{"joints":[1,0]}]));
    assert_eq!((parsed.meshes().count(), parsed.animations().count(), parsed.accessors().count()), (0, 0, 0));
}

#[test]
fn implicit_skins_cancel_and_unsafe_parents_leave_both_drafts_intact() {
    let source = document(&rig());
    let original = source.encode().unwrap();
    let mut target = rig();
    let before = target.encode().unwrap();
    let root = Path::new(".");
    let parent = GlbParent::Scene(0);
    let node = ContentItem { kind: ContentKind::Node, id: 0 };
    let cancel = AtomicBool::new(false);
    for root_node in [0, 4] {
        let error =
            target.copy_subtrees_from(source.source_structure(), &[root_node], parent, root, &cancel).unwrap_err();
        assert!(error.contains("蒙皮"), "{error}");
    }
    for items in [&[][..], &[MOTION], &[node], &[SKIN, SECOND]] {
        assert!(target.copy_selection_from(&source, items, parent, root, &cancel).is_err());
        assert_eq!(target.encode().unwrap(), before);
    }
    for unsafe_parent in [GlbParent::Scene(9), GlbParent::Node(4)] {
        assert!(target.copy_selection_from(&source, &[SKIN], unsafe_parent, root, &cancel).is_err());
    }
    let error = target.copy_selection_from(&source, &[SKIN, MOTION], parent, root, &AtomicBool::new(true)).unwrap_err();
    assert!(error.contains("取消"), "{error}");
    assert_eq!(target.encode().unwrap(), before);
    assert_eq!(source.encode().unwrap(), original);
}

#[test]
fn malformed_second_skin_or_clip_cannot_publish_even_the_first_skin() {
    let mut target = rig();
    let before = target.encode().unwrap();
    let cancel = AtomicBool::new(false);
    let mut glb = rig();
    let second = glb.json["skins"][0].clone();
    push(&mut glb.json, "skins", second);
    // 缓冲布局合法，矩阵数量却只够一个关节。
    let bind = index_field(&glb.json["skins"][0], "inverseBindMatrices").unwrap();
    let mut short = glb.json["accessors"][bind].clone();
    short["count"] = json!(1);
    let short_index = list(&glb.json, "accessors").unwrap().len();
    push(&mut glb.json, "accessors", short);
    let mut bad_view = glb.json["accessors"][bind].clone();
    bad_view["bufferView"] = json!(99);
    let bad_view_index = list(&glb.json, "accessors").unwrap().len();
    push(&mut glb.json, "accessors", bad_view);
    for (pointer, value) in [
        // skeleton 可以省略，但 1 与 0 分属两棵树，不能拼成同一骨架。
        ("/skins/1", json!({"joints":[1,0]})),
        ("/skins/1", json!({"joints":[1,2],"extras":{"vendor":{"node":0}}})),
        ("/skins/1/joints", json!([])),
        ("/skins/1/joints/0", json!("2")),
        ("/skins/1/joints", json!([1, 1])),
        ("/skins/1/joints", json!([1, 99])),
        ("/skins/1/skeleton", json!(0)),
        ("/skins/1/skeleton", json!("1")),
        ("/skins/1/inverseBindMatrices", json!(99)),
        ("/skins/1/inverseBindMatrices", json!(0)),
        ("/skins/1/inverseBindMatrices", json!(short_index)),
        ("/skins/1/inverseBindMatrices", json!(bad_view_index)),
        ("/animations/1/channels/1/target/node", json!(0)),
        // 未识别私有索引与标准指针都不能按普通 TRS 重排，错误应先指出实际引用。
        ("/animations/1/channels/0/target", json!({"node":1,"path":"translation","extras":{"vendor":{"node":2}}})),
        (
            "/animations/1/channels/1/target",
            json!({"path":"pointer",
            "extensions":{"KHR_animation_pointer":{"pointer":"/nodes/2/translation"}}}),
        ),
        // 两个通道可以共用采样器，不能同时写同一节点的同一属性。
        ("/animations/1/channels/1/target/node", json!(1)),
        ("/nodes/2", json!({"name":"手","matrix":Mat4::from_translation(Vec3::X).to_cols_array()})),
        ("/animations/1/channels/1/sampler", json!(99)),
        ("/animations/1/channels", json!([])),
    ] {
        let scenario = format!("{pointer} = {value}");
        let mut broken = glb.clone();
        *broken.json.pointer_mut(pointer).unwrap() = value;
        let source = document(&broken);
        let error = target
            .copy_selection_from(&source, &[SKIN, SECOND, MOTION], GlbParent::Scene(0), Path::new("."), &cancel)
            .expect_err(&scenario);
        let located = if pointer.starts_with("/skins/") {
            error.contains("skins[1]") || error.contains("nodes[99]")
        } else {
            error.contains("animations[1]")
                || error.contains("挥手")
                || pointer == "/nodes/2" && error.contains("nodes[2]")
        };
        assert!(located, "{scenario} {error}");
        match pointer {
            "/animations/1/channels/0/target" => assert!(error.contains("/extras/vendor"), "{error}"),
            "/animations/1/channels/1/target" => {
                assert!(error.contains("KHR_animation_pointer") && error.contains("nodes[2]"), "{error}");
            }
            _ => {}
        }
        assert_eq!(target.encode().unwrap(), before, "{pointer} {error}");
        assert_eq!(source.encode().unwrap(), broken.encode().unwrap(), "{pointer}");
    }
}

#[test]
fn appending_a_joint_cannot_reactivate_a_stale_target_collection_member() {
    let mut target = rig();
    // 目标只有 0..4。新关节会取得编号 5，追加后才验集合会意外把旧组绑定给它。
    target.json["extras"][KEY]["groups"][0]["nodes"] = json!([5]);
    let before = target.encode().unwrap();
    let source = document(&rig());
    let error = target
        .copy_selection_from(&source, &[SKIN], GlbParent::Scene(0), Path::new("."), &AtomicBool::new(false))
        .unwrap_err();
    assert!(error.contains("集合"), "{error}");
    assert_eq!(target.encode().unwrap(), before);
}

#[test]
fn new_indices_must_not_make_invalid_target_bindings_or_scene_roots_live() {
    let source = document(&rig());
    let base = rig();
    // 追加的唯一 skin 编号 1，关节从 5 起，场景根为 8，矩阵占用下一个访问器。
    let accessor = list(&base.json, "accessors").unwrap().len();
    let view = list(&base.json, "bufferViews").unwrap().len();
    let old_bind = index_field(&base.json["skins"][0], "inverseBindMatrices").unwrap();
    let old_view_field = format!("/accessors/{old_bind}/bufferView");
    for (pointer, stale) in [
        ("/nodes/0/skin", 1),
        ("/skins/0/joints/0", 5),
        ("/skins/0/skeleton", 5),
        ("/skins/0/inverseBindMatrices", accessor),
        (old_view_field.as_str(), view),
        ("/animations/0/channels/1/target/node", 5),
        ("/scenes/0/nodes/0", 8),
    ] {
        let mut target = base.clone();
        // 让旧组始终只含有效关节 1，避免集合校验先拒绝而掩盖实际的越界引用。
        target.json["extras"][KEY]["groups"][0]["nodes"] = json!([1]);
        *target.json.pointer_mut(pointer).unwrap() = json!(stale);
        let before = target.encode().unwrap();
        let error = target
            .copy_selection_from(&source, &[SKIN], GlbParent::Scene(0), Path::new("."), &AtomicBool::new(false))
            .expect_err(pointer);
        assert!(!error.trim().is_empty() && !error.contains("集合"), "{pointer} {error}");
        assert_eq!(target.encode().unwrap(), before, "{pointer} {error}");
    }
}

#[test]
fn static_folder_accepts_standard_joints_without_an_unselected_broken_clip() {
    let mut glb = rig();
    // 省略 skeleton，两个关节仍共享根 4，显式逆绑定必须保留。
    glb.json["skins"][0].as_object_mut().unwrap().remove("skeleton");
    glb.json["animations"][1]["channels"][0]["sampler"] = json!(99);
    push(&mut glb.json, "bufferViews", json!({"buffer":99,"byteLength":1}));
    push(&mut glb.json, "bufferViews", json!({}));
    let source = document(&glb);
    assert!(!source.warnings.is_empty());
    let mut target = rig();
    let folder = target.create_folder(GlbParent::Scene(0), "独立").unwrap();
    target
        .copy_selection_from(&source, &[SKIN], GlbParent::Node(folder), Path::new("."), &AtomicBool::new(false))
        .unwrap();
    let saved = document(&target);
    assert_eq!(saved.clips.len(), 2);
    assert_eq!(saved.content_count(ContentKind::Skin), 2);
    assert_eq!(saved.content_at(ContentKind::Skin, 1).unwrap().0, SECOND);
    assert_eq!(target.node_path_in_scene(0, 7).unwrap(), ["独立", "根", "肩", "桥", "手"]);
    assert_eq!(target.node_world_matrix(7).unwrap(), glb.node_world_matrix(2).unwrap());
    assert_eq!(target.json["skins"][1]["joints"], json!([7, 6]));
    assert!(target.json["skins"][1].get("skeleton").is_none());
    assert!(target.json["skins"][1].get("inverseBindMatrices").is_some());
    assert_eq!(&*saved.bone_collections()[1].nodes, &[6, 7]);
}

/// 与现有蒙皮夹具共用真实权重。额外补足材质读取用的 UV，沿用动画三角面中的内嵌 PNG。
fn textured_rig() -> GlbStructure {
    let mut glb = rig();
    let mut doc = glb.json.clone();
    let mut output = glb.append_output().unwrap();
    let uv = append_accessor(&mut doc, &mut output.bytes, &[0., 0., 1., 0., 1., 1., 0., 1.], 2, false).unwrap();
    doc["meshes"][0]["primitives"][0]["attributes"]["TEXCOORD_0"] = json!(uv);
    doc["meshes"][0]["primitives"][0]["material"] = json!(0);
    let resources = animated_mesh();
    for table in ["materials", "textures", "images"] {
        doc[table] = resources.json[table].clone();
    }
    doc["textures"][0]["sampler"] = json!(0);
    doc["samplers"] = json!([{"wrapS":33071,"wrapT":33648}]);
    glb.adopt_output(doc, output).unwrap();
    glb
}

#[test]
fn mixed_selection_preserves_shared_bindings_without_adopting_the_existing_character() {
    let mut target = textured_rig();
    let mut glb = target.clone();
    // 两个实例与显式材质应共用一套新资源。即使两套骨架关节完全相同，也不能替换来源的实际 skin。
    let other = glb.json["skins"][0].clone();
    push(&mut glb.json, "skins", other);
    glb.json["skins"][0]["name"] = json!("选定骨架");
    push(&mut glb.json, "nodes", json!({"name":"第二实例","mesh":0,"skin":0}));
    glb.json["scenes"][0]["nodes"] = json!([0, 4, 5]);
    let source = document(&glb);
    let before = target.clone();
    let parent = GlbParent::Scene(0);
    let cancel = AtomicBool::new(false);
    let root = Path::new(".");
    let node = ContentItem { kind: ContentKind::Node, id: 0 };
    let error = target.copy_selection_from(&source, &[SECOND, node], parent, root, &cancel).unwrap_err();
    assert!(error.contains("nodes[0]") && error.contains("skins[0]"), "{error}");
    assert_eq!(target.encode().unwrap(), before.encode().unwrap());

    let items = [
        MOTION,
        node,
        SKIN,
        ContentItem { kind: ContentKind::Material, id: 0 },
        ContentItem { kind: ContentKind::Animation, id: 0 },
        ContentItem { kind: ContentKind::Node, id: 5 },
    ];
    target.copy_selection_from(&source, &items, parent, root, &cancel).unwrap();
    let json = &target.json;
    for table in ["skins", "meshes", "materials", "textures", "images", "samplers"] {
        assert_eq!(list(json, table).unwrap().len(), 2, "{table}");
        assert_eq!(json[table][0], before.json[table][0], "{table}");
    }
    assert_eq!(json["nodes"][0], before.json["nodes"][0]);
    assert_eq!(list(json, "nodes").unwrap().len(), 11);
    for id in [5, 10] {
        assert_eq!(json["nodes"][id]["skin"], 1);
        assert_eq!(json["nodes"][id]["mesh"], 1);
    }
    assert_eq!(json["skins"][1]["name"], "选定骨架");
    assert_eq!(json["skins"][1]["joints"], json!([7, 6]));
    assert_eq!(json["meshes"][1]["primitives"][0]["material"], 1);
    assert_eq!(json["materials"][1]["pbrMetallicRoughness"]["baseColorTexture"]["index"], 1);
    assert_eq!(json["textures"][1], json!({"sampler":1,"source":1}));
    let saved = document(&target);
    assert_eq!(saved.clips.len(), 4);
    for (copied, original) in saved.clips[2..].iter().zip(&source.clips) {
        assert_eq!(copied.name, format!("{}_2", original.name));
        assert!(copied.channels.iter().map(|c| c.node).eq([6, 7]));
    }
    assert_eq!(source.encode().unwrap(), glb.encode().unwrap());
}

#[test]
fn mixed_selection_never_fills_dangling_material_or_texture_slots_in_the_old_target() {
    let base = textured_rig();
    let source = document(&base);
    let items = [SKIN, ContentItem { kind: ContentKind::Node, id: 0 }];
    let cancel = AtomicBool::new(false);
    let mut valid = base.clone();
    valid.copy_selection_from(&source, &items, GlbParent::Scene(0), Path::new("."), &cancel).unwrap();
    assert_eq!(valid.json["nodes"][5]["skin"], 1);
    assert_eq!(valid.json["nodes"][5]["mesh"], 1);
    assert_eq!(valid.json["animations"], base.json["animations"]);
    for (field, added) in [
        ("/nodes/0/mesh", "meshes"),
        ("/meshes/0/primitives/0/material", "materials"),
        ("/materials/0/pbrMetallicRoughness/baseColorTexture/index", "textures"),
        ("/textures/0/source", "images"),
        ("/textures/0/sampler", "samplers"),
    ] {
        let mut target = base.clone();
        *target.json.pointer_mut(field).unwrap() = json!(1);
        let before = target.encode().unwrap();
        let error =
            target.copy_selection_from(&source, &items, GlbParent::Scene(0), Path::new("."), &cancel).expect_err(field);
        assert!(error.contains(&format!("{added}[1]")), "{field} {error}");
        assert_eq!(target.encode().unwrap(), before, "{field}");
    }
}

#[test]
fn mixed_selection_keeps_unnamed_and_duplicate_clips_in_file_order_after_rebase() {
    let mut source = textured_rig();
    source.json["animations"][0]["name"] = json!("动画 2");
    source.json["animations"][1].as_object_mut().unwrap().remove("name");
    let mut target = document(&source);
    target.remove_clip(0, 0).unwrap();
    let source = document(&source);
    let items = [
        MOTION,
        ContentItem { kind: ContentKind::Material, id: 0 },
        SKIN,
        ContentItem { kind: ContentKind::Animation, id: 0 },
        ContentItem { kind: ContentKind::Node, id: 0 },
    ];
    let next = target
        .edit_structure(|draft| {
            draft.copy_selection_from(&source, &items, GlbParent::Scene(0), Path::new("."), &AtomicBool::new(false))
        })
        .unwrap();
    assert_eq!(next.clips[0], target.clips[0]);
    assert_eq!(next.clips.iter().map(|clip| clip.source_index).collect::<Vec<_>>(), [1, 2, 3]);
    let reopened = AnimationDocument::from_glb_bytes(Path::new("joined.glb"), next.encode().unwrap()).unwrap();
    assert_eq!(
        reopened.clips.iter().map(|clip| clip.name.as_str()).collect::<Vec<_>>(),
        ["动画 2", "动画 2_2", "动画 2_3"],
    );
    assert_eq!(reopened.clips.iter().map(|clip| clip.source_index).collect::<Vec<_>>(), [0, 1, 2]);
    assert_eq!(source.clips[0].name, source.clips[1].name);
}

#[test]
fn exporting_only_later_slots_keeps_the_anonymous_action_distinct_from_a_named_one() {
    let mut glb = rig();
    glb.json["animations"][1].as_object_mut().unwrap().remove("name");
    let mut third = glb.json["animations"][1].clone();
    third["name"] = json!("动画 1");
    push(&mut glb.json, "animations", third);
    let selected = [MOTION, ContentItem { kind: ContentKind::Animation, id: 2 }];
    let bytes = document(&glb).encode_selection(&selected).unwrap();
    let reopened = AnimationDocument::from_glb_bytes(Path::new("actions.glb"), bytes).unwrap();
    assert_eq!(reopened.clips.iter().map(|clip| clip.name.as_str()).collect::<Vec<_>>(), ["动画 2", "动画 1"]);
}

#[test]
fn only_unbaked_actions_with_a_driven_node_in_the_selection_require_baking() {
    use crate::data::{RigConstraint, RigEdit, RigKind};
    let cancel = AtomicBool::new(false);
    for (node, target, enabled, weight, needs_bake) in [
        (1, 0, true, 0.5, true),
        (4, 0, true, 0.5, true),  // 动作没有直接写根 4，但两根关节都依赖它。
        (0, 1, true, 0.5, false), // 只读取关节 1，写入的网格 0 没有入选。
        (1, 0, false, 0.5, false),
        (1, 0, true, 0.0, false),
    ] {
        let mut glb = rig();
        glb.edit_rig(RigEdit::Add(RigConstraint {
            node,
            target,
            enabled,
            weight,
            kind: RigKind::Copy { translation: true, rotation: false, scale: false },
        }))
        .unwrap();
        let mut source = document(&glb);
        assert_eq!(source.rig().constraints.len(), 1);
        let mut destination = rig();
        let before = destination.encode().unwrap();
        let selected = [MOTION, SKIN];
        let exported = source.encode_selection(&selected).map(drop);
        let copied = destination.copy_selection_from(&source, &selected, GlbParent::Scene(0), Path::new("."), &cancel);
        for result in [exported, copied] {
            if needs_bake {
                let error = result.unwrap_err();
                assert!(error.contains("烘焙新动作") && error.contains(&format!("nodes[{node}]")), "{error}");
            } else {
                result.unwrap();
            }
        }
        if !needs_bake {
            continue;
        }
        assert_eq!(destination.encode().unwrap(), before);
        source.encode_selection(&[SKIN]).unwrap();
        if node == 1 {
            let baked = source.bake_rig(1, 30., &cancel).unwrap();
            let item = ContentItem { kind: ContentKind::Animation, id: baked.clip.source_index };
            source.insert_clip(2, &baked.clip, Some(&baked)).unwrap();
            let bytes = source.encode_selection(&[SKIN, item]).unwrap();
            let saved = AnimationDocument::from_glb_bytes(Path::new("baked.glb"), bytes).unwrap();
            assert!(saved.rig_is_baked(0));
            assert!(saved.rig().constraints.is_empty());
            destination
                .copy_selection_from(&source, &[SKIN, item], GlbParent::Scene(0), Path::new("."), &cancel)
                .unwrap();
            assert!(document(&destination).rig_is_baked(2));
        }
    }
}

#[test]
fn invalid_source_rig_cannot_disappear_when_copying_skins_or_actions() {
    let mut target = rig();
    let before = target.encode().unwrap();
    let mut glb = textured_rig();
    let cancel = AtomicBool::new(false);
    let controller = json!({"controllers":[1], "constraints":[]});
    for raw in [json!({"controllers":[], "constraints":[], "future":true}), controller.clone()] {
        glb.json["extras"]["feathriseRig"] = raw;
        let source = document(&glb);
        assert!(!source.warnings.is_empty());
        assert_eq!(source.rig(), &crate::data::RigDefinition::default());
        for items in [[MOTION], [SKIN]] {
            let error = source.encode_selection(&items).unwrap_err();
            assert!(error.contains("feathriseRig"), "{error}");
        }
        let error = target
            .copy_selection_from(&source, &[SKIN, MOTION], GlbParent::Scene(0), Path::new("."), &cancel)
            .unwrap_err();
        assert!(error.contains("feathriseRig"), "{error}");
        assert_eq!(target.encode().unwrap(), before);
        // 材质没有引用根约束，独立另存仍可用。
        source.encode_selection(&[ContentItem { kind: ContentKind::Material, id: 0 }]).unwrap();
    }
    glb.json["extras"]["feathriseRig"] = controller;
    glb.json["nodes"][1]["extras"]["feathrise_joint"] = json!(true);
    let source = document(&glb);
    assert_eq!(source.rig().controllers, [1]);
    let error = target.copy_selection_from(&source, &[SKIN], GlbParent::Scene(0), Path::new("."), &cancel).unwrap_err();
    assert!(error.contains("控制器 nodes[1]"), "{error}");
    assert_eq!(target.encode().unwrap(), before);
}

#[test]
fn malformed_collections_block_only_selections_that_carry_a_skin() {
    let mut glb = textured_rig();
    glb.json["extras"][KEY]["groups"][0]["nodes"] = json!([1, 99]);
    let source = document(&glb);
    assert!(source.bone_collections().is_empty());
    let mut target = rig();
    let before = target.encode().unwrap();
    let saved = source.encode_selection(&[SKIN]).unwrap_err();
    let imported = target
        .copy_selection_from(&source, &[SKIN], GlbParent::Scene(0), Path::new("."), &AtomicBool::new(false))
        .unwrap_err();
    assert!(saved.contains("集合"), "{saved}");
    assert_eq!(saved, imported);
    assert_eq!(target.encode().unwrap(), before);
    source.encode_selection(&[MOTION, ContentItem { kind: ContentKind::Material, id: 0 }]).unwrap();
}

#[test]
fn old_rig_references_must_not_claim_an_imported_joint() {
    let source = document(&rig());
    for invalid in [
        json!({"controllers":[5], "constraints":[]}),
        json!({"controllers":[], "constraints":[{"node":1,"target":5,"weight":1.0,"enabled":true,"kind":{"type":"parent"}}]}),
        json!({"controllers":[], "constraints":[], "colliders":[{"start":1,"end":5,"radius":0.2}]}),
    ] {
        let mut target = rig();
        target.json["extras"]["feathriseRig"] = invalid;
        let before = target.encode().unwrap();
        let error = target
            .copy_selection_from(&source, &[SKIN], GlbParent::Scene(0), Path::new("."), &AtomicBool::new(false))
            .unwrap_err();
        assert!(error.contains("feathriseRig"), "{error}");
        assert_eq!(target.encode().unwrap(), before);
    }
}

#[test]
fn invalid_values_reject_the_mixed_copy_without_reading_unselected_mesh_weights() {
    let mut target = rig();
    let before = target.encode().unwrap();
    let cancel = AtomicBool::new(false);
    let items = [SKIN, ContentItem { kind: ContentKind::Node, id: 0 }, MOTION];
    for (accessor, bad, reason) in [
        (2_usize, 5u32.to_le_bytes(), "关节槽"),
        (3, f32::NAN.to_le_bytes(), "权重"),
        (3, 0.5f32.to_le_bytes(), "权重总和"),
        (5, 0.0f32.to_le_bytes(), "逆绑定"),
    ] {
        let mut broken = rig();
        let view = index_field(&broken.json["accessors"][accessor], "bufferView").unwrap();
        let offset = index_field(&broken.json["bufferViews"][view], "byteOffset").unwrap();
        Arc::make_mut(&mut broken.binary)[offset..offset + 4].copy_from_slice(&bad);
        let source = document(&broken);
        let parent = GlbParent::Scene(0);
        let error = target.copy_selection_from(&source, &items, parent, Path::new("."), &cancel).unwrap_err();
        assert!(error.contains(reason), "{error}");
        assert_eq!(target.encode().unwrap(), before);
        if accessor != 5 {
            // 同一文档只带骨架时不携带损坏的网格，不让未选的内容误挡整笔操作。
            let mut other = target.clone();
            other.copy_selection_from(&source, &[SKIN], parent, Path::new("."), &cancel).unwrap();
            assert_eq!(list(&other.json, "meshes").unwrap().len(), 1);
        }
    }
}

#[test]
fn cancelling_target_encoding_leaves_the_original_draft_and_allows_a_clean_retry() {
    use crate::data::writer::cancel_on_geometry_write;
    use std::sync::atomic::Ordering;

    let source = document(&rig());
    let mut target = document(&rig());
    target.clips[0].name = "目标草稿".into();
    let disk = target.disk_bytes().clone();
    let original = target.encode().unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let copy = |draft: &mut GlbStructure| {
        draft.copy_selection_from(&source, &[SKIN, MOTION], GlbParent::Scene(0), Path::new("."), &cancel)?;
        // 此时选区已全部复制。目标的 JSON 写完、BIN 开始写入时才撤销任务。
        cancel_on_geometry_write(cancel.clone());
        Ok(true)
    };
    take_glb_encodes();
    let error = target.edit_transfer_if_changed(&cancel, copy).unwrap_err();
    assert!(error.contains("取消") && cancel.load(Ordering::Acquire), "{error}");
    assert_eq!(take_glb_encodes(), 1);
    assert_eq!(target.encode().unwrap(), original);
    assert!(Arc::ptr_eq(target.disk_bytes(), &disk));
    assert!(!target.has_structure_draft());

    let retry = AtomicBool::new(false);
    let next = target
        .edit_transfer_if_changed(&retry, |draft| {
            draft.copy_selection_from(&source, &[SKIN, MOTION], GlbParent::Scene(0), Path::new("."), &retry)?;
            Ok(true)
        })
        .unwrap()
        .unwrap();
    assert!(Arc::ptr_eq(next.disk_bytes(), &disk));
    assert_eq!(next.clips.iter().map(|clip| clip.name.as_str()).collect::<Vec<_>>(), ["目标草稿", "挥手", "挥手_2"]);
    assert_eq!(next.content_count(ContentKind::Skin), 2);
}

#[test]
fn cancelling_during_bin_encoding_does_not_finish_copying_later_blocks() {
    use crate::data::writer::encode_parts;
    use std::{cell::Cell, sync::atomic::Ordering};

    let glb = rig();
    // 计长和实际写出分别经过第二片。任一轮取消都应在接触下一片前退出。
    for stop in [1, 2] {
        let cancel = AtomicBool::new(false);
        let passes = Cell::new(0);
        let parts = glb.binary.chunks(32).enumerate().map(|(i, part)| {
            assert!(!cancel.load(Ordering::Acquire));
            if i == 1 {
                passes.set(passes.get() + 1);
                if passes.get() == stop {
                    cancel.store(true, Ordering::Release);
                }
            }
            part
        });
        let error = encode_parts(&glb.chunks, &glb.json, parts, Some(&cancel)).unwrap_err();
        assert!(error.contains("取消"), "{error}");
        assert_eq!(passes.get(), stop);
    }
    assert!(document(&glb).encode_selection(&[SKIN]).is_ok());
}
