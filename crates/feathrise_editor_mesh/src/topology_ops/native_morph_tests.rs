//! 非零默认形态细分后，基础顶点、目标位移和工作台画面必须来自同一组插值来源。

use super::*;
use feathrise_editor_animation_model::data::{GlbStructure, PrimitiveTopologyEdit};
use std::sync::atomic::AtomicBool;

pub(in super::super) fn shared_nonzero_fixture() -> Vec<u8> {
    // 复用现有真实蒙皮夹具，只增加同网格引用并设置文件默认权重。
    let bytes = super::tests::skinned_glb(1.0, 1);
    let parsed = bevy::gltf::gltf::binary::Glb::from_slice(&bytes).unwrap();
    let mut json: serde_json::Value = serde_json::from_slice(&parsed.json).unwrap();
    json["meshes"][0]["weights"] = serde_json::json!([0.5]);
    json["nodes"].as_array_mut().unwrap().push(serde_json::json!({"mesh":0,"skin":0}));
    json["scenes"][0]["nodes"].as_array_mut().unwrap().push(serde_json::json!(3));
    let mut json = serde_json::to_vec(&json).unwrap();
    json.resize(json.len().next_multiple_of(4), b' ');
    let binary = parsed.bin.as_deref().unwrap();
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
fn new_morph_on_skinned_mesh_preserves_the_shared_rest_pose_and_weights() {
    use feathrise_editor_mesh_model::geometry::primitive_vertices;
    let mut document = GlbStructure::from_bytes(&shared_nonzero_fixture()).unwrap();
    let (_, primitives, offsets) = feathrise_editor_mesh_model::source::read_native_mesh_geometry(
        &document, 0, &AtomicBool::new(false)).unwrap();
    let mesh = native_world_mesh_morphed(&primitives, Some(&offsets), Mat4::IDENTITY).unwrap();
    let selected = primitive_vertices(&mesh, &primitives, 0, MeshElementKind::Face, &MeshSelection::single(0)).unwrap();
    assert_eq!(selected.len(), 3);
    assert_eq!(document.append_position_morph(0, 0, &selected, Vec3::Z).unwrap(), 1);
    let saved = document.encode().unwrap();
    let reopened = GlbStructure::from_bytes(&saved).unwrap();
    for node in [0, 3] {
        assert_eq!(reopened.primitive_geometry(node, 0).unwrap(), primitives[0]);
        assert_eq!(reopened.primitive_default_morph_offsets(node, 0, 0, &AtomicBool::new(false)).unwrap(),
            offsets[0]);
    }
    let gltf = bevy::gltf::gltf::Gltf::from_slice(&saved).unwrap();
    let model = gltf.meshes().next().unwrap();
    assert_eq!(model.weights().unwrap(), [0.5, 0.0]);
    assert_eq!(gltf.nodes().filter(|node| node.skin().is_some()).count(), 2);
    let primitive = model.primitives().next().unwrap();
    let reader = primitive.reader(|_| gltf.blob.as_deref());
    assert!(reader.read_joints(0).unwrap().into_u16().eq([[0, 1, 0, 0]; 8]));
    assert!(reader.read_weights(0).unwrap().into_f32().eq([[0.25, 0.75, 0.0, 0.0]; 8]));
    let deltas = reader.read_morph_targets().nth(1).unwrap().0.unwrap();
    assert!(deltas.eq((0..8).map(|v| if selected.contains(&v) { [0., 0., 1.] } else { [0.; 3] })));
}

#[test]
fn subdivision_uses_default_morph_for_working_geometry_and_preserves_base_on_reopen() {
    let before = shared_nonzero_fixture();
    let mut document = GlbStructure::from_bytes(&before).unwrap();
    let primitives = vec![document.primitive_geometry(0, 0).unwrap()];
    let offsets = vec![document.primitive_default_morph_offsets(0, 0, 0, &AtomicBool::new(false)).unwrap()];
    assert!(offsets[0].is_some());
    let world = Mat4::from_scale_rotation_translation(Vec3::new(2.0, 0.7, 1.2),
        Quat::from_rotation_z(0.4), Vec3::new(3.0, -2.0, 0.5));
    let mesh = feathrise_editor_mesh_model::geometry::native_world_mesh_morphed(&primitives, Some(&offsets), world).unwrap();
    let result = subdivide_native(&primitives, &mesh, world, MeshElementKind::Face,
        &MeshSelection::single(0), SubdivisionOptions::default(), Some(&offsets), &Default::default()).unwrap();
    let output = &result.primitives[0];
    assert!(output.positions.len() > primitives[0].0.len());
    let edit = PrimitiveTopologyEdit { primitive: 0, expected_positions: &primitives[0].0,
        expected_indices: &primitives[0].1, vertices: &output.vertices,
        positions: &output.positions, indices: &output.indices };
    assert!(document.replace_mesh_topology(0, 0, &[edit]).unwrap());
    let bytes = document.encode().unwrap();
    GlbStructure::verify_mesh_geometry_transition(&before, &bytes, 0).unwrap();
    let reopened = GlbStructure::from_bytes(&bytes).unwrap();
    assert_eq!(reopened.primitive_geometry(0, 0).unwrap(), (output.positions.clone(), output.indices.clone()));
    assert_eq!(reopened.primitive_geometry(3, 0).unwrap(), primitives[0], "共享节点必须保持原网格");
    let new_mesh = reopened.node(0).unwrap().mesh.unwrap();
    let new_offsets = reopened.primitive_default_morph_offsets(0, new_mesh, 0, &AtomicBool::new(false))
        .unwrap().unwrap();
    let original_offsets = offsets[0].as_ref().unwrap();
    let mapping = result.mesh.source_vertices();
    for (index, source) in output.vertices.iter().enumerate() {
        let weights = match source {
            VertexSource::Original(vertex) => vec![(*vertex, 1.0)],
            VertexSource::Interpolated(weights) => weights.clone(),
            _ => panic!("细分结果只能引用原顶点或插值来源"),
        };
        let base = weights.iter().fold(Vec3::ZERO, |sum, &(vertex, weight)|
            sum + primitives[0].0[vertex] * weight as f32);
        let offset = weights.iter().fold(Vec3::ZERO, |sum, &(vertex, weight)|
            sum + original_offsets[vertex] * weight as f32);
        assert!(output.positions[index].abs_diff_eq(base, 1e-5), "基础 POSITION 不能混入静置位移");
        assert!(new_offsets[index].abs_diff_eq(offset, 1e-5), "形态目标须使用相同来源插值");
        assert!(result.mesh.vertices[mapping[index]].abs_diff_eq(world.transform_point3(base + offset), 1e-5),
            "新工作顶点必须对应保存后的静置画面");
    }
}

#[test]
fn subdivision_keeps_a_seam_split_by_nonuniform_default_morph() {
    let primitives = vec![(vec![Vec3::ZERO, Vec3::X, Vec3::Y,
        Vec3::X, Vec3::ZERO, -Vec3::Y], vec![0, 1, 2, 3, 4, 5])];
    let offsets = vec![Some(vec![Vec3::new(0.2, 0.0, 0.0), Vec3::new(0.0, 0.3, 0.0),
        Vec3::new(-0.1, 0.0, 0.0), Vec3::ZERO, Vec3::ZERO, Vec3::ZERO])];
    let mesh = feathrise_editor_mesh_model::geometry::native_world_mesh_morphed(&primitives, Some(&offsets), Mat4::IDENTITY).unwrap();
    let original = mesh.source_vertices();
    assert_ne!(original[0], original[4]);
    assert_ne!(original[1], original[3]);
    let result = subdivide_native(&primitives, &mesh, Mat4::IDENTITY, MeshElementKind::Face,
        &MeshSelection::single(0), SubdivisionOptions::default(), Some(&offsets), &Default::default()).unwrap();
    let output = &result.primitives[0];
    assert_eq!(&output.positions[..6], &primitives[0].0);
    assert_eq!(&output.indices[output.indices.len() - 3..], &[3, 4, 5], "未选中的另一侧不能被改写");
    let mapping = result.mesh.source_vertices();
    assert_ne!(mapping[0], mapping[4]);
    assert_ne!(mapping[1], mapping[3]);
    let mut generated = 0;
    for (index, source) in output.vertices.iter().enumerate().skip(6) {
        let VertexSource::Interpolated(weights) = source else { continue; };
        assert!(weights.iter().all(|(vertex, _)| *vertex < 3));
        let base = weights.iter().fold(Vec3::ZERO, |sum, &(vertex, weight)|
            sum + primitives[0].0[vertex] * weight as f32);
        let offset = weights.iter().fold(Vec3::ZERO, |sum, &(vertex, weight)|
            sum + offsets[0].as_ref().unwrap()[vertex] * weight as f32);
        assert!(output.positions[index].abs_diff_eq(base, 1e-6));
        assert!(result.mesh.vertices[mapping[index]].abs_diff_eq(base + offset, 1e-6));
        generated += 1;
    }
    assert!(generated > 0, "必须检查真实新增的插值顶点");
}

#[test]
fn subdivision_rejects_wrong_morph_lengths_without_changing_sources() {
    let primitives = vec![(vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![0, 1, 2])];
    let mesh = native_world_mesh(&primitives, Mat4::IDENTITY).unwrap();
    let before = primitives.clone();
    for offsets in [vec![], vec![Some(vec![Vec3::ZERO; 2])]] {
        assert!(subdivide_native(&primitives, &mesh, Mat4::IDENTITY, MeshElementKind::Face,
            &MeshSelection::single(0), SubdivisionOptions::default(), Some(&offsets), &Default::default()).is_err());
        assert_eq!(primitives, before);
    }
}
