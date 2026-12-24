//! 各面用不同图元、UV 和蒙皮来源，确保实体化、阵列和圆角保留实际 GLB 属性。
use super::{super::modifier::evaluate, native_world_mesh, output_mesh, tests::skinned_glb};
use bevy::{math::{Mat4, Vec3}, gltf::gltf::{Gltf, Semantic}};
use feathrise_editor_animation_model::data::{GlbStructure, PrimitiveTopologyEdit};
use feathrise_editor_mesh_model::ModifierStep::*;
use std::sync::atomic::AtomicBool;

#[test]
fn modifiers_preserve_skin_morph_and_material_slots_and_keep_shells_closed() {
    let before = skinned_glb(1., 6);
    let document = GlbStructure::from_bytes(&before).unwrap();
    let parts = (0..6).map(|i| document.primitive_geometry(0, i).unwrap()).collect::<Vec<_>>();
    let world = Mat4::from_scale(Vec3::new(-2., 3., 0.5));
    let mesh = native_world_mesh(&parts, world).unwrap();
    let cancel = AtomicBool::new(false);
    for step in [Solidify { thickness: 0.25 }, Array { count: 3, step: Vec3::NEG_Y * 3. },
        Bevel { width: 0.25, segments: 3 }] {
        let output = evaluate(&parts, &mesh, world, step, None, &cancel).unwrap();
        let next = output_mesh(&output, None, Mat4::IDENTITY, &cancel).unwrap();
        assert!((0..next.edges().len()).all(|i| next.edge_faces(i).count() == 2));
        match step {
            Solidify { .. } => assert!(next.vertices.contains(&Vec3::splat(0.75))),
            Array { .. } => assert!(next.vertices.contains(&Vec3::new(-1., -7., -1.))),
            Bevel { .. } => {
                // 使用实际面角，排除各图元中未被引用的旧点。
                for t in 0..next.source_faces().len() {
                    for v in next.native_triangle(t).unwrap() {
                        let p = next.vertices[v].abs();
                        assert!((p.distance(Vec3::splat(0.75)) - 0.25).abs() < 1e-6);
                    }
                }
            }
            _ => unreachable!(),
        }
        let edits = parts.iter().zip(output.iter()).enumerate()
            .map(|(primitive, ((positions, indices), out))| PrimitiveTopologyEdit {
                primitive, expected_positions: positions, expected_indices: indices,
                vertices: &out.vertices, positions: &out.positions, indices: &out.indices,
            }).collect::<Vec<_>>();
        let mut glb = document.clone();
        assert!(glb.replace_mesh_topology(0, 0, &edits).unwrap());
        let bytes = glb.encode().unwrap();
        GlbStructure::verify_mesh_geometry_transition(&before, &bytes, 0).unwrap();
        let parsed = Gltf::from_slice(&bytes).unwrap();
        assert!(parsed.nodes().any(|node| node.skin().is_some()));
        let result = parsed.meshes().next().unwrap();
        assert_eq!(result.primitives().count(), 6);
        for (index, p) in result.primitives().enumerate() {
            let count = output[index].positions.len();
            assert_eq!(p.material().index(), Some(index));
            assert_eq!(p.morph_targets().next().unwrap().positions().unwrap().count(), count);
            for attribute in [Semantic::TexCoords(0), Semantic::Normals, Semantic::Joints(0), Semantic::Weights(0)] {
                assert_eq!(p.get(&attribute).unwrap().count(), count);
            }
            let reader = p.reader(|_| parsed.blob.as_deref());
            let joints = reader.read_joints(0).unwrap().into_u16();
            let weights = reader.read_weights(0).unwrap().into_f32();
            for (joint, weight) in joints.zip(weights) {
                let first = joint.iter().zip(weight).filter(|(id, _)| **id == 0).map(|(_, w)| w).sum::<f32>();
                assert!((first - 0.25).abs() < 1e-6);
            }
            if !matches!(step, Bevel { .. }) {
                // 副本保留原角 UV 与形态差值，内壳只有法线翻向。
                let uv = reader.read_tex_coords(0).unwrap().into_f32().collect::<Vec<_>>();
                let morph = reader.read_morph_targets().next().unwrap().0.unwrap().collect::<Vec<_>>();
                let normals = reader.read_normals().unwrap().collect::<Vec<_>>();
                for i in parts[index].0.len()..count {
                    let source = i % parts[index].0.len();
                    assert_eq!(uv[i], uv[source]);
                    assert_eq!(morph[i], morph[source]);
                    let expected = if matches!(step, Solidify { .. }) { Vec3::NEG_Y } else { Vec3::Y };
                    assert_eq!(Vec3::from_array(normals[i]), expected);
                }
            }
        }
    }
    for step in [Bevel { width: 1., segments: 2 }, Solidify { thickness: 2. },
        Array { count: 3, step: Vec3::ZERO }, Array { count: u32::MAX, step: Vec3::X },
        Bevel { width: 0.2, segments: u32::MAX }] {
        assert!(evaluate(&parts, &mesh, world, step, None, &cancel).is_err());
    }
    assert!(evaluate(&parts, &mesh, world, Solidify { thickness: 0.1 }, None, &AtomicBool::new(true)).is_err());
}
