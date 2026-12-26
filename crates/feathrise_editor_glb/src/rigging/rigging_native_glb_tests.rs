//! 使用独占暂存和内存夹具验证原生蒙皮 GLB 的读写、场景变换及文件保真。

use crate::files::Stage;
use super::*;
use std::fs;

#[path = "rigging_native_partition_tests.rs"]
mod wide_partition;
#[path = "rigging_humanoid_tests.rs"]
mod humanoid;

const TRAILING: [u8; 12] = [4, 0, 0, 0, b'T', b'E', b'S', b'T', 17, 23, 31, 47];

fn fixture() -> (Value, Vec<u8>) {
    let mut binary = Vec::new();
    for row in [
        [0.0_f32, 0.0, 0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 1.0, 0.0],
        [0.0, 1.0, 0.0, 0.0, 1.0],
        [1.0, 1.0, 0.0, 1.0, 1.0],
    ] {
        for value in row {
            binary.extend(value.to_le_bytes());
        }
    }
    for index in [0u16, 1, 2, 1, 3, 2] {
        binary.extend(index.to_le_bytes());
    }
    binary.extend([137, 80, 78, 71]); // 编码器把图像数据原样搬运，真实纹理的 GPU 检查由窗口验收完成。
    let document = json!({
        "asset":{"version":"2.0","generator":"原生绑骨夹具"},
        "extras":{"description":"保留工程扩展数据"},
        "scene":0,
        "scenes":[{"nodes":[0,2]}, {"nodes":[2],"name":"备用场景"}],
        "nodes":[
            {"name":"父节点","translation":[3.0,0.0,0.0],"children":[1]},
            {"name":"网格甲","translation":[0.0,2.0,0.0],"scale":[2.0,3.0,1.0],"mesh":0},
            {"name":"网格乙","matrix":[-1.0,0.0,0.0,0.0, 0.0,1.0,0.0,0.0, 0.0,0.0,1.0,0.0, 0.0,0.0,2.0,1.0],"mesh":0},
        ],
        "meshes":[{"name":"共享网格","extras":{"original":true},"primitives":[
            {"attributes":{"POSITION":0,"TEXCOORD_0":1},"indices":2,"material":0},
            {"attributes":{"POSITION":0,"TEXCOORD_0":1},"mode":5,"material":0}
        ]}],
        "accessors":[
            {"bufferView":0,"byteOffset":0,"componentType":5126,"count":4,"type":"VEC3","min":[0.0,0.0,0.0],"max":[1.0,1.0,0.0]},
            {"bufferView":0,"byteOffset":12,"componentType":5126,"count":4,"type":"VEC2"},
            {"bufferView":1,"componentType":5123,"count":6,"type":"SCALAR"},
        ],
        "bufferViews":[
            {"buffer":0,"byteOffset":0,"byteLength":80,"byteStride":20,"target":34962},
            {"buffer":0,"byteOffset":80,"byteLength":12,"target":34963},
            {"buffer":0,"byteOffset":92,"byteLength":4}
        ],
        "buffers":[{"byteLength":binary.len()}],
        "images":[{"bufferView":2,"mimeType":"image/png"}],
        "textures":[{"source":0}],
        "materials":[{"pbrMetallicRoughness":{"baseColorTexture":{"index":0}}}],
    });
    (document, binary)
}

fn file(document: &Value, binary: &[u8]) -> Vec<u8> {
    let mut metadata = serde_json::to_vec(document).unwrap();
    metadata.resize(metadata.len().next_multiple_of(4), b' ');
    let mut file = b"glTF".to_vec();
    let size = 28 + metadata.len() + binary.len() + TRAILING.len();
    for value in [2, size as u32, metadata.len() as u32, JSON] {
        file.extend(value.to_le_bytes());
    }
    file.extend(metadata);
    for value in [binary.len() as u32, BIN] {
        file.extend(value.to_le_bytes());
    }
    file.extend(binary);
    file.extend(TRAILING);
    file
}

fn bind_one_joint(doc: &GlbStructure) -> Result<(), String> {
    let cancel = AtomicBool::new(false);
    let model = decode(doc.encode()?, &cancel)?;
    let joint = Joint { name: "joint".into(), parent: None, position: Vec3::ZERO, rotation: Quat::IDENTITY };
    let weights = vec![VertexSkin { joints: [0; 4], weights: [1., 0., 0., 0.] }; model.geometry.vertices.len()];
    encode(model, &[joint], &weights, &cancel).map(drop)
}

#[test]
fn bone_collection_native_rigging_does_not_inherit_a_stale_lock() {
    let (mut source, binary) = fixture();
    let next = source["nodes"].as_array().unwrap().len();
    source["extras"]["feathriseBoneCollections"] = json!({"groups": [{
        "name": "旧骨架", "nodes": [next], "color": [35, 140, 90], "visible": false, "locked": true,
    }]});
    let document = GlbStructure::from_bytes(&file(&source, &binary)).unwrap();
    assert!(bind_one_joint(&document).unwrap_err().contains("集合成员"));
    source["extras"]["feathriseBoneCollections"]["groups"][0]["nodes"] = json!([]);
    bind_one_joint(&GlbStructure::from_bytes(&file(&source, &binary)).unwrap()).unwrap();
}

#[test]
fn native_rigging_respects_mesh_modifiers_before_writing_skin_attributes() {
    use feathrise_editor_animation_model::data::{MeshModifierEdit, MeshModifiers};
    let (source, binary) = fixture();
    let mut draft = GlbStructure::from_bytes(&file(&source, &binary)).unwrap();
    let options = MeshModifiers { mirror_x: true, ..Default::default() };
    draft.edit_mesh_modifiers(1, 0, MeshModifierEdit::Set(options), |_, _, _| Ok(())).unwrap();
    assert!(bind_one_joint(&draft).unwrap_err().contains("修改器"));
    let mesh = draft.node(1).unwrap().mesh.unwrap();
    let base = MeshModifierEdit::Set(MeshModifiers { show_base: true, ..options });
    draft.edit_mesh_modifiers(1, mesh, base, |_, _, _| unreachable!()).unwrap();
    bind_one_joint(&draft).unwrap();
}

#[test]
fn native_rigging_preserves_large_metadata_and_all_reference_joints() {
    let cancel = AtomicBool::new(false);
    let (mut source, binary) = fixture();
    source["extras"]["large"] = json!("x".repeat(16 * 1024 * 1024));
    let model = decode(file(&source, &binary), &cancel).unwrap();
    let joints: Vec<_> = (0..300).map(|index| Joint {
        name: format!("joint-{index}"), parent: None,
        position: Vec3::ZERO, rotation: Quat::IDENTITY,
    }).collect();
    let weights = vec![VertexSkin { joints: [299, 0, 0, 0], weights: [1.0, 0.0, 0.0, 0.0] };
        model.geometry.vertices.len()];
    let bytes = encode(model, &joints, &weights, &cancel).unwrap().into_bytes(&cancel).unwrap();
    let (reopened, payload) = container(&bytes, &cancel).unwrap();
    assert_eq!(reopened["extras"], source["extras"]);
    assert_eq!(reopened["skins"][0]["joints"].as_array().unwrap().len(), 300);
    assert_eq!(reopened["skins"][1]["joints"].as_array().unwrap().len(), 300);
    assert_eq!(&bytes[payload.start..payload.start + binary.len()], &binary);
    assert_eq!(gltf::Gltf::from_slice(&bytes).unwrap().skins().next().unwrap().joints().len(), 300);

    let stage = Stage::new(&std::env::temp_dir().join("assets")).unwrap();
    let path = stage.path("large.glb");
    fs::write(&path, &bytes).unwrap();
    assert_eq!(super::super::read_snapshot(&path, &cancel).unwrap(), bytes);
    cancel.store(true, std::sync::atomic::Ordering::Release);
    assert!(super::super::read_snapshot(&path, &cancel).is_err());
}

#[test]
fn native_rigging_remaps_high_author_joint_and_reopens_all_mesh_skins() {
    let cancel = AtomicBool::new(false);
    let (source, binary) = fixture();
    let model = decode(file(&source, &binary), &cancel).unwrap();
    let joints: Vec<_> = (0..=70_000).map(|index| Joint { name: format!("joint-{index}"), parent: None,
        position: Vec3::new(index as f32 * 0.001, 0.0, 0.0), rotation: Quat::IDENTITY }).collect();
    let mut weights = vec![VertexSkin { joints: [70_000, 0, 0, 0], weights: [0.25, 0.75, 0.0, 0.0] };
        model.geometry.vertices.len()];
    weights[8..].fill(VertexSkin { joints: [0, 70_000, 0, 0], weights: [0.6, 0.4, 0.0, 0.0] });
    assert!(output_palette(&weights, joints.len(), &AtomicBool::new(true)).is_err());
    let bytes = encode(model, &joints, &weights, &cancel).unwrap().into_bytes(&cancel).unwrap();
    let (saved, _) = container(&bytes, &cancel).unwrap();
    assert_eq!(saved["nodes"][0], source["nodes"][0]);
    assert_eq!(saved["nodes"][1]["scale"], source["nodes"][1]["scale"]);
    assert_eq!(saved["extras"], source["extras"]);
    let reopened = gltf::Gltf::from_slice(&bytes).unwrap();
    let payload = reopened.blob.as_deref().unwrap();
    let graph = NodeGraph::parse(list(&saved, "nodes").unwrap(), &cancel).unwrap();
    for (instance, node) in [1, 2].into_iter().enumerate() {
        let skin = reopened.skins().nth(instance).unwrap();
        assert_eq!(skin.joints().len(), joints.len());
        assert_eq!(skin.joints().next().unwrap().name(), Some("joint-0"));
        let high = skin.joints().nth(1).unwrap();
        assert_eq!(high.name(), Some("joint-70000"));
        let inverse = skin.reader(|_| Some(payload)).read_inverse_bind_matrices().unwrap().nth(1).unwrap();
        assert!((graph.world[high.index()] * Mat4::from_cols_array_2d(&inverse)).abs_diff_eq(graph.world[node], 1e-4));
        for primitive in reopened.meshes().nth(instance).unwrap().primitives() {
            let reader = primitive.reader(|_| Some(payload));
            let indices = reader.read_joints(0).unwrap().into_u16().next().unwrap();
            let values = reader.read_weights(0).unwrap().into_f32().next().unwrap();
            let expected = weights[instance * 8];
            for slot in 0..4 {
                assert_eq!(values[slot], expected.weights[slot]);
                if values[slot] > 0.0 {
                    assert_eq!(skin.joints().nth(indices[slot] as usize).unwrap().name(),
                        Some(if expected.joints[slot] == 70_000 { "joint-70000" } else { "joint-0" }));
                }
            }
        }
    }
}

#[test]
fn glb_preserves_original_payload_and_rest_for_each_mesh_instance() {
    let cancel = AtomicBool::new(false);
    let (source, binary) = fixture();
    let model = decode(file(&source, &binary), &cancel).unwrap();
    assert_eq!(model.geometry.parts, [0..8, 8..16]);
    assert_eq!(model.geometry.vertices[1], Vec3::new(5.0, 2.0, 0.0));
    assert_eq!(model.geometry.vertices[9], Vec3::new(-1.0, 0.0, 2.0));
    assert_eq!(model.geometry.triangles[0], [0, 1, 2]);
    assert_eq!(model.geometry.triangles[3], [6, 5, 7]);
    assert_eq!(model.geometry.triangles[4], [8, 10, 9]);

    // 刻意颠倒关节顺序。skin 使用参考索引，节点父子关系及静止姿态不依赖数组顺序。
    let joints = [
        Joint {
            name: "mixamorig:Spine".into(),
            parent: Some(1),
            position: Vec3::Y,
            rotation: Quat::from_rotation_x(0.3),
        },
        Joint {
            name: "mixamorig:Hips".into(),
            parent: None,
            position: Vec3::ZERO,
            rotation: Quat::from_rotation_y(0.4),
        },
    ];
    let mut weights = vec![
        VertexSkin {
            joints: [0, 1, 0, 0],
            weights: [0.25, 0.75, 0.0, 0.0]
        };
        16
    ];
    weights[8..].fill(VertexSkin {
        joints: [1, 0, 0, 0],
        weights: [0.5, 0.5, 0.0, 0.0],
    });
    let output = encode(model, &joints, &weights, &cancel).unwrap();
    let stage = Stage::new(&std::env::temp_dir().join("assets")).unwrap();
    let path = stage.path("rigged.glb");
    output.write(&path, &cancel).unwrap();
    assert!(output.write(&path, &cancel).is_err()); // 编码器只写独占暂存，不覆盖同名文件。
    let bytes = fs::read(path).unwrap();
    let (result, payload) = container(&bytes, &cancel).unwrap();
    assert_eq!(&bytes[payload.start..payload.start + binary.len()], &binary);
    assert_eq!(&bytes[payload.end..], &TRAILING);
    assert_eq!(result["buffers"][0]["byteLength"], payload.len());
    for field in ["asset", "extras", "images", "textures", "materials"] {
        assert_eq!(result[field], source[field]);
    }
    assert_eq!(result["scenes"][0]["nodes"], json!([0, 2, 5]));
    assert_eq!(result["scenes"][1]["nodes"], json!([2, 5]));
    assert_eq!(result["nodes"][0], source["nodes"][0]);
    assert_eq!(result["nodes"][1]["scale"], source["nodes"][1]["scale"]);
    assert_eq!(result["nodes"][2]["matrix"], source["nodes"][2]["matrix"]);
    assert_eq!(result["nodes"][1]["mesh"], 0);
    assert_eq!(result["nodes"][2]["mesh"], 1);
    assert_eq!(result["skins"][0]["joints"], json!([3, 4]));
    assert_eq!(result["skins"][1]["joints"], json!([3, 4]));
    assert!(list(&result, "animations").unwrap().is_empty());
    let reopened = gltf::Gltf::from_slice(&bytes).unwrap();
    let binary = reopened.blob.as_deref().unwrap();
    let graph = NodeGraph::parse(list(&result, "nodes").unwrap(), &cancel).unwrap();
    for (instance, node) in [1, 2].into_iter().enumerate() {
        let mesh = reopened.meshes().nth(instance).unwrap();
        assert_eq!(mesh.primitives().count(), 2);
        for primitive in mesh.primitives() {
            let reader = primitive.reader(|_| Some(binary));
            assert_eq!(
                reader.read_positions().unwrap().nth(1),
                Some([1.0, 0.0, 0.0])
            );
            assert_eq!(
                reader.read_joints(0).unwrap().into_u16().next(),
                Some(weights[instance * 8].joints.map(|joint| u16::try_from(joint).unwrap()))
            );
            assert_eq!(
                reader.read_weights(0).unwrap().into_f32().next(),
                Some(weights[instance * 8].weights)
            );
        }
        let skin = reopened.skins().nth(instance).unwrap();
        let reader = skin.reader(|_| Some(binary));
        for (joint, inverse_bind) in skin
            .joints()
            .zip(reader.read_inverse_bind_matrices().unwrap())
        {
            let rest = graph.world[joint.index()] * Mat4::from_cols_array_2d(&inverse_bind);
            assert!(rest.abs_diff_eq(graph.world[node], 1e-5));
        }
    }
}

#[test]
fn native_rigging_binds_33_mesh_nodes_and_1025_primitives() {
    const NODES: usize = 33;
    const PRIMITIVES: usize = 1025;
    let cancel = AtomicBool::new(false);
    let (mut source, binary) = fixture();
    let primitive = source["meshes"][0]["primitives"][0].clone();
    source["meshes"][0]["primitives"] = json!([primitive.clone()]);
    // 大多数节点共享网格与几何，最后一个实例补齐图元总数，并与同组选区共享祖先。
    source["meshes"].as_array_mut().unwrap().push(json!({
        "primitives": vec![primitive; PRIMITIVES - (NODES - 1)]
    }));
    source["nodes"][1]["children"] = json!((3..=NODES).collect::<Vec<_>>());
    source["nodes"].as_array_mut().unwrap().extend(
        (3..=NODES).map(|node| json!({"mesh": usize::from(node == NODES)})),
    );
    let selection = RigSelection {
        scene: 0,
        nodes: (1..=NODES).collect(),
    };
    let joints = [Joint {
        name: "mixamorig:Hips".into(),
        parent: None,
        position: Vec3::Y,
        rotation: Quat::IDENTITY,
    }];

    for selection in [None, Some(&selection)] {
        let model = decode_selection(file(&source, &binary), selection, &cancel).unwrap();
        assert_eq!(model.geometry.parts.len(), NODES);
        assert_eq!(model.geometry.triangles.len(), PRIMITIVES * 2);
        assert_eq!(model.geometry.vertices.len(), PRIMITIVES * 4);
        let (weights, _) = super::super::weights::solve(&model.geometry, &joints, &cancel).unwrap();
        let encoded = encode(model, &joints, &weights, &cancel).unwrap();
        let bytes = encoded.into_bytes(&cancel).unwrap();
        let (saved, payload) = container(&bytes, &cancel).unwrap();
        assert_eq!(&bytes[payload.start..payload.start + binary.len()], &binary);
        if let Some(selection) = selection {
            let names = HashSet::from([joints[0].name.clone()]);
            verify_selection(&bytes, selection, &names, &cancel).unwrap();
            let original = list(&source, "meshes").unwrap();
            assert_eq!(&list(&saved, "meshes").unwrap()[..original.len()], original);
            assert!(verify_selection(&bytes, selection, &names, &AtomicBool::new(true)).is_err());
        }
        let reopened = gltf::Gltf::from_slice(&bytes).unwrap();
        let mut nodes = 0;
        let mut primitives = 0;
        for node in reopened.nodes() {
            let Some(mesh) = node.mesh() else { continue };
            assert_eq!(node.skin().unwrap().joints().count(), 1);
            nodes += 1;
            for primitive in mesh.primitives() {
                let reader = primitive.reader(|_| reopened.blob.as_deref());
                assert!(reader.read_joints(0).unwrap().into_u16().eq([[0; 4]; 4]));
                assert!(reader.read_weights(0).unwrap().into_f32().eq([[1.0, 0.0, 0.0, 0.0]; 4]));
                primitives += 1;
            }
        }
        assert_eq!(nodes, NODES);
        assert_eq!(primitives, PRIMITIVES);
    }
}

fn dense_mesh(vertex_count: usize, indexed_triangles: Option<usize>) -> (Value, Vec<u8>) {
    let mut binary = Vec::new();
    let mut maximum = Vec3::ZERO;
    for vertex in 0..vertex_count {
        let triangle = vertex / 3;
        let x = (triangle % 512) as f32 * 0.002;
        let z = (triangle / 512) as f32 * 0.002;
        let point = match vertex % 3 {
            0 => Vec3::new(x, 0.0, z),
            1 => Vec3::new(x, 1.0, z),
            _ => Vec3::new(x + 0.0004, 0.5, z),
        };
        maximum = maximum.max(point);
        for value in point.to_array() {
            binary.extend(value.to_le_bytes());
        }
    }
    let positions = binary.len();
    let mut views = vec![json!({"buffer":0,"byteLength":positions,"target":34962})];
    let mut accessors = vec![json!({
        "bufferView":0,"componentType":5126,"type":"VEC3","count":vertex_count,
        "min":[0.0,0.0,0.0],"max":maximum.to_array()
    })];
    let mut primitive = json!({"attributes":{"POSITION":0}});
    if let Some(triangles) = indexed_triangles {
        // 重复使用同一组三角形索引，分别验证面数和顶点数，以及邻接边的跨批去重。
        for _ in 0..triangles {
            binary.extend([0, 1, 2]);
        }
        views.push(json!({"buffer":0,"byteOffset":positions,"byteLength":triangles * 3,"target":34963}));
        accessors.push(json!({"bufferView":1,"componentType":5121,"type":"SCALAR","count":triangles * 3}));
        primitive["indices"] = json!(1);
        binary.resize(binary.len().next_multiple_of(4), 0);
    }
    let source = json!({
        "asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],
        "meshes":[{"primitives":[primitive]}],"buffers":[{"byteLength":binary.len()}],
        "bufferViews":views,"accessors":accessors
    });
    (source, binary)
}

fn assert_dense_mesh_round_trips(vertices: usize, indexed_triangles: Option<usize>, draft: bool) {
    let cancel = AtomicBool::new(false);
    let (source, binary) = dense_mesh(vertices, indexed_triangles);
    let selection = draft.then(|| RigSelection { scene: 0, nodes: vec![0] });
    let input = Arc::new(file(&source, &binary));
    let model = decode_selection(Arc::clone(&input), selection.as_ref(), &cancel).unwrap();
    assert!(Arc::ptr_eq(&model.source, &input));
    assert_eq!(model.geometry.vertices.len(), vertices);
    assert_eq!(model.geometry.triangles.len(), indexed_triangles.unwrap_or(vertices / 3));
    let joints = [
        Joint { name: "mixamorig:Hips".into(), parent: None, position: Vec3::ZERO, rotation: Quat::IDENTITY },
        Joint { name: "mixamorig:Spine".into(), parent: Some(0), position: Vec3::Y, rotation: Quat::IDENTITY },
    ];
    let (weights, _) = super::super::weights::solve(&model.geometry, &joints, &cancel).unwrap();
    let encoded = encode(model, &joints, &weights, &cancel).unwrap();
    let names = joints.iter().map(|joint| joint.name.clone()).collect();
    let bytes = if let Some(selection) = &selection {
        let bytes = encoded.into_bytes(&cancel).unwrap();
        verify_selection(&bytes, selection, &names, &cancel).unwrap();
        bytes
    } else {
        let stage = Stage::new(&std::env::temp_dir().join("assets")).unwrap();
        let path = stage.path("dense-rigged.glb");
        encoded.write(&path, &cancel).unwrap();
        crate::files::check_output_model(&path, &names, &cancel).unwrap();
        fs::read(path).unwrap()
    };
    let reopened = gltf::Gltf::from_slice(&bytes).unwrap();
    let primitive = reopened.meshes().last().unwrap().primitives().next().unwrap();
    let data = reopened.blob.as_deref().unwrap();
    assert_eq!(&data[..binary.len()], &binary);
    let reader = primitive.reader(|_| Some(data));
    assert_eq!(reader.read_positions().unwrap().count(), vertices);
    assert!(reader.read_joints(0).unwrap().into_u16().eq(std::iter::repeat_n([0; 4], vertices)));
    assert!(reader.read_weights(0).unwrap().into_f32().eq(std::iter::repeat_n([1.0, 0.0, 0.0, 0.0], vertices)));
    if let Some(triangles) = indexed_triangles {
        assert_eq!(reader.read_indices().unwrap().into_u32().count(), triangles * 3);
    }
}

#[test]
fn native_rigging_writes_scene_draft_with_more_than_500000_vertices() {
    assert_dense_mesh_round_trips(500_001, None, true);
}

#[test]
fn native_rigging_writes_file_with_more_than_1000000_triangles() {
    assert_dense_mesh_round_trips(3, Some(1_000_001), false);
}

#[test]
fn native_rigging_checks_index_and_payload_arithmetic_before_allocating() {
    let last = u32::MAX as usize;
    assert_eq!(vertex_end(last - 1, 1).unwrap(), last);
    assert!(vertex_end(last, 1).is_err());
    assert!(vertex_end(usize::MAX, 1).is_err());
    assert!(super::super::reserved::<u64>(usize::MAX, "容量溢出").is_err());

    let cancel = AtomicBool::new(false);
    let (mut source, binary) = fixture();
    source["accessors"][0]["count"] = json!(usize::MAX);
    assert!(matches!(decode(file(&source, &binary), &cancel), Err(error) if error.contains("溢出")));
    source["accessors"][0]["count"] = json!(4);
    let mut geometry = Geometry { vertices: Vec::new(), triangles: Vec::new(), parts: Vec::new() };
    let result = primitive_geometry(
        &source, &binary, &source["meshes"][0]["primitives"][0], Mat4::IDENTITY, &mut geometry, 3, &cancel,
    );
    assert!(matches!(result, Err(error) if error.contains("GLB 可表示的文件长度")));
    assert!(geometry.vertices.is_empty() && geometry.triangles.is_empty());
}

#[test]
fn glb_rejects_missing_geometry_and_unsupported_or_corrupt_layouts() {
    let cancel = AtomicBool::new(false);
    let (source, mut binary) = fixture();
    let mut compressed = source.clone();
    compressed["extensionsUsed"] = json!(["EXT_meshopt_compression"]);
    assert!(decode(file(&compressed, &binary), &cancel).is_err());
    let mut invalid_view = source.clone();
    invalid_view["bufferViews"][0]["byteOffset"] = json!(u64::MAX);
    assert!(decode(file(&invalid_view, &binary), &cancel).is_err());
    let mut outside_scene = source.clone();
    outside_scene["scenes"][0]["nodes"] = json!([0]);
    assert!(decode(file(&outside_scene, &binary), &cancel).is_err());
    binary[80..82].copy_from_slice(&u16::MAX.to_le_bytes());
    assert!(decode(file(&source, &binary), &cancel).is_err());
    assert!(decode(file(&source, &binary), &AtomicBool::new(true)).is_err());
}

#[test]
fn selected_mesh_keeps_other_mesh_skin_animation_and_scene_unchanged() {
    let cancel = AtomicBool::new(false);
    let (mut source, mut binary) = fixture();
    source["nodes"].as_array_mut().unwrap().push(json!({"name":"mixamorig:Hips"}));
    source["scenes"][0]["nodes"].as_array_mut().unwrap().push(json!(3));
    source["skins"] = json!([{"joints":[3]}]);
    // 动画只驱动其他角色，不能成为场景中不同网格绑骨的障碍。
    let animation_start = binary.len();
    for value in [0.0_f32, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
        binary.extend(value.to_le_bytes());
    }
    source["bufferViews"].as_array_mut().unwrap().extend([
        json!({"buffer":0,"byteOffset":animation_start,"byteLength":8}),
        json!({"buffer":0,"byteOffset":animation_start + 8,"byteLength":24}),
    ]);
    source["accessors"].as_array_mut().unwrap().extend([
        json!({"bufferView":3,"componentType":5126,"count":2,"type":"SCALAR","min":[0.0],"max":[1.0]}),
        json!({"bufferView":4,"componentType":5126,"count":2,"type":"VEC3"}),
    ]);
    let skin_start = binary.len();
    for _ in 0..4 {
        for joint in [0_u16; 4] { binary.extend(joint.to_le_bytes()); }
        for weight in [1.0_f32, 0.0, 0.0, 0.0] { binary.extend(weight.to_le_bytes()); }
    }
    source["bufferViews"].as_array_mut().unwrap().push(json!({
        "buffer":0,"byteOffset":skin_start,"byteLength":96,"byteStride":24,"target":34962
    }));
    source["accessors"].as_array_mut().unwrap().extend([
        json!({"bufferView":5,"byteOffset":0,"componentType":5123,"count":4,"type":"VEC4"}),
        json!({"bufferView":5,"byteOffset":8,"componentType":5126,"count":4,"type":"VEC4"}),
    ]);
    let mut existing_mesh = source["meshes"][0].clone();
    for primitive in existing_mesh["primitives"].as_array_mut().unwrap() {
        primitive["attributes"]["JOINTS_0"] = json!(5);
        primitive["attributes"]["WEIGHTS_0"] = json!(6);
    }
    source["meshes"].as_array_mut().unwrap().push(existing_mesh);
    source["nodes"].as_array_mut().unwrap().push(json!({"name":"已有蒙皮网格","mesh":1,"skin":0}));
    source["scenes"][0]["nodes"].as_array_mut().unwrap().push(json!(4));
    source["buffers"][0]["byteLength"] = json!(binary.len());
    source["animations"] = json!([{
        "name":"已有动作",
        "samplers":[{"input":3,"output":4}],
        "channels":[{"sampler":0,"target":{"node":3,"path":"translation"}}]
    }]);
    let selection = RigSelection { scene: 0, nodes: vec![1] };
    let model = decode_selection(file(&source, &binary), Some(&selection), &cancel).unwrap();
    let joint = Joint {
        name: "mixamorig:Hips".into(), parent: None,
        position: Vec3::Y, rotation: Quat::from_rotation_y(0.4),
    };
    let weights = vec![VertexSkin { joints: [0; 4], weights: [1.0, 0.0, 0.0, 0.0] }; 8];
    let bytes = encode(model, &[joint], &weights, &cancel).unwrap().into_bytes(&cancel).unwrap();
    verify_selection(&bytes, &selection, &HashSet::from(["mixamorig:Hips".to_owned()]), &cancel).unwrap();
    let (result, payload) = container(&bytes, &cancel).unwrap();
    assert_eq!(&bytes[payload.start..payload.start + binary.len()], &binary);
    assert_eq!(&bytes[payload.end..], &TRAILING);
    assert_eq!(result["animations"], source["animations"]);
    assert_eq!(result["skins"][0], source["skins"][0]);
    assert_eq!(result["meshes"][0], source["meshes"][0]);
    assert_eq!(result["meshes"][1], source["meshes"][1]);
    assert_eq!(result["nodes"][2], source["nodes"][2]);
    assert_eq!(result["nodes"][3], source["nodes"][3]);
    assert_eq!(result["nodes"][4], source["nodes"][4]);
    assert_eq!(result["nodes"][1]["mesh"], 2);
    assert_eq!(result["nodes"][1]["skin"], 1);
    assert_eq!(result["scenes"][0]["nodes"], json!([0, 2, 3, 4, 6]));
    assert_eq!(result["scenes"][1], source["scenes"][1]);

    let reopened = gltf::Gltf::from_slice(&bytes).unwrap();
    let skin = reopened.skins().nth(1).unwrap();
    let inverse = skin.reader(|_| reopened.blob.as_deref()).read_inverse_bind_matrices().unwrap().next().unwrap();
    let graph = NodeGraph::parse(list(&result, "nodes").unwrap(), &cancel).unwrap();
    let rest = graph.world[5] * Mat4::from_cols_array_2d(&inverse);
    assert!(rest.abs_diff_eq(graph.world[1], 1e-5));
}

#[test]
fn selected_mesh_rejects_stale_or_animated_selection_and_attaches_each_scene() {
    let cancel = AtomicBool::new(false);
    let (source, binary) = fixture();
    for selection in [
        RigSelection { scene: 0, nodes: vec![] },
        RigSelection { scene: 0, nodes: vec![1, 1] },
        RigSelection { scene: 0, nodes: vec![99] },
        RigSelection { scene: 0, nodes: vec![0] },
        RigSelection { scene: 1, nodes: vec![1] },
        RigSelection { scene: 9, nodes: vec![1] },
    ] {
        assert!(decode_selection(file(&source, &binary), Some(&selection), &cancel).is_err());
    }
    let mut animated = source.clone();
    animated["animations"] = json!([{"channels":[{"target":{"node":0,"path":"translation"}}]}]);
    let selection = RigSelection { scene: 0, nodes: vec![1] };
    assert!(decode_selection(file(&animated, &binary), Some(&selection), &cancel).is_err());
    let mut skinned = source.clone();
    skinned["nodes"][1]["skin"] = json!(0);
    assert!(decode_selection(file(&skinned, &binary), Some(&selection), &cancel).is_err());

    let selection = RigSelection { scene: 1, nodes: vec![2] };
    let model = decode_selection(file(&source, &binary), Some(&selection), &cancel).unwrap();
    let joint = Joint { name: "test".into(), parent: None, position: Vec3::ZERO, rotation: Quat::IDENTITY };
    let weights = vec![VertexSkin { joints: [0; 4], weights: [1.0, 0.0, 0.0, 0.0] }; 8];
    let bytes = encode(model, &[joint], &weights, &cancel).unwrap().into_bytes(&cancel).unwrap();
    let (result, _) = container(&bytes, &cancel).unwrap();
    assert_eq!(result["scenes"][0]["nodes"], json!([0, 2, 4]));
    assert_eq!(result["scenes"][1]["nodes"], json!([2, 4]));
    assert_eq!(result["nodes"][1], source["nodes"][1]);
    assert_eq!(result["meshes"][0], source["meshes"][0]);
}

#[test]
fn reference_keeps_skin_order_and_rejects_nonuniform_axes() {
    let names = [
        "Hips",
        "Spine",
        "Spine1",
        "Spine2",
        "Neck",
        "Head",
        "LeftShoulder",
        "LeftArm",
        "LeftForeArm",
        "LeftHand",
        "LeftUpLeg",
        "LeftLeg",
        "LeftFoot",
        "LeftToeBase",
        "RightShoulder",
        "RightArm",
        "RightForeArm",
        "RightHand",
        "RightUpLeg",
        "RightLeg",
        "RightFoot",
        "RightToeBase",
    ];
    let rotation = Quat::from_rotation_y(0.7);
    let mut nodes = vec![json!({
        "name":"模板包装","children":[1],"rotation":rotation.to_array(),"scale":[0.01,0.01,0.01]
    })];
    for (i, name) in names.iter().enumerate() {
        let mut node = json!({"name":format!("mixamorig:{name}"),"translation":[0.0,2.0,0.0]});
        if i + 1 < names.len() {
            node["children"] = json!([i + 2]);
        }
        nodes.push(node);
    }
    let mut metadata = json!({
        "asset":{"version":"2.0"},"nodes":nodes,
        "skins":[{"joints":(1..=names.len()).rev().collect::<Vec<_>>()}],
    });
    let cancel = AtomicBool::new(false);
    let joints = reference(&metadata, &cancel).unwrap();
    assert_eq!(joints[0].name, "mixamorig:RightToeBase");
    assert_eq!(joints[0].parent, Some(1));
    assert_eq!(joints.last().unwrap().name, "mixamorig:Hips");
    assert_eq!(joints.last().unwrap().parent, None);
    assert!(joints[0].position.abs_diff_eq(Vec3::Y * 0.44, 1e-5));
    assert!(joints[0].rotation.dot(rotation).abs() > 0.9999);
    metadata["nodes"][0]["scale"] = json!([0.01, 0.02, 0.01]);
    assert!(reference(&metadata, &cancel).is_err());
}

#[test]
fn large_skeleton_and_node_graph_are_kept_in_full() {
    let cancel = AtomicBool::new(false);
    let mut joints: Vec<_> = (0..300).map(|index| Joint {
        name: format!("joint{index}"), parent: (index > 0).then(|| index - 1),
        position: Vec3::new(0.0, index as f32 / 300.0, 0.0), rotation: Quat::IDENTITY,
    }).collect();
    let mut document = json!({"nodes":[{"name":"mesh"}],"scenes":[{"nodes":[0]}]});
    let (_, indices, inverse) = joint_nodes(&mut document, &joints, &[0], false, &cancel).unwrap();
    assert_eq!(indices.len(), 300);
    assert_eq!(indices[299], 300);
    assert_eq!(inverse.len(), 300);
    let nodes = list(&document, "nodes").unwrap();
    assert_eq!(NodeGraph::parse(nodes, &cancel).unwrap().parents[300], Some(299));

    joints[0].parent = Some(299);
    assert!(joint_nodes(&mut document, &joints, &[0], true, &cancel).is_err());
    let many: Vec<_> = (0..8200).map(|_| json!({})).collect();
    assert_eq!(NodeGraph::parse(&many, &cancel).unwrap().parents.len(), 8200);
}
