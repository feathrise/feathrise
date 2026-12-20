//! 线性拓扑操作以文件静置形态为工作几何，同时保留基础顶点及每个形态目标。

use super::*;
use feathrise_editor_animation_model::data::{GlbStructure, PrimitiveTopologyEdit};
use std::sync::atomic::AtomicBool;

fn run(operation: usize, primitives: &[(Vec<Vec3>, Vec<u32>)], mesh: &WorldMesh, world: Mat4,
    offsets: Option<&[Option<Vec<Vec3>>]>) -> NativeSubdivision {
    match operation {
        0 => {
            // 夹具首面 x 恒为 -1，沿变化的 y 切割才能产生真实交点。
            let origin = world.transform_point3(Vec3::new(0.0, 0.2, 0.0));
            let normal = Mat3::from_mat4(world).inverse().transpose() * Vec3::Y;
            knife_native(primitives, mesh, world, origin, normal, offsets, &Default::default()).unwrap().unwrap()
        }
        1 => {
            let source = mesh.source_vertices();
            let indices = &primitives[0].1;
            let endpoints = [source[indices[0] as usize], source[indices[2] as usize]];
            let edge = mesh.edges().iter().position(|edge|
                edge.contains(&endpoints[0]) && edge.contains(&endpoints[1])).unwrap();
            loop_cut_native(primitives, mesh, world, MeshElementKind::Edge,
                &MeshSelection::single(edge), 0.5, offsets, &Default::default()).unwrap().unwrap()
        }
        2 => inset_native(primitives, mesh, world, MeshElementKind::Face,
            &MeshSelection::single(0), 0.05, offsets, &Default::default()).unwrap().unwrap(),
        _ => unreachable!(),
    }
}

#[test]
fn linear_operations_match_displayed_geometry_and_round_trip_nonzero_morph() {
    let before = super::morph_tests::shared_nonzero_fixture();
    let world = Mat4::from_scale_rotation_translation(Vec3::new(2.0, 0.7, 1.2),
        Quat::from_rotation_z(0.4), Vec3::new(3.0, -2.0, 0.5));
    for operation in 0..3 {
        let mut document = GlbStructure::from_bytes(&before).unwrap();
        let primitives = vec![document.primitive_geometry(0, 0).unwrap()];
        let offsets = vec![document.primitive_default_morph_offsets(0, 0, 0, &AtomicBool::new(false)).unwrap()];
        let base_offsets = offsets[0].as_ref().unwrap();
        let displayed = vec![(primitives[0].0.iter().zip(base_offsets)
            .map(|(base, offset)| *base + *offset).collect(), primitives[0].1.clone())];
        let mesh = feathrise_editor_mesh_model::geometry::native_world_mesh_morphed(&primitives, Some(&offsets), world).unwrap();
        let reference_mesh = native_world_mesh(&displayed, world).unwrap();
        let result = run(operation, &primitives, &mesh, world, Some(&offsets));
        let reference = run(operation, &displayed, &reference_mesh, world, None);
        let output = &result.primitives[0];
        assert_eq!(output.indices, reference.primitives[0].indices);
        assert_eq!(output.positions.len(), reference.primitives[0].positions.len());
        let mapping = result.mesh.source_vertices();
        let reference_mapping = reference.mesh.source_vertices();
        assert!(output.positions.len() > primitives[0].0.len(), "拓扑操作必须实际生成顶点");
        if operation == 0 {
            let cut_vertices = (primitives[0].0.len()..output.positions.len()).filter(|&index| {
                let local = world.inverse().transform_point3(result.mesh.vertices[mapping[index]]);
                (local.y - 0.2).abs() < 1e-5
            }).count();
            assert!(cut_vertices >= 2, "刀切结果必须落在静置形态的真实切割平面上");
        }
        for index in 0..output.positions.len() {
            assert!(result.mesh.vertices[mapping[index]].abs_diff_eq(
                reference.mesh.vertices[reference_mapping[index]], 2e-5),
                "操作 {operation} 的工作顶点 {index} 与静置画面对照不符");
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
        for (index, source) in output.vertices.iter().enumerate() {
            let weights = match source {
                VertexSource::Original(vertex) => vec![(*vertex, 1.0)],
                VertexSource::Interpolated(weights) => weights.clone(),
                _ => panic!("线性拓扑操作只能引用原顶点或插值来源"),
            };
            let base = weights.iter().fold(Vec3::ZERO, |sum, &(vertex, weight)|
                sum + primitives[0].0[vertex] * weight as f32);
            let offset = weights.iter().fold(Vec3::ZERO, |sum, &(vertex, weight)|
                sum + base_offsets[vertex] * weight as f32);
            assert!(output.positions[index].abs_diff_eq(base, 1e-5));
            assert!(new_offsets[index].abs_diff_eq(offset, 1e-5));
        }
    }
}
