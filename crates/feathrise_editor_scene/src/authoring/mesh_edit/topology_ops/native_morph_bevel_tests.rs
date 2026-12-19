//! 在默认形态画面中倒角后，基础网格和各目标仍需共享同一角点来源。

use super::*;
use feathrise_editor_animation_model::data::{GlbStructure, PrimitiveTopologyEdit};
use std::sync::atomic::AtomicBool;

fn skewed_fixture() -> Vec<u8> {
    let bytes = super::tests::skinned_glb(1.0, 6);
    let parsed = bevy::gltf::gltf::binary::Glb::from_slice(&bytes).unwrap();
    let mut json: serde_json::Value = serde_json::from_slice(&parsed.json).unwrap();
    json["meshes"][0]["weights"] = serde_json::json!([0.5]);
    json["nodes"].as_array_mut().unwrap().push(serde_json::json!({"mesh":0,"skin":0}));
    json["scenes"][0]["nodes"].as_array_mut().unwrap().push(serde_json::json!(3));
    let accessor = json["meshes"][0]["primitives"][0]["targets"][0]["POSITION"].as_u64().unwrap() as usize;
    let view = json["accessors"][accessor]["bufferView"].as_u64().unwrap() as usize;
    assert_eq!(json["accessors"][accessor]["count"], 8);
    assert_eq!(json["bufferViews"][view]["buffer"], 0);
    let offset = json["bufferViews"][view]["byteOffset"].as_u64().unwrap() as usize;
    let mut binary = parsed.bin.as_deref().unwrap().to_vec();
    // 非均匀目标使静置形状发生剪切，不能把基础网格的倒角结果冒充画面结果。
    for vertex in 0..8 {
        let x = if vertex & 2 == 0 { -0.4_f32 } else { 0.4_f32 };
        binary[offset + vertex * 12..offset + vertex * 12 + 4].copy_from_slice(&x.to_le_bytes());
    }
    let mut json = serde_json::to_vec(&json).unwrap();
    json.resize(json.len().next_multiple_of(4), b' ');
    let mut output = b"glTF".to_vec();
    output.extend(2_u32.to_le_bytes());
    output.extend(((28 + json.len() + binary.len()) as u32).to_le_bytes());
    output.extend((json.len() as u32).to_le_bytes());
    output.extend(b"JSON");
    output.extend(json);
    output.extend((binary.len() as u32).to_le_bytes());
    output.extend(b"BIN\0");
    output.extend(binary);
    output
}

#[test]
fn bevel_uses_morphed_world_geometry_and_round_trips_each_material_and_target() {
    let before = skewed_fixture();
    let mut document = GlbStructure::from_bytes(&before).unwrap();
    let primitives = (0..6).map(|part| document.primitive_geometry(0, part).unwrap()).collect::<Vec<_>>();
    let offsets = (0..6).map(|part| document.primitive_default_morph_offsets(
        0, 0, part, &AtomicBool::new(false)).unwrap()).collect::<Vec<_>>();
    let displayed = primitives.iter().zip(&offsets).map(|((positions, indices), offsets)| {
        let offsets = offsets.as_ref().unwrap();
        (positions.iter().zip(offsets).map(|(point, delta)| *point + *delta).collect(), indices.clone())
    }).collect::<Vec<_>>();
    let world = Mat4::from_scale_rotation_translation(Vec3::new(2.0, 0.7, 1.2),
        Quat::from_rotation_z(0.4), Vec3::new(3.0, -2.0, 0.5));
    let mesh = native_world_mesh_morphed(&primitives, Some(&offsets), world).unwrap();
    let reference_mesh = native_world_mesh(&displayed, world).unwrap();
    let endpoints = [displayed[0].0[0], displayed[0].0[1]].map(|point| world.transform_point3(point));
    let edge = mesh.edges().iter().position(|&[a, b]| endpoints.contains(&mesh.vertices[a])
        && endpoints.contains(&mesh.vertices[b])).unwrap();
    let selected = MeshSelection::single(edge);
    let actual = bevel_native(&primitives, &mesh, world, MeshElementKind::Edge, &selected, 0.1, Some(&offsets), &Default::default())
        .unwrap().unwrap();
    let reference = bevel_native(&displayed, &reference_mesh, world, MeshElementKind::Edge, &selected, 0.1, None, &Default::default())
        .unwrap().unwrap();
    let mapping = actual.mesh.source_vertices();
    let reference_mapping = reference.mesh.source_vertices();
    let mut offset = 0;
    for (part, (actual_part, reference_part)) in actual.primitives.iter().zip(reference.primitives.iter()).enumerate() {
        assert_eq!(actual_part.indices, reference_part.indices, "图元 {part} 的倒角拓扑不一致");
        assert_eq!(actual_part.positions.len(), reference_part.positions.len());
        for index in 0..actual_part.positions.len() {
            assert!(actual.mesh.vertices[mapping[offset + index]].abs_diff_eq(
                reference.mesh.vertices[reference_mapping[offset + index]], 2e-5),
                "图元 {part} 顶点 {index} 没有跟随静置形态画面");
        }
        offset += actual_part.positions.len();
    }
    let edits = actual.primitives.iter().enumerate().map(|(part, output)| PrimitiveTopologyEdit {
        primitive: part, expected_positions: &primitives[part].0, expected_indices: &primitives[part].1,
        vertices: &output.vertices, positions: &output.positions, indices: &output.indices,
    }).collect::<Vec<_>>();
    assert!(document.replace_mesh_topology(0, 0, &edits).unwrap());
    let bytes = document.encode().unwrap();
    GlbStructure::verify_mesh_geometry_transition(&before, &bytes, 0).unwrap();
    let reopened = GlbStructure::from_bytes(&bytes).unwrap();
    let new_mesh = reopened.node(0).unwrap().mesh.unwrap();
    assert_eq!(reopened.default_morph_weights(0, new_mesh).unwrap(), [0.5]);
    let parsed = bevy::gltf::gltf::Gltf::from_slice(&bytes).unwrap();
    let loaded_mesh = parsed.meshes().nth(new_mesh).unwrap();
    let mut saw_bevel = false;
    for (part, output) in actual.primitives.iter().enumerate() {
        assert_eq!(reopened.primitive_geometry(0, part).unwrap(), (output.positions.clone(), output.indices.clone()));
        assert_eq!(reopened.primitive_geometry(3, part).unwrap(), primitives[part], "共享节点不能被改写");
        let new_offsets = reopened.primitive_default_morph_offsets(0, new_mesh, part, &AtomicBool::new(false))
            .unwrap().unwrap();
        let loaded = loaded_mesh.primitives().nth(part).unwrap();
        let reader = loaded.reader(|_| parsed.blob.as_deref());
        let skin_joints = reader.read_joints(0).unwrap().into_u16().collect::<Vec<_>>();
        let skin_weights = reader.read_weights(0).unwrap().into_f32().collect::<Vec<_>>();
        assert_eq!((skin_joints.len(), skin_weights.len()), (output.positions.len(), output.positions.len()));
        for (index, source) in output.vertices.iter().enumerate() {
            let (source_part, weights) = match source {
                VertexSource::Original(vertex) => (part, vec![(*vertex, 1.0)]),
                VertexSource::Interpolated(weights) => (part, weights.clone()),
                VertexSource::Beveled(corner) => (corner.source.primitive, corner.source.weights.clone()),
                _ => panic!("倒角结果出现不支持的顶点来源"),
            };
            let expected = weights.iter().fold(Vec3::ZERO, |sum, &(vertex, weight)|
                sum + offsets[source_part].as_ref().unwrap()[vertex] * weight as f32);
            assert!(new_offsets[index].abs_diff_eq(expected, 2e-5), "倒角角点必须保留形态目标来源");
            for (joint, expected) in [(0, 0.25_f32), (1, 0.75)] {
                let actual = skin_joints[index].iter().zip(skin_weights[index]).filter_map(|(&id, value)|
                    (id == joint).then_some(value)).sum::<f32>();
                assert!((actual - expected).abs() < 1e-5, "倒角后的关节来源发生变化");
            }
            saw_bevel |= matches!(source, VertexSource::Beveled(_));
        }
    }
    assert!(saw_bevel, "必须覆盖真实倒角新面");
}

#[test]
fn bevel_rejects_mismatched_morph_identity_without_changing_sources() {
    let primitives = vec![(vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![0, 1, 2])];
    let mesh = native_world_mesh(&primitives, Mat4::IDENTITY).unwrap();
    let before = primitives.clone();
    for offsets in [vec![], vec![Some(vec![Vec3::ZERO; 2])]] {
        assert!(bevel_native(&primitives, &mesh, Mat4::IDENTITY, MeshElementKind::Edge,
            &MeshSelection::single(0), 0.1, Some(&offsets), &Default::default()).is_err());
        assert_eq!(primitives, before, "身份失效时不能改写作者网格");
    }
}
