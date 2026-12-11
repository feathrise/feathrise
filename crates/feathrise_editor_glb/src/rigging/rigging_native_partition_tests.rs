//! 跨 GLB 单 skin 位宽的文件和草稿写出回归。使用确定的求权行核验完整回执与分片读回。

use super::*;

const DRAWN: usize = 65_538; // 整三角形，实际绘制影响超过 65,536 个局部关节槽。
const VERTICES: usize = DRAWN + 1; // 最后一个原顶点未被三角形引用，仍应可重新编辑。

fn wide_source(draft: bool) -> (Value, Vec<u8>) {
    let (mut source, mut binary) = dense_mesh(VERTICES, None);
    let offset = binary.len();
    for vertex in 0..DRAWN as u32 {
        binary.extend(vertex.to_le_bytes());
    }
    source["bufferViews"].as_array_mut().unwrap().push(json!({
        "buffer":0,"byteOffset":offset,"byteLength":DRAWN * 4,"target":34963
    }));
    source["accessors"].as_array_mut().unwrap().push(json!({
        "bufferView":1,"componentType":5125,"count":DRAWN,"type":"SCALAR"
    }));
    source["meshes"][0]["primitives"][0]["indices"] = json!(1);
    source["meshes"][0]["primitives"][0]["material"] = json!(0);
    source["materials"] = json!([{"name":"原材质","pbrMetallicRoughness":{"baseColorFactor":[0.2,0.4,0.6,1.0]}}]);
    source["nodes"] = json!([
        {"mesh":0,"name":"宽蒙皮","scale":[-2.0,1.5,1.0]},
        {"mesh":0,"name":"共用原网格","translation":[7.0,1.0,0.0]}
    ]);
    source["scenes"][0]["nodes"] = json!([0, 1]);
    if draft {
        let time = binary.len();
        for value in [0.0_f32, 1.0, 7.0, 1.0, 0.0, 8.0, 1.0, 0.0] {
            binary.extend(value.to_le_bytes());
        }
        source["bufferViews"].as_array_mut().unwrap().extend([
            json!({"buffer":0,"byteOffset":time,"byteLength":8}),
            json!({"buffer":0,"byteOffset":time+8,"byteLength":24}),
        ]);
        source["accessors"].as_array_mut().unwrap().extend([
            json!({"bufferView":2,"componentType":5126,"count":2,"type":"SCALAR","min":[0.0],"max":[1.0]}),
            json!({"bufferView":3,"componentType":5126,"count":2,"type":"VEC3"}),
        ]);
        source["animations"] = json!([{"name":"其他节点位移","samplers":[{"input":2,"output":3}],
            "channels":[{"sampler":0,"target":{"node":1,"path":"translation"}}]}]);
    }
    source["buffers"][0]["byteLength"] = json!(binary.len());
    (source, binary)
}

fn first_joint(joint: usize) -> VertexSkin {
    VertexSkin { joints: [joint, 0, 0, 0], weights: [1.0, 0.0, 0.0, 0.0] }
}

fn assert_native_partition_round_trip(draft: bool) {
    let cancel = AtomicBool::new(false);
    let (source, binary) = wide_source(draft);
    let selection = draft.then(|| RigSelection { scene: 0, nodes: vec![0] });
    let model = decode_selection(file(&source, &binary), selection.as_ref(), &cancel).unwrap();
    let joints: Vec<_> = (0..VERTICES).map(|slot| Joint {
        name: format!("joint-{slot}"), parent: (slot != 0).then_some(0),
        position: Vec3::new(slot as f32 * 0.001, 0.0, 0.0), rotation: Quat::IDENTITY,
    }).collect();
    let names = joints.iter().map(|joint| joint.name.clone()).collect();
    let mut weights: Vec<_> = (0..VERTICES).map(first_joint).collect();
    if !draft {
        // 同网格的普通实例使用另一种槽顺序，必须仍指向同一个高编号关节节点。
        weights.extend(std::iter::repeat_n(first_joint(VERTICES - 1), VERTICES));
    }
    let encoded = encode(model, &joints, &weights, &cancel).unwrap();
    let bytes = if let Some(selection) = &selection {
        let bytes = encoded.into_bytes(&cancel).unwrap();
        verify_selection(&bytes, selection, &names, &cancel).unwrap();
        assert!(verify_selection(&bytes, selection, &names, &AtomicBool::new(true)).is_err());
        bytes
    } else {
        let stage = Stage::new(&std::env::temp_dir().join("assets")).unwrap();
        let path = stage.path("wide-native-rig.glb");
        encoded.write(&path, &cancel).unwrap();
        crate::files::check_output_model(&path, &names, &cancel).unwrap();
        fs::read(path).unwrap()
    };
    let (output, payload) = container(&bytes, &cancel).unwrap();
    assert_eq!(&bytes[payload.start..payload.start + binary.len()], &binary);
    assert!(bytes.ends_with(&TRAILING));
    assert_eq!(output["materials"], source["materials"]);
    assert_eq!(output["animations"], source["animations"]);
    assert_eq!(output["nodes"][0]["name"], source["nodes"][0]["name"]);
    assert_eq!(output["nodes"][0]["scale"], source["nodes"][0]["scale"]);
    assert_eq!(output["nodes"][1]["translation"], source["nodes"][1]["translation"]);
    if draft { assert_eq!(output["nodes"][1], source["nodes"][1]); }

    let structure = GlbStructure::from_bytes(&bytes).unwrap();
    let authored = structure.author_skin_parts(&cancel).unwrap();
    assert_eq!(authored.nodes.len(), 1);
    let author = &authored.nodes[&0];
    assert!(author.parts.len() >= 2);
    let rows = author.weights[&0];
    assert_eq!(rows.count, VERTICES);
    for (vertex, row) in rows.bytes.chunks_exact(32).enumerate() {
        assert_eq!(u32::from_le_bytes(row[..4].try_into().unwrap()) as usize, vertex);
        assert_eq!(f32::from_le_bytes(row[16..20].try_into().unwrap()), 1.0);
    }
    let reopened = gltf::Gltf::from_slice(&bytes).unwrap();
    let gpu_data = reopened.blob.as_deref().unwrap();
    let original_mesh = reopened.meshes().nth(author.mesh).unwrap();
    let original = original_mesh.primitives().next().unwrap();
    assert_eq!(original.material().index(), Some(0));
    let positions: Vec<_> = original.reader(|_| Some(gpu_data)).read_positions().unwrap().collect();
    assert_eq!(positions.len(), VERTICES);
    let rig = reopened.skins().nth(author.skin).unwrap();
    assert!(rig.joints().map(|joint| joint.index()).eq(2..(VERTICES + 2)));
    assert_eq!(rig.skeleton().unwrap().index(), VERTICES + 2);
    assert_eq!(reopened.nodes().nth(2).unwrap().children().len(), VERTICES - 1);
    let graph = NodeGraph::parse(list(&output, "nodes").unwrap(), &cancel).unwrap();
    let mut drawn = vec![false; DRAWN];
    for piece in &author.parts {
        let node = reopened.nodes().nth(piece.node).unwrap();
        let mesh = node.mesh().unwrap();
        let primitive = mesh.primitives().next().unwrap();
        assert_eq!(primitive.material().index(), Some(0));
        let skin = node.skin().unwrap();
        let piece_joints: Vec<_> = skin.joints().map(|joint| joint.index()).collect();
        assert!(piece_joints.len() <= usize::from(u16::MAX) + 1);
        let reader = primitive.reader(|_| Some(gpu_data));
        let inverse: Vec<_> = skin.reader(|_| Some(gpu_data)).read_inverse_bind_matrices().unwrap().collect();
        let vertices = reader.read_positions().unwrap().zip(reader.read_joints(0).unwrap().into_u16())
            .zip(reader.read_weights(0).unwrap().into_f32());
        assert_eq!(vertices.len(), piece.vertices.len() / 4);
        for (local, ((position, slots), weights)) in vertices.enumerate() {
            let vertex = piece.author_vertex(local).unwrap() as usize;
            assert!(!std::mem::replace(&mut drawn[vertex], true));
            assert_eq!(position, positions[vertex]);
            assert_eq!(weights, [1.0, 0.0, 0.0, 0.0]);
            let slot = slots[0] as usize;
            assert_eq!(piece_joints[slot], vertex + 2);
            let world = graph.world[piece_joints[slot]] * Mat4::from_cols_array_2d(&inverse[slot]);
            assert!(world.abs_diff_eq(graph.world[0], 1e-4));
        }
        for (corner, index) in reader.read_indices().unwrap().into_u32().enumerate() {
            let triangle = piece.author_element(corner / 3).unwrap() as usize;
            assert_eq!(piece.author_vertex(index as usize), Some((triangle * 3 + corner % 3) as u32));
        }
    }
    assert!(drawn.into_iter().all(|seen| seen));
    if !draft {
        let other = reopened.nodes().nth(1).unwrap();
        let skin = other.skin().unwrap();
        let high = skin.joints().next().unwrap();
        assert_eq!(high.index(), VERTICES + 1);
        let inverse = skin.reader(|_| Some(gpu_data)).read_inverse_bind_matrices().unwrap().next().unwrap();
        let rest = graph.world[high.index()] * Mat4::from_cols_array_2d(&inverse);
        assert!(rest.abs_diff_eq(graph.world[1], 1e-4));
        let mesh = other.mesh().unwrap();
        assert_ne!(mesh.index(), author.mesh);
        let primitive = mesh.primitives().next().unwrap();
        let reader = primitive.reader(|_| Some(gpu_data));
        assert!(reader.read_joints(0).unwrap().into_u16().all(|slots| slots[0] == 0));
        assert!(reader.read_weights(0).unwrap().into_f32().all(|weights| weights[0] == 1.0));
    }
}

#[test]
fn native_rigging_partitions_over_u16_nonzero_joint_influences_in_real_file() {
    assert_native_partition_round_trip(false);
}

#[test]
fn native_rigging_partitions_over_u16_nonzero_joint_influences_in_scene_draft() {
    assert_native_partition_round_trip(true);
}
