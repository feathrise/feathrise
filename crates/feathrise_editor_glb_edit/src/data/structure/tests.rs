//! 节点的文件级身份、原始载荷和跨源索引在保存重开后仍然正确。

use super::*;
use crate::data::AnimationDocument;
use std::path::Path;

#[path = "tests/humanoid.rs"]
mod humanoid;
#[path = "tests/materials.rs"]
mod materials;
#[path = "tests/dependencies.rs"]
mod dependencies;
#[path = "tests/skin_selection.rs"]
mod skin_selection;
#[path = "tests/cleanup.rs"]
mod cleanup;
#[path = "tests/cleanup_scale.rs"]
mod cleanup_scale;

const UNKNOWN_CHUNK: u32 = 0x0ab1_23cd;

#[test]
fn unskinned_preview_replaces_an_exclusive_mesh_without_leaving_orphan_weights() {
    let mut glb = fixture(&json!({
        "asset":{"version":"2.0"}, "scenes":[{"nodes":[0]}],
        "nodes":[{"mesh":0,"skin":0}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0,"JOINTS_0":1,"WEIGHTS_0":2,"TEXCOORD_0":3}}]}]
    }), &[]);
    glb.prepare_unskinned_preview(0).unwrap();
    assert_eq!(glb.json["nodes"][0], json!({"mesh":0}));
    assert_eq!(glb.json["meshes"].as_array().unwrap().len(), 1);
    assert_eq!(glb.json["meshes"][0]["primitives"][0]["attributes"], json!({"POSITION":0,"TEXCOORD_0":3}));
}

#[test]
fn unskinned_preview_keeps_shared_mesh_and_morph_data() {
    let mut glb = fixture(&json!({
        "asset":{"version":"2.0"}, "scenes":[{"nodes":[0,1]}],
        "nodes":[{"mesh":0,"skin":0},{"mesh":0,"skin":0}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0,"JOINTS_0":1,"WEIGHTS_0":2,"_CUSTOM":3},
            "targets":[{"POSITION":4}],"material":0}]}]
    }), &[]);
    let original = glb.encode().unwrap();
    glb.prepare_unskinned_preview(0).unwrap();
    let temp = GlbStructure::from_bytes(&glb.encode().unwrap()).unwrap();
    assert_eq!(temp.json["nodes"][0]["mesh"], 1);
    assert!(temp.json["nodes"][0].get("skin").is_none());
    assert_eq!(temp.json["nodes"][1]["mesh"], 0);
    assert_eq!(temp.json["nodes"][1]["skin"], 0);
    let attributes = &temp.json["meshes"][1]["primitives"][0]["attributes"];
    assert!(attributes.get("JOINTS_0").is_none() && attributes.get("WEIGHTS_0").is_none());
    assert_eq!(attributes["_CUSTOM"], 3);
    assert_eq!(temp.json["meshes"][1]["primitives"][0]["targets"][0]["POSITION"], 4);
    assert_eq!(GlbStructure::from_bytes(&original).unwrap().json["meshes"][0]["primitives"][0]["attributes"]["JOINTS_0"], 1);
}

#[test]
fn retained_payload_anchor_and_order_survive_cleanup_and_refuse_unsafe_removal() {
    let mut doc = fixture(&json!({
        "asset":{"version":"2.0"},
        "scenes":[{"nodes":[0],"extras":{"feathrise_detached_order":{"slots":{"wait":0},"created_extras":true}}}],
        "nodes":[{"extras":{"feathrise_folder":true}},
            {"extras":{"feathrise_id":"payload","feathrise_detached_anchor":0}},
            {"extras":{"feathrise_id":"wait","feathrise_placement":json!({"asset_path":"wait.glb"}).to_string()}}]
    }), &[]);
    let before = doc.json.clone();
    assert_eq!(doc.clean_loose_placements().unwrap(), 0);
    assert!(doc.remove_empty_folder(0).unwrap_err().contains("锚点"));
    assert_eq!(before, doc.json);
}

#[test]
fn loose_placements_preserve_scene_roots_hierarchy_skin_animation_and_unknown_content() {
    let stub = |id: usize| json!({"name":format!("old-{id}"),"extras":{
        "feathrise_id":format!("object-{id}"), "feathrise_placement":json!({"asset_path":"models/123.glb"}).to_string()
    }});
    let mut nodes: Vec<_> = (0..13).map(stub).collect();
    nodes[0]["children"] = json!([1]);
    nodes[7]["extras"]["custom"] = json!(42);
    nodes[8]["mesh"] = json!(0);
    nodes[9] = json!({"name":"普通节点"});
    nodes[10]["children"] = json!([11]);
    let mut doc = fixture(&json!({
        "asset":{"version":"2.0"}, "scenes":[{"nodes":[0]}, {"nodes":[2]}], "nodes":nodes,
        "skins":[{"joints":[4], "skeleton":5}],
        "animations":[{"channels":[{"target":{"node":3,"path":"translation"}},
            {"target":{"path":"pointer","extensions":{"KHR_animation_pointer":{"pointer":"/nodes/6/scale"}}}}]}]
    }), &[]);
    // 保存只检查本次移除的摆放。动画仍使用编号 3，旧的脱离节点 12 留给手动清理。
    assert_eq!(doc.clean_loose_placements_matching(|id| id == "object-3").unwrap(), 0);
    assert_eq!(doc.json["nodes"].as_array().unwrap(), &nodes);
    // 即使外部工具漏填 extensionsUsed，也要保护扩展可能指向的旧编号。
    let mut linked = doc.clone();
    linked.json["nodes"][0]["extensions"] = json!({"EXT_foreign_bindings":{"target":12}});
    assert!(linked.clean_loose_placements_matching(|id| id == "object-12").is_err());
    assert_eq!(linked.json["nodes"][12], nodes[12]);
    // 手动清理时只有尾部编号 12 可移除。下一笔释放中间编号，仍保留其他数字引用。
    assert_eq!(doc.clean_loose_placements().unwrap(), 1);
    assert_eq!(doc.json["nodes"].as_array().unwrap(), &nodes[..12]);
    doc.json["animations"][0]["channels"][0]["target"]["node"] = json!(4);
    assert_eq!(doc.clean_loose_placements().unwrap(), 1);
    let mut reopened = GlbStructure::from_bytes(&doc.encode().unwrap()).unwrap();
    assert_eq!(reopened.json["nodes"][3], json!({"extras":{(GlbStructure::EMPTY_PLACEMENT_SLOT):true}}));
    assert_eq!(&reopened.json["nodes"].as_array().unwrap()[4..], &nodes[4..12]);
    assert_eq!(reopened.clean_loose_placements().unwrap(), 0);
    reopened.json["extensionsUsed"] = json!(["EXT_foreign_bindings"]);
    let before = reopened.json.clone();
    assert!(reopened.clean_loose_placements().is_err());
    assert_eq!(reopened.json, before);
}

fn fixture(json: &Value, binary: &[u8]) -> GlbStructure {
    let chunks = [
        Chunk {
            kind: JSON_CHUNK,
            bytes: Arc::default(),
        },
        Chunk {
            kind: UNKNOWN_CHUNK,
            bytes: Arc::from([0xde, 0xad, 0xbe, 0xef]),
        },
    ];
    GlbStructure::from_bytes(&encode_chunks(&chunks, json, binary).unwrap()).unwrap()
}

#[test]
fn mesh_apply_preserves_world_geometry_children_and_shared_mesh_after_reopen() {
    let positions = [0.0_f32,0.0,0.0, 1.0,0.0,0.0, 0.0,1.0,0.0];
    let bytes = positions.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
    let mut document = fixture(&json!({
        "asset":{"version":"2.0"}, "scenes":[{"nodes":[0,1]}],
        "nodes":[{"mesh":0,"children":[2],"translation":[4.0,5.0,6.0],"scale":[-2.0,3.0,4.0]},
            {"mesh":0}, {"translation":[0.0,3.0,0.0]}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
        "buffers":[{"byteLength":36}], "bufferViews":[{"buffer":0,"byteLength":36}],
        "accessors":[{"bufferView":0,"type":"VEC3","componentType":5126,"count":3,"min":[0,0,0],"max":[1,1,0]}]
    }), &bytes);
    let world = document.node_world_matrix(0).unwrap();
    let child = document.node_world_matrix(2).unwrap();
    assert!(document.bake_mesh_transform(0, Transform::IDENTITY).unwrap());
    let document = GlbStructure::from_bytes(&document.encode().unwrap()).unwrap();
    assert_eq!(document.node_transform(0).unwrap(), Transform::IDENTITY);
    assert_eq!(document.node(1).unwrap().mesh, Some(0));
    assert!(document.node_world_matrix(2).unwrap().abs_diff_eq(child, 1.0e-6));
    let primitive = &document.json["meshes"][1]["primitives"][0];
    let index = index_field(&primitive["attributes"], "POSITION").unwrap();
    let floats = super::super::reader::read_accessor(&document.json, &[document.binary.clone()], index, 3).unwrap();
    for (before, after) in positions.chunks_exact(3).zip(floats.chunks_exact(3)) {
        assert_eq!(world.transform_point3(Vec3::from_slice(before)), Vec3::from_slice(after));
    }
    assert_eq!(&document.binary[document.binary.len()-12..], &[0,0,0,0,2,0,0,0,1,0,0,0]);
    let geometry = document.mesh_geometry(0).unwrap();
    assert_eq!(geometry.size, Some(Vec3::new(2.0,3.0,0.0)));
    assert_eq!(geometry.replaceable_slots, 0);
    let mut document = document;
    document.json["materials"] = json!([{}]);
    assert_eq!(document.mesh_geometry(0).unwrap().replaceable_slots, 1);
}

#[test]
fn mesh_apply_rotation_and_scale_keeps_translation_and_world_geometry_after_reopen() {
    let positions = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0];
    let bytes = positions.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
    let rotation = Quat::from_rotation_x(std::f32::consts::FRAC_PI_4);
    let mut document = fixture(&json!({
        "asset":{"version":"2.0"}, "scenes":[{"nodes":[0]}],
        "nodes":[{"mesh":0,"children":[1],"translation":[4.0,5.0,6.0],
            "rotation":rotation.to_array(),"scale":[2.0,3.0,4.0]}, {"translation":[0.0,3.0,0.0]}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
        "buffers":[{"byteLength":36}], "bufferViews":[{"buffer":0,"byteLength":36}],
        "accessors":[{"bufferView":0,"type":"VEC3","componentType":5126,"count":3}]
    }), &bytes);
    let world = document.node_world_matrix(0).unwrap();
    let child = document.node_world_matrix(1).unwrap();
    let remaining = Transform::from_xyz(4.0, 5.0, 6.0);
    assert!(document.bake_mesh_transform(0, remaining).unwrap());
    let document = GlbStructure::from_bytes(&document.encode().unwrap()).unwrap();
    assert_eq!(document.node_transform(0).unwrap(), remaining);
    assert!(document.node_world_matrix(1).unwrap().abs_diff_eq(child, 1.0e-5));
    let primitive = &document.json["meshes"][0]["primitives"][0];
    let index = index_field(&primitive["attributes"], "POSITION").unwrap();
    let floats = super::super::reader::read_accessor(&document.json, &[document.binary.clone()], index, 3).unwrap();
    for (before, after) in positions.chunks_exact(3).zip(floats.chunks_exact(3)) {
        assert!(world.transform_point3(Vec3::from_slice(before))
            .abs_diff_eq(remaining.to_matrix().transform_point3(Vec3::from_slice(after)), 1.0e-5));
    }
}

#[test]
fn writes_real_folder_and_keeps_node_world_transform() {
    let mut document = fixture(
        &json!({
            "asset": {"version": "2.0"},
            "scenes": [{"nodes": [0]}],
            "nodes": [
                {"name": "来源", "translation": [4, 0, 0], "children": [1], "extras": {"custom": true}},
                {"name": "原名", "translation": [2, 0, 0]},
            ],
        }),
        &[],
    );
    let world = document.node_world_matrix(1).unwrap();
    let root = GlbParent::Scene(0);
    let folder = document.create_folder(root, "新组").unwrap();
    document.rename_node(1, "石头").unwrap();
    document.move_node(1, GlbParent::Node(folder)).unwrap();

    let bytes = document.encode().unwrap();
    let mut saved = GlbStructure::from_bytes(&bytes).unwrap();
    assert_eq!(saved.scene_index(), Some(0));
    assert!(saved.children(root).unwrap()[1].folder);
    let mesh = &saved.children(GlbParent::Node(folder)).unwrap()[0];
    assert_eq!((mesh.index, mesh.name.as_str()), (1, "石头"));
    assert_eq!(saved.node_world_matrix(1).unwrap(), world);
    assert_eq!(saved.json["nodes"][0]["extras"], json!({"custom": true}));
    assert!(saved.chunks.iter().any(
        |chunk| chunk.kind == UNKNOWN_CHUNK && chunk.bytes.as_ref() == [0xde, 0xad, 0xbe, 0xef]
    ));
    let mut pose = saved.node_transform(1).unwrap();
    pose.translation.y = 2.0;
    saved.set_node_transform(1, pose).unwrap();
    assert_eq!(saved.node_transform(1).unwrap(), pose);
    assert_eq!(saved.node_transform(0).unwrap().translation, 4.0 * Vec3::X);
}

#[test]
fn socket_edits_round_trip_bone_and_weapon_children_without_reindexing() {
    use feathrise_scene_content::sockets::{RIGHT_HAND, GRIP};
    let mut glb = fixture(&json!({
        "asset":{"version":"2.0"}, "scene":0, "scenes":[{"nodes":[0,1]}],
        "nodes":[{"name":"手骨","translation":[1,2,3],"extras":{"feathrise_joint":true}},
            {"name":"剑","extras":{"author":true}}]
    }), &[]);
    let socket = glb.create_socket(0, RIGHT_HAND).unwrap();
    let grip = glb.create_socket(1, GRIP).unwrap();
    assert_eq!((socket, grip), (2, 3));
    assert_eq!(glb.json["nodes"][socket], json!({"name":RIGHT_HAND}));
    let before = glb.json.clone();
    assert!(glb.create_socket(1, RIGHT_HAND).is_err());
    assert!(glb.create_socket(1, "Socket_").is_err());
    assert!(glb.rename_node(grip, RIGHT_HAND).is_err());
    assert!(glb.remove_socket(0).is_err());
    assert_eq!(glb.json, before);
    let local = Transform::from_xyz(0.125, -0.25, 0.4).with_rotation(Quat::from_rotation_y(0.5));
    glb.set_node_transform(socket, local).unwrap();
    glb.rename_node(grip, "Socket_剑柄").unwrap();
    let mut saved = GlbStructure::from_bytes(&glb.encode().unwrap()).unwrap();
    assert_eq!(saved.node_path_in_scene(0, grip).unwrap(), ["剑", "Socket_剑柄"]);
    assert!(saved.node_world_matrix(socket).unwrap().abs_diff_eq(
        Mat4::from_translation(Vec3::new(1., 2., 3.)) * local.to_matrix(), 1e-5));
    assert_eq!(saved.json["nodes"][1]["extras"], json!({"author":true}));
    saved.remove_socket(socket).unwrap();
    assert!(saved.children(GlbParent::Node(0)).unwrap().is_empty());
    assert_eq!(saved.node(grip).unwrap().name, "Socket_剑柄");
    assert!(saved.create_socket(1, RIGHT_HAND).is_ok());
}

#[test]
fn remove_empty_folder_preserves_other_nodes_and_rejects_a_parent() {
    let mut document = fixture(&json!({
        "asset": {"version": "2.0"}, "scenes": [{"nodes": [0]}], "nodes": [{"name": "已有模型"}],
    }), &[]);
    let root = GlbParent::Scene(0);
    let folder = document.create_folder(root, "外层").unwrap();
    let child = document.create_folder(GlbParent::Node(folder), "空的").unwrap();
    assert!(document.remove_empty_folder(folder).is_err());
    assert!(document.remove_empty_folder(0).is_err());
    document.remove_empty_folder(child).unwrap();
    assert!(document.children(GlbParent::Node(folder)).unwrap().is_empty());
    document.remove_empty_folder(folder).unwrap();
    let saved = GlbStructure::from_bytes(&document.encode().unwrap()).unwrap();
    assert_eq!(saved.children(root).unwrap()[0].name, "已有模型");
    assert_eq!(saved.children(root).unwrap().len(), 1);
}

#[test]
fn remove_empty_folder_keeps_the_last_scene_root_loadable() {
    let chunks = [Chunk { kind: JSON_CHUNK, bytes: Arc::default() }];
    let bytes = encode_chunks(&chunks, &json!({
        "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": []}],
    }), &[]).unwrap();
    let mut document = GlbStructure::from_bytes(&bytes).unwrap();
    let folder = document.create_folder(GlbParent::Scene(0), "空的").unwrap();
    document.remove_empty_folder(folder).unwrap();

    let bytes = document.encode().unwrap();
    let glb = bevy::gltf::gltf::Gltf::from_slice(&bytes).unwrap();
    assert_eq!(glb.default_scene().unwrap().nodes().count(), 0);
}

#[test]
fn reparent_keeps_unchanged_animation_space_and_rejects_cycle_and_changed_basis() {
    let mut document = fixture(
        &json!({
            "asset":{"version":"2.0"},
            "scenes":[{"nodes":[0, 4]}],
            "nodes":[
                {"children":[1,2]},
                {"translation":[2,0,0], "children":[3]},
                {"translation":[2,0,0]},
                {"translation":[0,1,0]},
                {},
            ],
            "animations":[{"name":"父与子同一片段","samplers":[],
                "channels":[{"target":{"node":0,"path":"translation"}}, {"target":{"node":3,"path":"scale"}}]
            }],
        }),
        &[],
    );
    let world = document.node_world_matrix(3).unwrap();
    let animation = document.json["animations"].clone();
    document.move_node(3, GlbParent::Node(2)).unwrap();
    assert_eq!(document.node_world_matrix(3).unwrap(), world);
    assert_eq!(document.json["animations"], animation);

    let before = document.encode().unwrap();
    assert!(document.move_node(0, GlbParent::Node(3)).is_err());
    assert!(document.move_node(3, GlbParent::Node(4)).is_err());
    assert_eq!(document.encode().unwrap(), before);
}

fn animated_mesh() -> GlbStructure {
    let binary = [
        0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, // 一个三角面。
        0.0, 0.0, 1.0, 0.0, 0.0, 1.0, // TEXCOORD_0。
        0.0, 1.0, // 关键帧时间。
        0.0, 0.0, 0.0, 0.0, 1.0, 0.0, // 两个位置键。
    ]
    .into_iter()
    .flat_map(f32::to_le_bytes)
    .collect::<Vec<_>>();
    fixture(
        &json!({
            "asset":{"version":"2.0"},
            "scenes":[{"nodes":[0,2]}],
            "nodes":[
                {"name":"含动画的组","translation":[1,0,0],"children":[1]},
                {"name":"被移动节点","mesh":0},
                {"name":"共享原 Mesh 的另一个实例","mesh":0},
            ],
            "meshes":[{"name":"三角网格","primitives":[{"attributes":{"POSITION":0,"TEXCOORD_0":1},"material":0}]}],
            "materials":[{"pbrMetallicRoughness":{"baseColorTexture":{"index":0}}}],
            "textures":[{"source":0}],
            "images":[{"uri":"data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+tmh0AAAAASUVORK5CYII="}],
            "buffers":[{"byteLength":binary.len()}],
            "bufferViews":[
                {"buffer":0,"byteLength":36},
                {"buffer":0,"byteOffset":36,"byteLength":24},
                {"buffer":0,"byteOffset":60,"byteLength":8},
                {"buffer":0,"byteOffset":68,"byteLength":24},
            ],
            "accessors":[
                {"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]},
                {"bufferView":1,"componentType":5126,"count":3,"type":"VEC2"},
                {"bufferView":2,"componentType":5126,"count":2,"type":"SCALAR","min":[0],"max":[1]},
                {"bufferView":3,"componentType":5126,"count":2,"type":"VEC3"},
            ],
            "animations":[{"name":"原动作","samplers":[{"input":2,"output":3,"interpolation":"LINEAR"}],
                "channels":[{"sampler":0,"target":{"node":1,"path":"translation"}},
                            {"sampler":0,"target":{"node":2,"path":"translation"}}]
            }],
        }),
        &binary,
    )
}

#[test]
fn deferred_mesh_snapshots_preserve_history_animation_and_surfaces_without_packing_glb() {
    use crate::data::{tests::TemporaryDirectory, writer::take_glb_encodes};
    use crate::resources::Edit;

    let directory = TemporaryDirectory::new();
    let path = directory.0.join("mesh.glb");
    let original = animated_mesh().encode().unwrap();
    std::fs::write(&path, &original).unwrap();
    let mut source = AnimationDocument::load(&path).unwrap();
    source.clips[0].channels[0].keys[1].value[0] = 5.0;
    let before = Arc::new(source);
    let move_point = |document: &AnimationDocument, height: f32| {
        let old = document.structure_snapshot().unwrap();
        let (positions, indices) = old.primitive_geometry(1, 0).unwrap();
        let mut moved = positions.clone();
        moved[0].z = height;
        let mesh = old.node(1).unwrap().mesh.unwrap();
        let next = document.edit_mesh_structure_if_changed(1, |draft| {
            draft.replace_mesh_positions(1, mesh, &[PrimitivePositionEdit {
                primitive: 0, expected_positions: &positions, expected_indices: &indices, positions: &moved,
            }])
        }).unwrap().unwrap();
        assert!(next.has_structure_draft() && next.has_deferred_geometry());
        assert!(Arc::ptr_eq(document.disk_bytes(), next.disk_bytes()));
        let snapshot = next.structure_snapshot().unwrap();
        old.verify_mesh_geometry_change(&snapshot, 1).unwrap();
        assert!(Arc::ptr_eq(&snapshot, &next.structure_snapshot().unwrap()));
        assert_eq!(snapshot.primitive_geometry(1, 0).unwrap().0, moved);
        assert_eq!(snapshot.primitive_geometry(2, 0).unwrap().0[0], Vec3::ZERO);
        Arc::new(next)
    };

    take_glb_encodes();
    assert!(before.scene_author_mesh_node(1).unwrap().is_none());
    let first = move_point(&before, 0.25);
    let second = move_point(&first, 0.5);
    let first_mesh = first.source_structure();
    let second_mesh = second.source_structure();
    assert!(Arc::ptr_eq(&first_mesh.binary, &second_mesh.binary));
    assert_eq!(first_mesh.binary_len(), second_mesh.binary_len());
    assert_eq!(first_mesh.json["bufferViews"], second_mesh.json["bufferViews"]);
    let history = Edit::MeshGeometry { before: first.clone(), after: second.clone(), node: 1 };
    let mut current = (*second).clone();
    history.apply(&mut current, false).unwrap();
    assert!(current.same_geometry_source(&first));
    history.apply(&mut current, true).unwrap();
    assert!(current.same_geometry_source(&second));
    let current = current.edit_surface_if_changed(1, |draft| {
        let mesh = draft.node(1)?.mesh.unwrap();
        draft.edit_mesh_surface(1, mesh, &[(0, 0)], MeshSurfaceEdit::Create {
            color: [1., 0., 0., 1.], image: None,
        })
    }).unwrap().unwrap();
    assert_eq!(take_glb_encodes(), 0, "手势、结构读取、几何核验、历史和材质不应打包文件");
    assert_eq!(std::fs::read(&path).unwrap(), original);

    let mut saved = current.save_rebased(&path).unwrap();
    assert_eq!(take_glb_encodes(), 1, "保存时只编码最终版本");
    assert!(!saved.has_deferred_geometry() && !saved.has_structure_draft());
    assert_eq!(saved.clips[0].channels[0].keys[1].value[0], 5.);
    assert_eq!(saved.material_count(), 2);
    assert_eq!(saved.inspect_structure(|s| s.primitive_geometry(1, 0)).unwrap().0[0].z, 0.5);
    assert!(saved.disk_bytes().ends_with(&[0xde, 0xad, 0xbe, 0xef]));
    let baseline = saved.disk_bytes().clone();
    history.apply(&mut saved, false).unwrap();
    assert!(Arc::ptr_eq(&baseline, saved.disk_bytes()));
    assert_eq!(saved.inspect_structure(|s| s.primitive_geometry(1, 0)).unwrap().0[0].z, 0.25);
    assert_eq!(take_glb_encodes(), 0);
}

#[test]
fn transfer_remaps_shared_mesh_material_and_animation_and_keeps_other_indices() {
    let mut source = animated_mesh();
    let mut target = animated_mesh();
    source.json["animations"][0]["extras"]["feathrise_material_tracks"] = json!({
        "node:1":{"roughness":[{"time":0.0,"value":[0.3,0.0,0.0]}]},
        "node:2":{"color":[{"time":0.0,"value":[0.1,0.0,0.0]}]}
    });
    let offset = Mat4::from_translation(10.0 * Vec3::X);
    let world = source.node_world_matrix(1).unwrap();
    let kept = source.json["animations"].clone();
    let root = GlbParent::Scene(0);
    let new = source
        .transfer_node_to_in_space(0, &mut target, GlbParent::Node(0), offset)
        .unwrap();
    let new_node = target.children(GlbParent::Node(new)).unwrap().remove(0);
    assert_eq!(source.children(root).unwrap()[0].index, 2);
    assert_eq!(source.node(2).unwrap().mesh, Some(0));
    assert_eq!(source.json["animations"], kept);
    assert_eq!(source.json["scenes"][1]["nodes"], json!([0]));
    assert!(feathrise_scene_glb::references::is_archive_scene(&source.json["scenes"][1]));
    feathrise_scene_glb::references::validate_document(&source.json).unwrap();
    feathrise_scene_glb::references::validate_document(&target.json).unwrap();
    assert_eq!(new_node.mesh, Some(1));
    assert_eq!(target.mesh_name(1).unwrap(), Some("三角网格"));
    assert_eq!(
        target.node_world_matrix(new_node.index).unwrap(),
        offset * world
    );
    assert_eq!(target.json["textures"][1]["source"], json!(1));
    assert_eq!(
        target.json["materials"][1]["pbrMetallicRoughness"]["baseColorTexture"]["index"],
        json!(1)
    );

    let saved =
        AnimationDocument::from_glb_bytes(Path::new("target.glb"), target.encode().unwrap())
            .unwrap();
    assert_eq!(saved.clips.len(), 2);
    assert_eq!(saved.clips[0].channels.len(), 2);
    let channel = &saved.clips[1].channels[0];
    assert_eq!(channel.node, new_node.index);
    assert_eq!(channel.keys[1].value, [0.0, 1.0, 0.0]);
    let tracks = &saved.clips[1].channels;
    assert_eq!(tracks.len(), 2, "未搬移的网格不能带入当前动作");
    assert_eq!((tracks[1].node, tracks[1].path.as_str()), (new_node.index, "roughnessFactor"));
    assert_eq!(tracks[1].sample(0.0), [0.3]);
}

#[test]
fn moving_an_anchor_or_a_subtree_with_missing_dependencies_does_not_publish_either_side() {
    for dependency in ["anchor", "placement_track", "material"] {
        let mut source = animated_mesh();
        let mut target = animated_mesh();
        match dependency {
            "anchor" => source.json["nodes"].as_array_mut().unwrap().push(json!({
                "extras":{"feathrise_id":"payload","feathrise_detached_anchor":0}
            })),
            "placement_track" => source.json["animations"][0]["extras"]["feathrise_material_tracks"] =
                json!({"prop-1":{"roughness":[{"time":0.0,"value":[0.3,0.0,0.0]}]}}),
            _ => source.json["meshes"][0]["primitives"][0]["material"] = json!(98),
        }
        let originals = (source.json.clone(), target.json.clone());
        assert!(source.transfer_node_to(0, &mut target, GlbParent::Scene(0)).is_err());
        assert_eq!(originals, (source.json, target.json));
    }
}

#[test]
fn cross_file_transfer_reads_multiple_buffers_and_appends_to_uri_destination() {
    use base64::{Engine, engine::general_purpose::STANDARD};

    let mut source = animated_mesh();
    let source_data = source.binary.clone();
    let source_uri = format!("data:application/octet-stream;base64,{}", STANDARD.encode(&source_data));
    source.json["buffers"] = json!([{"byteLength": 4}, {"byteLength": source_data.len(), "uri": source_uri}]);
    for view in source.json["bufferViews"].as_array_mut().unwrap() { view["buffer"] = json!(1); }
    source.binary = Arc::from([9, 8, 7, 6]);
    source.buffers = vec![Some(source.binary.clone()), Some(source_data)];
    let expected = source.primitive_geometry(1, 0).unwrap();

    let mut target = animated_mesh();
    let target_data = target.binary.clone();
    let target_uri = format!("data:application/octet-stream;base64,{}", STANDARD.encode(&target_data));
    target.json["buffers"] = json!([{"byteLength": target_data.len(), "uri": target_uri, "extras": {"keep": true}}]);
    let target_buffer = target.json["buffers"][0].clone();
    target.binary = Arc::default();
    target.buffers = vec![Some(target_data)];
    let inserted = source.transfer_node_to_in_space(0, &mut target, GlbParent::Scene(0),
        Mat4::from_translation(Vec3::X)).unwrap();
    let child = target.node(inserted).unwrap().children[0];
    assert_eq!(target.primitive_geometry(child, 0).unwrap(), expected);
    assert_eq!(target.json["buffers"][0], target_buffer);
    assert_eq!(target.json["buffers"].as_array().unwrap().len(), 2);
    let reopened = GlbStructure::from_bytes(&target.encode().unwrap()).unwrap();
    assert_eq!(reopened.primitive_geometry(child, 0).unwrap(), expected);
    assert_eq!(reopened.json["buffers"][0], target_buffer);
    let doc = AnimationDocument::from_glb_bytes(Path::new("target.glb"), reopened.encode().unwrap()).unwrap();
    assert_eq!(doc.clips.len(), 2);
    assert_eq!(doc.clips[1].channels[0].node, child);
}

#[test]
fn failed_cross_file_move_changes_neither_document() {
    let mut source = animated_mesh();
    let mut target = animated_mesh();
    source.json["images"][0]["uri"] = json!("assets/relative.png");
    let previous_source = source.encode().unwrap();
    let previous_target = target.encode().unwrap();
    assert!(
        source
            .transfer_node_to(0, &mut target, GlbParent::Scene(0))
            .unwrap_err()
            .contains("嵌入")
    );
    assert_eq!(source.encode().unwrap(), previous_source);
    assert_eq!(target.encode().unwrap(), previous_target);
}

#[test]
fn translating_animated_root_offsets_only_its_positions_and_splits_shared_sampler() {
    for interpolation in ["STEP", "LINEAR", "CUBICSPLINE"] {
        let mut source = animated_mesh();
        let mut target = animated_mesh();
        let mut binary = source.binary.to_vec();
        let mut append = |samples: &[f32], dimensions, json: &mut Value| {
            super::super::writer::append_accessor(json, &mut binary, samples, dimensions, false)
                .unwrap()
        };
        let values: &[f32] = if interpolation == "CUBICSPLINE" {
            // 每关键帧依次是入切线、值、出切线。非零切线可发现把偏移错误加进切线的回归。
            &[
                0.1, 0.2, 0.3, 1., 1., 1., 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 2., 3., 4., 1.0, 1.1, 1.2,
            ]
        } else {
            &[1., 1., 1., 2., 3., 4.]
        };
        let positions = append(values, 3, &mut source.json);
        let rotation_values: &[f32] = if interpolation == "CUBICSPLINE" {
            &[
                0., 0., 0., 0., 0., 0., 0., 1., 0., 0., 0., 0., 0., 0., 0., 0., 0., 1., 0., 0., 0.,
                0., 0., 0.,
            ]
        } else {
            &[0., 0., 0., 1., 0., 1., 0., 0.]
        };
        let rotations = append(rotation_values, 4, &mut source.json);
        source.json["animations"][0]["samplers"] = json!([
            {"input":2, "output":positions, "interpolation":interpolation},
            {"input":2, "output":rotations, "interpolation":interpolation},
        ]);
        for (property, sampler) in [("translation", 0), ("scale", 0), ("rotation", 1)] {
            source.json["animations"][0]["channels"]
                .as_array_mut()
                .unwrap()
                .push(json!({
                    "sampler":sampler, "target":{"node":0, "path":property},
                }));
        }
        source.json["buffers"][0]["byteLength"] = json!(binary.len());
        source.binary = binary.into();
        let read_animation = |asset: &GlbStructure| {
            AnimationDocument::from_glb_bytes(Path::new("fixture.glb"), asset.encode().unwrap())
                .unwrap()
        };
        let previous = read_animation(&source);
        let previous_dst = read_animation(&target);
        let world = source.node_world_matrix(0).unwrap();
        let offset = Vec3::new(10., -2., 7.);
        let expected_adjustment = offset - Vec3::X;
        let moved = source
            .transfer_node_to_in_space(
                0,
                &mut target,
                GlbParent::Node(0),
                Mat4::from_translation(offset),
            )
            .unwrap();
        let child = target.node(moved).unwrap().children[0];
        assert_eq!(
            target.node_world_matrix(moved).unwrap(),
            Mat4::from_translation(offset) * world
        );
        assert_eq!(source.children(GlbParent::Scene(0)).unwrap()[0].index, 2);
        assert_eq!(
            read_animation(&source).clips[0].channels,
            previous.clips[0].channels
        );

        let result = read_animation(&target);
        assert_eq!(result.clips[0].channels, previous_dst.clips[0].channels);
        let clip = &result.clips[1];
        let find = |node, property| {
            clip.channels
                .iter()
                .find(|channel| channel.node == node && channel.path == property)
                .unwrap()
        };
        assert_eq!(
            find(child, "translation").keys,
            previous.clips[0].channels[0].keys
        );
        assert_eq!(
            find(moved, "scale").keys,
            previous.clips[0].channels[3].keys
        );
        assert_eq!(
            find(moved, "rotation").keys,
            previous.clips[0].channels[4].keys
        );
        for (next, original) in find(moved, "translation")
            .keys
            .iter()
            .zip(&previous.clips[0].channels[2].keys)
        {
            assert_eq!(next.time, original.time);
            assert_eq!(
                next.value,
                (Vec3::from_slice(&original.value) + expected_adjustment).to_array()
            );
            assert_eq!(next.in_tangent, original.in_tangent);
            assert_eq!(next.out_tangent, original.out_tangent);
        }
        assert_eq!(
            target.json["animations"][1]["samplers"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
    }
}
