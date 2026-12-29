//! 验证共面、交线补点、相减内壁和多材质属性来源，所有结果还要通过写出精度的闭壳检查。
use super::*;
use BooleanOperation::*;

type Part = (Vec<Vec3>, Vec<u32>);

fn cube(center: Vec3, half: Vec3) -> Part {
    let vertices = (0..8).map(|i| {
        let sign = |mask| if i & mask == 0 { -1.0 } else { 1.0 };
        center + half * Vec3::new(sign(1), sign(2), sign(4))
    }).collect();
    let indices = feathrise_scene_content::EDITABLE_CUBOID_FACES.into_iter()
        .flat_map(|[a,b,c,d]| [a,b,c,a,c,d]).map(|i| i as u32).collect();
    (vertices, indices)
}

fn volume(part: &NativePrimitiveTopology) -> f64 {
    part.indices.chunks_exact(3).map(|t| {
        let [a, b, c] = [0,1,2].map(|i| part.positions[t[i] as usize].as_dvec3());
        a.dot(b.cross(c)) / 6.0
    }).sum()
}

fn solve(parts: &[Part], split: usize, op: BooleanOperation, expected: f64) -> Vec<NativePrimitiveTopology> {
    let output = boolean_native(parts, split, op, &AtomicBool::new(false)).unwrap();
    let actual: f64 = output.iter().map(volume).sum();
    assert!((actual - expected).abs() < expected * 1e-6, "{op:?} {actual} != {expected}");
    assert_eq!(parts.len(), output.len());
    for (index, ((positions,_), part)) in parts.iter().zip(&output).enumerate() {
        assert_eq!(part.vertices.len(), part.positions.len());
        for (i, source) in part.vertices.iter().enumerate() {
            assert_eq!(matches!(source, VertexSource::Reversed(_)), op == Difference && index >= split);
            let expected = match source {
                VertexSource::Original(j) => positions[*j],
                VertexSource::Interpolated(weights) | VertexSource::Reversed(weights) => {
                    assert!((weights.iter().map(|w| w.1).sum::<f64>() - 1.).abs() < 1e-9);
                    weights.iter().map(|&(j, w)| positions[j].as_dvec3()*w).sum::<DVec3>().as_vec3()
                }
                _ => panic!("不应跨图元取属性"),
            };
            assert!(expected.abs_diff_eq(part.positions[i], 1e-6));
        }
    }
    output
}

#[test]
fn coplanar_overlap_and_shared_faces() {
    let pair = |x| [cube(Vec3::ZERO, Vec3::ONE), cube(Vec3::X*x, Vec3::ONE)];
    solve(&pair(1.), 1, Union, 12.);
    solve(&pair(1.), 1, Difference, 4.);
    solve(&pair(1.), 1, Intersection, 4.);
    solve(&pair(2.), 1, Union, 16.);
    solve(&pair(2.), 1, Difference, 8.);
    solve(&pair(0.), 1, Union, 8.);
    solve(&pair(0.), 1, Intersection, 8.);
    assert!(boolean_native(&pair(0.), 1, Difference, &Default::default()).is_err());
    assert!(boolean_native(&pair(2.), 1, Intersection, &Default::default()).is_err());
}

#[test]
fn hole_across_materials_and_rotated_tool() {
    let (vertices, indices) = cube(Vec3::ZERO, Vec3::ONE);
    let mut parts = indices.chunks_exact(6).map(|face| (vertices.clone(), face.to_vec())).collect::<Vec<_>>();
    let mut cutter = cube(Vec3::ZERO, Vec3::new(0.5, 0.5, 2.));
    for p in &mut cutter.0 {
        *p = Vec3::new(0.8*p.x - 0.6*p.y, 0.6*p.x + 0.8*p.y, p.z);
    }
    parts.push(cutter);
    let result = solve(&parts, 6, Difference, 6.);
    assert!(volume(&result[6]) < 0.0);
    assert!(result[6].vertices.iter().any(|v| matches!(v, VertexSource::Reversed(w) if w.len() > 1)));
    solve(&parts, 6, Intersection, 2.);
    solve(&parts, 6, Union, 10.);
}

#[test]
fn containment_disjoint_and_repeated_boolean() {
    let [a,b] = [cube(Vec3::ZERO, Vec3::ONE), cube(Vec3::ZERO, Vec3::splat(0.5))];
    let result = solve(&[a.clone(), b.clone()], 1, Difference, 7.);
    assert!(volume(&result[1]) < 0.0);
    let mut hollow = result.into_iter().map(|p| (p.positions,p.indices)).collect::<Vec<_>>();
    hollow.push(cube(Vec3::X, Vec3::ONE));
    solve(&hollow, 2, Intersection, 3.5);
    assert!(solve(&[a.clone(), b], 1, Union, 8.)[1].indices.is_empty());
    let apart = [a, cube(Vec3::splat(4.), Vec3::ONE)];
    solve(&apart, 1, Union, 16.);
    solve(&apart, 1, Difference, 8.);
    assert!(boolean_native(&apart, 1, Intersection, &Default::default()).is_err());
}

#[test]
fn contained_cutter_keeps_one_sided_inner_seam_after_glb_round_trip() {
    use feathrise_editor_animation_model::data::{GlbStructure, PrimitiveTopologyEdit};
    use feathrise_editor_mesh_model::source::read_native_mesh_geometry;
    use feathrise_scene_content::SCENE_SCHEMA_VERSION;
    use feathrise_scene_glb::write_scene_placements_glb;
    use serde_json::json;

    // 内置立方体逐角拆点。只标记 B 的一侧，反向后不应丢失或误标相邻面的另一侧。
    let objects = [("a", 2000), ("b", 1000)].map(|(id, size)| json!({
        "id":id, "asset_target":{"kind":"cuboid","size_mm":[size,size,size],
            "color_srgb":[128,128,128],"roughness_milli":500,"collision":true},
        "translation":[0,0,0],"yaw_degrees":0,"scale":[1,1,1]
    }));
    let scene = serde_json::from_value(json!({
        "schema_version":SCENE_SCHEMA_VERSION,"scene_id":"SCENE-cut","placements":objects
    })).unwrap();
    let bytes = write_scene_placements_glb(&scene, "scene.glb", None).unwrap();
    let glb = GlbStructure::from_bytes(&bytes).unwrap()
        .edit_surface_transaction(2, |draft| draft.set_uv_seams(2, &[(0, 0)], true)).unwrap().unwrap();
    let (points, indices) = glb.primitive_geometry(2, 0).unwrap();
    let reversed = [1, 0].map(|i| points[indices[i] as usize]);
    let cancel = AtomicBool::new(false);
    let result = glb.join_mesh_nodes(1, 2, None, true, false, &cancel, |draft, split| {
        let (mesh, parts, _) = read_native_mesh_geometry(draft, 1, &cancel)?;
        let output = solve(&parts, split, Difference, 7.);
        let edits = parts.iter().zip(&output).enumerate().map(|(primitive, ((p, i), out))|
            PrimitiveTopologyEdit { primitive, expected_positions: p, expected_indices: i,
                vertices: &out.vertices, positions: &out.positions, indices: &out.indices }
        ).collect::<Vec<_>>();
        draft.replace_editable_topology(1, mesh, &edits, output.iter().flat_map(|p| &p.faces))?;
        Ok(())
    }).unwrap();
    let saved = GlbStructure::from_bytes(&result.encode().unwrap()).unwrap();
    let edges = saved.uv_seams(1).unwrap();
    let &[(1, corner)] = edges.as_slice() else { panic!("内壁应恰有一条接缝：{edges:?}") };
    let (points, indices) = saved.primitive_geometry(1, 1).unwrap();
    let next = corner / 3 * 3 + (corner + 1) % 3;
    assert_eq!([corner, next].map(|i| points[indices[i] as usize]), reversed);
}

#[test]
fn oblique_asymmetric_operands_conserve_volume() {
    use bevy::math::Quat;
    let a = cube(Vec3::ZERO, Vec3::ONE);
    for (x, z) in [(0.65, -0.32), (1.12, 0.46), (-0.34, 0.51)] {
        let mut b = cube(Vec3::ZERO, Vec3::new(0.7, 0.35, 0.9));
        let rotation = Quat::from_rotation_x(x) * Quat::from_rotation_z(z);
        for point in &mut b.0 { *point = rotation * *point + Vec3::new(0.65, -0.37, 0.42); }
        let pair = [a.clone(), b];
        let cut: f64 = boolean_native(&pair, 1, Intersection, &Default::default())
            .unwrap_or_else(|e| panic!("{x} {z}: {e}")).iter().map(volume).sum();
        let tool = 8. * 0.7 * 0.35 * 0.9;
        assert!(cut > 0. && cut < tool);
        solve(&pair, 1, Difference, 8. - cut);
        solve(&pair, 1, Union, 8. + tool - cut);
    }
}

#[test]
fn invalid_operands_and_cancel_are_never_published() {
    let mut pair = [cube(Vec3::ZERO, Vec3::ONE), cube(Vec3::ONE, Vec3::ONE)];
    assert!(boolean_native(&pair, 1, Union, &AtomicBool::new(true)).is_err());
    solve(&pair, 1, Union, 15.);
    let overlapping = [pair[0].clone(), pair[1].clone(), cube(Vec3::splat(5.), Vec3::ONE)];
    assert!(boolean_native(&overlapping, 2, Union, &Default::default()).is_err());
    pair[1].1.truncate(33);
    assert!(boolean_native(&pair, 1, Union, &Default::default()).is_err());
    pair[1] = cube(Vec3::new(2.,2.,0.), Vec3::ONE);
    assert!(boolean_native(&pair, 1, Union, &Default::default()).is_err());
    pair[1] = cube(Vec3::splat(2.), Vec3::ONE);
    assert!(boolean_native(&pair, 1, Union, &Default::default()).is_err());
}
