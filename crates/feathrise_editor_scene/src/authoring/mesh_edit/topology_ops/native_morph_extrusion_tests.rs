//! 挤出法线来自静置画面，基础位置和形态差值各自按原角写回。

use super::*;
use crate::authoring::mesh_edit::geometry::native_world_mesh;
use feathrise_editor_animation_model::data::{GlbStructure, PrimitiveTopologyEdit};
use std::sync::atomic::AtomicBool;

fn tilted_fixture() -> Vec<u8> {
    let mut bytes = super::super::native::morph_tests::shared_nonzero_fixture();
    let parsed = bevy::gltf::gltf::binary::Glb::from_slice(&bytes).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&parsed.json).unwrap();
    let accessor = json["meshes"][0]["primitives"][0]["targets"][0]["POSITION"].as_u64().unwrap() as usize;
    let view = json["accessors"][accessor]["bufferView"].as_u64().unwrap() as usize;
    assert_eq!(json["accessors"][accessor]["count"], 8);
    assert_eq!(json["bufferViews"][view]["buffer"], 0);
    let offset = json["bufferViews"][view]["byteOffset"].as_u64().unwrap() as usize;
    let json_length = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    let start = 20 + json_length + 8 + offset;
    // 只改本轮内存夹具的形态 X 差值，让首面的静置法线与基础法线明确不同。
    for vertex in 0..8 {
        let x = if vertex & 2 == 0 { -0.4_f32 } else { 0.4_f32 };
        bytes[start + vertex * 12..start + vertex * 12 + 4].copy_from_slice(&x.to_le_bytes());
    }
    bytes
}

#[test]
fn extrusion_uses_default_morph_normal_and_round_trips_skin_and_targets() {
    let before = tilted_fixture();
    let mut document = GlbStructure::from_bytes(&before).unwrap();
    let primitives = vec![document.primitive_geometry(0, 0).unwrap()];
    let offsets = vec![document.primitive_default_morph_offsets(0, 0, 0, &AtomicBool::new(false)).unwrap()];
    let base_offsets = offsets[0].as_ref().unwrap();
    let displayed = vec![(primitives[0].0.iter().zip(base_offsets)
        .map(|(base, offset)| *base + *offset).collect(), primitives[0].1.clone())];
    let world = Mat4::from_scale_rotation_translation(Vec3::new(2.0, 0.7, 1.2),
        Quat::from_rotation_z(0.4), Vec3::new(3.0, -2.0, 0.5));
    let mesh = crate::authoring::mesh_edit::geometry::native_world_mesh_morphed(&primitives, Some(&offsets), world).unwrap();
    let reference_mesh = native_world_mesh(&displayed, world).unwrap();
    let normal = extrusion_normal_native(&primitives, &mesh, world, 0, Some(&offsets)).unwrap();
    let reference_normal = extrusion_normal_native(&displayed, &reference_mesh, world, 0, None).unwrap();
    let unshaped_normal = extrusion_normal_native(&primitives, &mesh, world, 0, None).unwrap();
    assert!(normal.abs_diff_eq(reference_normal, 1e-6));
    assert!((normal - unshaped_normal).length() > 0.01, "夹具必须区分静置形态与基础面的法线");
    let result = extrude_native(&primitives, &mesh, world, &MeshSelection::single(0), 0.25, Some(&offsets), &Default::default()).unwrap().unwrap();
    let reference = extrude_native(&displayed, &reference_mesh, world, &MeshSelection::single(0), 0.25, None, &Default::default()).unwrap().unwrap();
    let output = &result.primitives[0];
    assert_eq!(output.indices, reference.primitives[0].indices);
    let mapping = result.mesh.source_vertices();
    let reference_mapping = reference.mesh.source_vertices();
    for index in 0..output.positions.len() {
        assert!(result.mesh.vertices[mapping[index]].abs_diff_eq(
            reference.mesh.vertices[reference_mapping[index]], 2e-5),
            "挤出顶点 {index} 与静置画面的世界尺度挤出不符");
    }
    let edit = PrimitiveTopologyEdit { primitive: 0, expected_positions: &primitives[0].0,
        expected_indices: &primitives[0].1, vertices: &output.vertices,
        positions: &output.positions, indices: &output.indices };
    assert!(document.replace_mesh_topology(0, 0, &[edit]).unwrap());
    let bytes = document.encode().unwrap();
    GlbStructure::verify_mesh_geometry_transition(&before, &bytes, 0).unwrap();
    let reopened = GlbStructure::from_bytes(&bytes).unwrap();
    assert_eq!(reopened.primitive_geometry(0, 0).unwrap(), (output.positions.clone(), output.indices.clone()));
    assert_eq!(reopened.primitive_geometry(3, 0).unwrap(), primitives[0]);
    let new_mesh = reopened.node(0).unwrap().mesh.unwrap();
    assert_eq!(reopened.default_morph_weights(0, new_mesh).unwrap(), [0.5]);
    let new_offsets = reopened.primitive_default_morph_offsets(0, new_mesh, 0, &AtomicBool::new(false))
        .unwrap().unwrap();
    let mut extruded = 0;
    for (index, source) in output.vertices.iter().enumerate() {
        let (vertex, delta) = match source {
            VertexSource::Original(vertex) => (*vertex, Vec3::ZERO),
            VertexSource::Extruded { source, offset, .. } => {
                let VertexSource::Original(vertex) = source.as_ref() else { panic!("挤出必须指向原角"); };
                extruded += 1;
                (*vertex, *offset)
            }
            _ => panic!("挤出结果出现非原角来源"),
        };
        assert!(output.positions[index].abs_diff_eq(primitives[0].0[vertex] + delta, 1e-5));
        assert!(new_offsets[index].abs_diff_eq(base_offsets[vertex], 1e-5));
    }
    assert!(extruded >= 3, "必须验证真实顶帽与侧壁");
}

#[test]
fn extrusion_rejects_mismatched_morph_identity_and_keeps_the_source() {
    let primitives = vec![(vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![0, 1, 2])];
    let mesh = native_world_mesh(&primitives, Mat4::IDENTITY).unwrap();
    let before = primitives.clone();
    for offsets in [vec![], vec![Some(vec![Vec3::ZERO; 2])]] {
        assert!(extrusion_normal_native(&primitives, &mesh, Mat4::IDENTITY, 0, Some(&offsets)).is_err());
        assert!(extrude_native(&primitives, &mesh, Mat4::IDENTITY, &MeshSelection::single(0), 0.2, Some(&offsets), &Default::default()).is_err());
        assert_eq!(primitives, before, "身份失效时不能更改基础顶点或索引");
    }
    let zero = vec![Some(vec![Vec3::ZERO; 3])];
    let regular = extrude_native(&primitives, &mesh, Mat4::IDENTITY, &MeshSelection::single(0), 0.2, None, &Default::default()).unwrap().unwrap();
    let zero_result = extrude_native(&primitives, &mesh, Mat4::IDENTITY, &MeshSelection::single(0), 0.2, Some(&zero), &Default::default()).unwrap().unwrap();
    assert_eq!(zero_result.primitives[0].positions, regular.primitives[0].positions);
    assert_eq!(zero_result.primitives[0].indices, regular.primitives[0].indices);
}
