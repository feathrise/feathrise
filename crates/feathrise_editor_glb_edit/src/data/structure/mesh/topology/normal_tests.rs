//! 法线工具通过原生网格事务写回，校验共享节点与真实 GLB 重读。
use super::*;

#[test]
fn flipped_corners_preserve_skin_uv_custom_attributes_morph_and_remap_seam() {
    let mut glb = fixture();
    let part = &mut glb.json["meshes"][0]["primitives"][0];
    part["attributes"]["_CUSTOM"] = json!(4);
    part["targets"][0]["NORMAL"] = json!(7);
    assert!(glb.set_uv_seams(0, &[(0,0)], true).unwrap());
    let mesh = glb.node(0).unwrap().mesh.unwrap();
    let (left, a) = glb.primitive_geometry(0, 0).unwrap();
    let (right, b) = glb.primitive_geometry(0, 1).unwrap();
    let mut points = left.clone();
    points.extend_from_slice(&left[..3]);
    let keep = (0..left.len()).map(VertexSource::Original).collect::<Vec<_>>();
    let mut vertices = keep.clone();
    vertices.extend((0..3).map(VertexSource::Flipped));
    let edits = [
        PrimitiveTopologyEdit { primitive: 0, expected_positions: &left, expected_indices: &a,
            vertices: &vertices, positions: &points, indices: &[4,6,5] },
        PrimitiveTopologyEdit { primitive: 1, expected_positions: &right, expected_indices: &b,
            vertices: &keep, positions: &right, indices: &b },
    ];
    assert!(glb.replace_editable_topology(0, mesh, &edits, std::iter::empty()).unwrap());
    let bytes = glb.encode().unwrap();
    bevy::gltf::gltf::Gltf::from_slice(&bytes).unwrap();
    let saved = GlbStructure::from_bytes(&bytes).unwrap();
    let mesh = saved.node(0).unwrap().mesh.unwrap();
    assert_eq!(saved.node(1).unwrap().mesh, Some(0));
    assert_eq!(saved.uv_seams(0).unwrap(), [(0,2)]);
    assert!(saved.uv_seams(1).unwrap().is_empty());
    for attr in ["POSITION", "TEXCOORD_0", "JOINTS_0", "WEIGHTS_0", "COLOR_0", "_CUSTOM"] {
        assert_eq!(components(&saved, 0, 0, attr, 1), components(&saved, mesh, 0, attr, 5));
    }
    assert_eq!(components(&saved, mesh, 0, "NORMAL", 5), [0., 0., -1.]);
    assert_eq!(components(&saved, mesh, 0, "TANGENT", 5), [1., 0., 0., -1.]);
    let target = &saved.json["meshes"][mesh]["primitives"][0]["targets"][0];
    for (name, expected) in [("POSITION", 0.1), ("NORMAL", -0.1)] {
        let data = saved.read_vertex_accessor(target[name].as_u64().unwrap() as usize).unwrap();
        assert!((data.component(data.element(5).unwrap(), 0).unwrap() - expected).abs() < 1e-6);
    }
}

#[test]
fn reversed_primitive_recalculates_all_normals_with_orthogonal_tangents() {
    let mut glb = fixture();
    let (left, a) = glb.primitive_geometry(0,0).unwrap();
    let (right, b) = glb.primitive_geometry(0,1).unwrap();
    let vertices = (0..left.len()).map(VertexSource::Recalculated).collect::<Vec<_>>();
    let edits = [
        PrimitiveTopologyEdit { primitive: 0, expected_positions: &left, expected_indices: &a,
            vertices: &vertices, positions: &left, indices: &[0,2,1] },
        PrimitiveTopologyEdit { primitive: 1, expected_positions: &right, expected_indices: &b,
            vertices: &vertices, positions: &right, indices: &[0,3,2] },
    ];
    assert!(glb.replace_mesh_topology(0,0,&edits).unwrap());
    let bytes = glb.encode().unwrap();
    bevy::gltf::gltf::Gltf::from_slice(&bytes).unwrap();
    let saved = GlbStructure::from_bytes(&bytes).unwrap();
    let parts = [saved.primitive_geometry(0,0).unwrap(), saved.primitive_geometry(0,1).unwrap()];
    let read = |p, name, i| {
        let v = components(&saved, 1, p, name, i);
        Vec3::new(v[0] as f32, v[1] as f32, v[2] as f32)
    };
    for (p, (positions, indices)) in parts.iter().enumerate() {
        let [a,b,c] = [0,1,2].map(|i| positions[indices[i] as usize]);
        let expected = (b-a).cross(c-a).normalize();
        for &v in indices {
            let n = read(p, "NORMAL", v as usize);
            let t = read(p, "TANGENT", v as usize);
            assert!(n.abs_diff_eq(expected, 1e-6));
            assert!(n.dot(t).abs() < 1e-6 && (t.length()-1.).abs() < 1e-6);
        }
    }
    let data = saved.mesh_editing_data(1, &parts, &std::sync::atomic::AtomicBool::new(false)).unwrap();
    assert!(data.bad_normals.is_empty());
}

#[test]
fn missing_normals_repaired_without_changing_other_channels_or_accepting_invalid_permutations() {
    use std::sync::atomic::AtomicBool;
    let cancel = AtomicBool::new(false);
    let mut glb = fixture();
    glb.json["meshes"][0]["primitives"][0]["attributes"].as_object_mut().unwrap().remove("NORMAL");
    let parts = [glb.primitive_geometry(0,0).unwrap(), glb.primitive_geometry(0,1).unwrap()];
    let before = glb.mesh_editing_data(0, &parts, &cancel).unwrap();
    assert_eq!(before.bad_normals, [(0,0), (0,1), (0,2)]);
    let vertices = (0..parts[0].0.len()).map(VertexSource::Recalculated).collect::<Vec<_>>();
    let edits = |first: &'static [u32]| [
        PrimitiveTopologyEdit { primitive: 0, expected_positions: &parts[0].0, expected_indices: &parts[0].1,
            vertices: &vertices, positions: &parts[0].0, indices: first },
        PrimitiveTopologyEdit { primitive: 1, expected_positions: &parts[1].0, expected_indices: &parts[1].1,
            vertices: &vertices, positions: &parts[1].0, indices: &parts[1].1 },
    ];
    let bytes = glb.encode().unwrap();
    assert!(glb.replace_mesh_topology(0, 0, &edits(&[0,1,3])).is_err());
    assert_eq!(glb.encode().unwrap(), bytes);
    assert!(glb.replace_mesh_topology(0, 0, &edits(&[0,1,2])).unwrap());
    let saved = GlbStructure::from_bytes(&glb.encode().unwrap()).unwrap();
    assert_eq!(components(&saved, 1, 0, "NORMAL", 0), [0., 0., 1.]);
    assert!(saved.mesh_editing_data(1, &parts, &cancel).unwrap().bad_normals.is_empty());
    assert_eq!(components(&saved, 0, 0, "WEIGHTS_0", 0), components(&saved, 1, 0, "WEIGHTS_0", 0));
    assert_eq!(saved.node(1).unwrap().mesh, Some(0));
}
