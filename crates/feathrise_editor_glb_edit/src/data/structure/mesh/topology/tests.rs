//! 新顶点需要同步重建每种属性，并在任一属性不能安全插值时回滚整个批次。

use super::*;
use crate::data::structure::mesh::position::tests::fixture;
use std::sync::Arc;

#[test]
fn cancelled_topology_discards_staged_attributes_and_bin_before_publication() {
    let mut glb = fixture();
    let before = glb.encode().unwrap();
    let (positions, indices) = glb.primitive_geometry(0, 0).unwrap();
    let (vertices, output, faces) = interpolated_edit(&positions, &indices);
    let edit = PrimitiveTopologyEdit { primitive: 0, expected_positions: &positions, expected_indices: &indices,
        vertices: &vertices, positions: &output, indices: &faces };
    let cancel = AtomicBool::new(false);
    // 图元的插值和 BIN 均已在候选中完成。最后一个面批次到达时撤回，原文档必须逐字节不变。
    let stop = std::iter::from_fn(|| {
        cancel.store(true, std::sync::atomic::Ordering::Release);
        None
    });
    let error = glb.replace_editable_topology_cancellable(0, 0, &[edit], stop, &cancel).unwrap_err();
    assert!(error.contains("取消"), "{error}");
    assert_eq!(glb.encode().unwrap(), before);

    let source = zero_morph(1).unwrap();
    let error = interpolate_attribute("POSITION", &source, &[vec![(0, 1.)]], true, false, &cancel).unwrap_err();
    assert!(error.contains("取消"), "{error}");
}

#[test]
fn mirror_copy_reflects_morph_tangent_and_handedness_but_preserves_uv_and_skin() {
    let mut glb = fixture();
    let (positions, indices) = glb.primitive_geometry(0, 0).unwrap();
    let mut vertices = (0..positions.len()).map(VertexSource::Original).collect::<Vec<_>>();
    let mut output = positions.clone();
    let mut faces = indices.clone();
    for i in [0, 2, 1] {
        let point = positions[i];
        faces.push(output.len() as u32);
        vertices.push(VertexSource::MirroredX(i));
        output.push(Vec3::new(-point.x, point.y, point.z));
    }
    let edit = PrimitiveTopologyEdit { primitive: 0, expected_positions: &positions, expected_indices: &indices,
        vertices: &vertices, positions: &output, indices: &faces };
    assert!(glb.replace_mesh_topology(0, 0, &[edit]).unwrap());
    let saved = GlbStructure::from_bytes(&glb.encode().unwrap()).unwrap();
    let part = &saved.json["meshes"][1]["primitives"][0];
    let read = |value: &serde_json::Value| saved.read_vertex_accessor(value.as_u64().unwrap() as usize).unwrap();
    for name in ["TEXCOORD_0", "JOINTS_0", "WEIGHTS_0"] {
        let attr = read(&part["attributes"][name]);
        assert_eq!(attr.element(1).unwrap(), attr.element(6).unwrap());
    }
    let tangent = read(&part["attributes"]["TANGENT"]);
    for axis in [0, 3] { assert_eq!(tangent.component(tangent.element(6).unwrap(), axis).unwrap(), -1.0); }
    let target = read(&part["targets"][0]["POSITION"]);
    assert!((target.component(target.element(6).unwrap(), 0).unwrap() + 0.1).abs() < 1e-6);
}

#[path = "normal_tests.rs"]
mod normal_tests;

#[path = "extrusion_position_only_tests.rs"]
mod extrusion_position_only_tests;

fn interpolated_edit(
    old: &[Vec3],
    old_indices: &[u32],
) -> (Vec<VertexSource>, Vec<Vec3>, Vec<u32>) {
    assert_eq!(old_indices, &[0, 1, 2]);
    let vertices = vec![
        VertexSource::Original(0),
        VertexSource::Original(1),
        VertexSource::Original(2),
        VertexSource::Original(3),
        VertexSource::Interpolated(vec![(0, 0.5), (1, 0.5)]),
    ];
    let mut positions = old.to_vec();
    positions.push((old[0] + old[1]) * 0.5);
    (vertices, positions, vec![0, 4, 2, 4, 1, 2])
}

fn components(
    glb: &GlbStructure,
    mesh: usize,
    primitive: usize,
    name: &str,
    vertex: usize,
) -> Vec<f64> {
    let index = glb.json["meshes"][mesh]["primitives"][primitive]["attributes"][name]
        .as_u64()
        .unwrap() as usize;
    let data = glb.read_vertex_accessor(index).unwrap();
    let element = data.element(vertex).unwrap();
    (0..data.dimensions)
        .map(|component| data.component(element, component).unwrap())
        .collect()
}

#[test]
fn smooth_normals_across_materials_preserve_uv_skin_and_rebase_morph_targets() {
    let mut glb = fixture();
    let (left, a) = glb.primitive_geometry(0, 0).unwrap();
    let (right, b) = glb.primitive_geometry(0, 1).unwrap();
    let vertices = (0..left.len()).map(|i| VertexSource::Smooth { source: i, point: i }).collect::<Vec<_>>();
    let edits = [
        PrimitiveTopologyEdit { primitive: 0, expected_positions: &left, expected_indices: &a,
            vertices: &vertices, positions: &left, indices: &a },
        PrimitiveTopologyEdit { primitive: 1, expected_positions: &right, expected_indices: &b,
            vertices: &vertices, positions: &right, indices: &b },
    ];
    assert!(glb.replace_mesh_topology(0, 0, &edits).unwrap());
    let glb = GlbStructure::from_bytes(&glb.encode().unwrap()).unwrap();
    let normal = components(&glb, 1, 0, "NORMAL", 0);
    assert!(normal[0] > 0.6 && normal[2] > 0.6);
    assert_eq!(normal, components(&glb, 1, 1, "NORMAL", 0));
    let tangent = components(&glb, 1, 0, "TANGENT", 0);
    assert!((normal[0] * tangent[0] + normal[2] * tangent[2]).abs() < 1e-6);
    assert_eq!(tangent[3], 1.0);
    for attr in ["POSITION", "TEXCOORD_0", "JOINTS_0", "WEIGHTS_0", "COLOR_0"] {
        assert_eq!(components(&glb, 0, 0, attr, 0), components(&glb, 1, 0, attr, 0));
    }
    assert!(glb.json["meshes"][1]["primitives"][0]["targets"][0]["NORMAL"].is_number());
    assert_eq!(glb.node(1).unwrap().mesh, Some(0));
    bevy::gltf::gltf::Gltf::from_slice(&glb.encode().unwrap()).unwrap();
}

#[test]
fn refined_geometry_blends_neighbor_skin_but_preserves_the_source_uv_corner() {
    let mut glb = fixture();
    let (left, a) = glb.primitive_geometry(0, 0).unwrap();
    let (right, b) = glb.primitive_geometry(0, 1).unwrap();
    let mut vertices = (0..left.len()).map(VertexSource::Original).collect::<Vec<_>>();
    let other = vertices.clone();
    vertices[1] = VertexSource::Refined { weights: Arc::from([(0,1,0.5), (1,0,0.5)]),
        corner: Box::new(VertexSource::Original(1)) };
    let mut points = left.clone();
    points[1] = (left[1] + right[0]) * 0.5;
    let edits = [
        PrimitiveTopologyEdit { primitive: 0, expected_positions: &left, expected_indices: &a,
            vertices: &vertices, positions: &points, indices: &a },
        PrimitiveTopologyEdit { primitive: 1, expected_positions: &right, expected_indices: &b,
            vertices: &other, positions: &right, indices: &b },
    ];
    assert!(glb.replace_mesh_topology(0, 0, &edits).unwrap());
    let glb = GlbStructure::from_bytes(&glb.encode().unwrap()).unwrap();
    assert_eq!(glb.primitive_geometry(0, 0).unwrap().0, points);
    assert_eq!(components(&glb, 1, 0, "TEXCOORD_0", 1), components(&glb, 0, 0, "TEXCOORD_0", 1));
    assert_eq!(components(&glb, 1, 0, "WEIGHTS_0", 1)[..2], [0.625, 0.375]);
}

#[test]
fn welding_across_materials_reuses_corner_weights_for_skin_and_morph_directions() {
    let mut glb = fixture();
    let (left, a) = glb.primitive_geometry(0, 0).unwrap();
    let (right, b) = glb.primitive_geometry(0, 1).unwrap();
    let mut vertices = (0..left.len()).map(VertexSource::Original).collect::<Vec<_>>();
    let other = vertices.clone();
    vertices[1] = VertexSource::Welded(vec![(0, 1), (1, 0)]);
    let mut points = left.clone();
    points[1] = (left[1] + right[0]) * 0.5;
    let edits = [
        PrimitiveTopologyEdit { primitive: 0, expected_positions: &left, expected_indices: &a,
            vertices: &vertices, positions: &points, indices: &a },
        PrimitiveTopologyEdit { primitive: 1, expected_positions: &right, expected_indices: &b,
            vertices: &other, positions: &right, indices: &b },
    ];
    assert!(glb.replace_mesh_topology(0, 0, &edits).unwrap());
    let glb = GlbStructure::from_bytes(&glb.encode().unwrap()).unwrap();
    assert_eq!(glb.primitive_geometry(0, 0).unwrap().0, points);
    assert_eq!(components(&glb, 1, 0, "TEXCOORD_0", 1), [0.5, 0.0]);
    assert_eq!(components(&glb, 1, 0, "WEIGHTS_0", 1)[..2], [0.625, 0.375]);
    let target = &glb.json["meshes"][1]["primitives"][0]["targets"][0];
    for name in ["NORMAL", "TANGENT"] {
        let data = glb.read_vertex_accessor(target[name].as_u64().unwrap() as usize).unwrap();
        assert_eq!(data.element(1).unwrap(), &[0u8; 12]);
    }
}

#[test]
fn subdivided_triangle_interpolates_uv_color_skin_and_morph_without_touching_shared_node() {
    let mut glb = fixture();
    let before = glb.json.clone();
    let original_binary = glb.binary.to_vec();
    let (old, old_indices) = glb.primitive_geometry(0, 0).unwrap();
    let (vertices, positions, indices) = interpolated_edit(&old, &old_indices);
    let edit = PrimitiveTopologyEdit {
        primitive: 0,
        expected_positions: &old,
        expected_indices: &old_indices,
        vertices: &vertices,
        positions: &positions,
        indices: &indices,
    };
    assert!(glb.replace_mesh_topology(0, 0, &[edit]).unwrap());
    let glb = GlbStructure::from_bytes(&glb.encode().unwrap()).unwrap();
    assert_eq!(glb.node(0).unwrap().mesh, Some(1));
    assert_eq!(glb.node(1).unwrap().mesh, Some(0));
    assert_eq!(glb.primitive_geometry(0, 0).unwrap(), (positions, indices));
    assert_eq!(glb.primitive_geometry(1, 0).unwrap(), (old, old_indices));
    assert_eq!(glb.json["meshes"][0], before["meshes"][0]);
    assert_eq!(glb.json["meshes"][1]["primitives"][0]["material"], 0);
    assert_eq!(
        glb.json["meshes"][1]["primitives"][1],
        before["meshes"][0]["primitives"][1]
    );
    assert_eq!(glb.json["skins"], before["skins"]);
    assert!(glb.binary.starts_with(&original_binary));
    assert_eq!(components(&glb, 1, 0, "TEXCOORD_0", 4), vec![0.5, 0.0]);
    assert_eq!(
        components(&glb, 1, 0, "COLOR_0", 4),
        vec![0.5, 0.5, 0.0, 1.0]
    );
    let joints = components(&glb, 1, 0, "JOINTS_0", 4);
    let weights = components(&glb, 1, 0, "WEIGHTS_0", 4);
    assert_eq!(joints[..2], [1.0, 0.0]);
    assert_eq!(weights[..2], [0.625, 0.375]);
    let target = glb.json["meshes"][1]["primitives"][0]["targets"][0]["POSITION"]
        .as_u64()
        .unwrap() as usize;
    let target = glb.read_vertex_accessor(target).unwrap();
    assert!((target.component(target.element(4).unwrap(), 0).unwrap() - 0.1).abs() < 1e-7);
    bevy::gltf::gltf::Gltf::from_slice(&glb.encode().unwrap()).unwrap();
}

#[test]
fn weights_with_eight_distinct_joints_get_a_second_set_without_truncation() {
    let mut glb = fixture();
    let binary = Arc::make_mut(&mut glb.binary);
    for (vertex, ids) in [[0_u16, 1, 2, 3], [4, 5, 6, 7]].into_iter().enumerate() {
        for (component, id) in ids.into_iter().enumerate() {
            let offset = 208 + vertex * 8 + component * 2;
            binary[offset..offset + 2].copy_from_slice(&id.to_le_bytes());
            let offset = 240 + vertex * 16 + component * 4;
            binary[offset..offset + 4].copy_from_slice(&0.25_f32.to_le_bytes());
        }
    }
    let (old, old_indices) = glb.primitive_geometry(0, 0).unwrap();
    let (vertices, positions, indices) = interpolated_edit(&old, &old_indices);
    let edit = PrimitiveTopologyEdit {
        primitive: 0,
        expected_positions: &old,
        expected_indices: &old_indices,
        vertices: &vertices,
        positions: &positions,
        indices: &indices,
    };
    glb.replace_mesh_topology(0, 0, &[edit]).unwrap();
    let mut joints = components(&glb, 1, 0, "JOINTS_0", 4);
    joints.extend(components(&glb, 1, 0, "JOINTS_1", 4));
    let mut weights = components(&glb, 1, 0, "WEIGHTS_0", 4);
    weights.extend(components(&glb, 1, 0, "WEIGHTS_1", 4));
    assert_eq!(joints, vec![0., 1., 2., 3., 4., 5., 6., 7.]);
    assert_eq!(weights, vec![0.125; 8]);
}

#[test]
fn ambiguous_custom_attribute_aborts_every_edit_without_losing_source_data() {
    let mut glb = fixture();
    glb.json["meshes"][0]["primitives"][1]["attributes"]["_FEATURE_ID_0"] = json!(4);
    let before = glb.encode().unwrap();
    let (old0, indices0) = glb.primitive_geometry(0, 0).unwrap();
    let (old1, indices1) = glb.primitive_geometry(0, 1).unwrap();
    let (vertices0, positions0, next0) = interpolated_edit(&old0, &indices0);
    let vertices1 = vec![
        VertexSource::Original(0),
        VertexSource::Original(1),
        VertexSource::Original(2),
        VertexSource::Original(3),
        VertexSource::Interpolated(vec![(0, 0.5), (1, 0.5)]),
    ];
    let mut positions1 = old1.clone();
    positions1.push((old1[0] + old1[1]) * 0.5);
    let next1 = [0, 4, 2, 4, 1, 2, 0, 2, 3];
    let edits = [
        PrimitiveTopologyEdit {
            primitive: 0,
            expected_positions: &old0,
            expected_indices: &indices0,
            vertices: &vertices0,
            positions: &positions0,
            indices: &next0,
        },
        PrimitiveTopologyEdit {
            primitive: 1,
            expected_positions: &old1,
            expected_indices: &indices1,
            vertices: &vertices1,
            positions: &positions1,
            indices: &next1,
        },
    ];
    let error = glb.replace_mesh_topology(0, 0, &edits).unwrap_err();
    assert!(error.contains("_FEATURE_ID_0"), "{error}");
    assert_eq!(glb.encode().unwrap(), before);
}

#[test]
fn subdivision_rebases_morph_direction_with_the_same_normalization_as_the_base() {
    let mut glb = fixture();
    let mut binary = glb.binary.to_vec();
    // 两端法线互相垂直；新点基础法线归一化时，形态差值必须乘相同的 sqrt(2)。
    for (axis, value) in [1.0_f32, 0.0, 0.0].into_iter().enumerate() {
        let offset = 48 + 12 + axis * 4;
        binary[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    let delta = crate::data::writer::append_accessor(
        &mut glb.json, &mut binary, &[0.2_f32, 0.1, -0.1].repeat(4), 3, false,
    ).unwrap();
    glb.json["meshes"][0]["primitives"][0]["targets"][0]["NORMAL"] = json!(delta);
    glb.json["buffers"][0]["byteLength"] = json!(binary.len());
    glb.binary = binary.into();
    let (old, old_indices) = glb.primitive_geometry(0, 0).unwrap();
    let (vertices, positions, indices) = interpolated_edit(&old, &old_indices);
    let edit = PrimitiveTopologyEdit { primitive: 0, expected_positions: &old, expected_indices: &old_indices, vertices: &vertices, positions: &positions, indices: &indices };
    glb.replace_mesh_topology(0, 0, &[edit]).unwrap();
    let actual_normal = components(&glb, 1, 0, "NORMAL", 4);
    let target = glb.json["meshes"][1]["primitives"][0]["targets"][0]["NORMAL"].as_u64().unwrap() as usize;
    let data = glb.read_vertex_accessor(target).unwrap();
    let delta = data.element(4).unwrap();
    let actual_delta = Vec3::new(data.component(delta, 0).unwrap() as f32, data.component(delta, 1).unwrap() as f32, data.component(delta, 2).unwrap() as f32);
    let base = Vec3::new(actual_normal[0] as f32, actual_normal[1] as f32, actual_normal[2] as f32);
    for weight in [0.0, 0.25, 1.0] {
        let actual = (base + actual_delta * weight).normalize();
        let expected = (Vec3::new(0.5, 0.0, 0.5) + Vec3::new(0.2, 0.1, -0.1) * weight).normalize();
        assert!(actual.abs_diff_eq(expected, 1e-6), "{weight}: {actual:?} != {expected:?}");
    }
}

#[test]
fn topology_cannot_guess_out_of_plane_morph_transform() {
    let mut glb = fixture();
    let before = glb.encode().unwrap();
    let (old, old_indices) = glb.primitive_geometry(0, 0).unwrap();
    let (vertices, mut positions, indices) = interpolated_edit(&old, &old_indices);
    positions[4].z += 0.1;
    let edit = PrimitiveTopologyEdit { primitive: 0, expected_positions: &old, expected_indices: &old_indices, vertices: &vertices, positions: &positions, indices: &indices };
    assert!(glb.replace_mesh_topology(0, 0, &[edit]).unwrap_err().contains("来源"));
    assert_eq!(glb.encode().unwrap(), before);
}

fn extrusion_edit(old: &[Vec3]) -> (Vec<VertexSource>, Vec<Vec3>, Vec<u32>) {
    let delta = Vec3::Z;
    let mut vertices = (0..old.len()).map(VertexSource::Original).collect::<Vec<_>>();
    let mut positions = old.to_vec();
    for source in 0..3 {
        vertices.push(VertexSource::Extruded { source: Box::new(VertexSource::Original(source)),
            offset: delta, side: None });
        positions.push(old[source] + delta);
    }
    let corners = [7_u32, 8, 9, 10];
    for (corner, source) in [0, 1, 1, 0].into_iter().enumerate() {
        let offset = if corner < 2 { Vec3::ZERO } else { delta };
        vertices.push(VertexSource::Extruded { source: Box::new(VertexSource::Original(source)),
            offset, side: Some(ExtrusionSide { corners, corner: corner as u8 }) });
        positions.push(old[source] + offset);
    }
    (vertices, positions, vec![4, 5, 6, 7, 8, 9, 7, 9, 10])
}

#[test]
fn extrusion_rebuilds_side_attributes_skin_and_morph_in_one_transaction() {
    let mut glb = fixture();
    let mut binary = glb.binary.to_vec();
    // 顶点 1 的形态位置沿 Y 偏移，侧壁的目标法线和切线因此真实改变。
    let offset = 304 + 12 + 4;
    binary[offset..offset + 4].copy_from_slice(&0.2_f32.to_le_bytes());
    for name in ["NORMAL", "TANGENT"] {
        let accessor = crate::data::writer::append_accessor(
            &mut glb.json, &mut binary, &[0.1_f32, 0.2, 0.3].repeat(4), 3, false,
        ).unwrap();
        glb.json["meshes"][0]["primitives"][0]["targets"][0][name] = json!(accessor);
    }
    glb.json["buffers"][0]["byteLength"] = json!(binary.len());
    glb.binary = binary.into();
    let before = glb.json.clone();
    let original_binary = glb.binary.to_vec();
    let (old, old_indices) = glb.primitive_geometry(0, 0).unwrap();
    let (vertices, positions, indices) = extrusion_edit(&old);
    let edit = PrimitiveTopologyEdit { primitive: 0, expected_positions: &old, expected_indices: &old_indices,
        vertices: &vertices, positions: &positions, indices: &indices };
    assert!(glb.replace_mesh_topology(0, 0, &[edit]).unwrap());
    let glb = GlbStructure::from_bytes(&glb.encode().unwrap()).unwrap();
    assert_eq!(glb.primitive_geometry(0, 0).unwrap(), (positions.clone(), indices));
    assert_eq!(glb.json["meshes"][0], before["meshes"][0]);
    assert_eq!(glb.json["meshes"][1]["primitives"][0]["material"], 0);
    assert_eq!(glb.json["skins"], before["skins"]);
    assert!(glb.binary.starts_with(&original_binary));
    assert_eq!(components(&glb, 1, 0, "COLOR_0", 7), components(&glb, 0, 0, "COLOR_0", 0));
    assert_eq!(components(&glb, 1, 0, "JOINTS_0", 7), components(&glb, 0, 0, "JOINTS_0", 0));
    assert_eq!(components(&glb, 1, 0, "WEIGHTS_0", 8), components(&glb, 0, 0, "WEIGHTS_0", 1));
    assert_eq!(components(&glb, 1, 0, "NORMAL", 4), components(&glb, 0, 0, "NORMAL", 0));
    let normal = components(&glb, 1, 0, "NORMAL", 7);
    assert!((normal[1] + 1.0).abs() < 1e-6);
    let uv0 = components(&glb, 1, 0, "TEXCOORD_0", 7);
    let uv3 = components(&glb, 1, 0, "TEXCOORD_0", 10);
    let expected_height = 1.0 / (old[1] - old[0]).length() as f64;
    assert!((uv3[1] - uv0[1] - expected_height).abs() < 1e-5);
    let tangent = components(&glb, 1, 0, "TANGENT", 7);
    assert!((tangent[0] - 1.0).abs() < 1e-6 && tangent[3] == 1.0);
    for name in ["NORMAL", "TANGENT"] {
        let accessor = glb.json["meshes"][1]["primitives"][0]["targets"][0][name].as_u64().unwrap() as usize;
        let target = glb.read_vertex_accessor(accessor).unwrap();
        let side = target.element(7).unwrap();
        let cap = target.element(4).unwrap();
        assert!((target.component(cap, 0).unwrap() - 0.1).abs() < 1e-6);
        assert!(target.component(side, 0).unwrap().abs() > 0.01, "{name} 侧壁差值必须反映变形");
    }
    bevy::gltf::gltf::Gltf::from_slice(&glb.encode().unwrap()).unwrap();
}

#[test]
fn extrusion_preserves_direction_only_morph_and_has_no_side_delta() {
    let mut glb = fixture();
    let mut binary = glb.binary.to_vec();
    let target = glb.json["meshes"][0]["primitives"][0]["targets"][0].as_object_mut().unwrap();
    target.remove("POSITION");
    for name in ["NORMAL", "TANGENT"] {
        let accessor = crate::data::writer::append_accessor(
            &mut glb.json, &mut binary, &[0.1_f32, 0.2, 0.3].repeat(4), 3, false,
        ).unwrap();
        glb.json["meshes"][0]["primitives"][0]["targets"][0][name] = json!(accessor);
    }
    glb.json["buffers"][0]["byteLength"] = json!(binary.len());
    glb.binary = binary.into();
    let before = glb.json.clone();
    let original_binary = glb.binary.to_vec();
    let (old, old_indices) = glb.primitive_geometry(0, 0).unwrap();
    let (vertices, positions, indices) = extrusion_edit(&old);
    let edit = PrimitiveTopologyEdit { primitive: 0, expected_positions: &old, expected_indices: &old_indices,
        vertices: &vertices, positions: &positions, indices: &indices };
    assert!(glb.replace_mesh_topology(0, 0, &[edit]).unwrap());
    let glb = GlbStructure::from_bytes(&glb.encode().unwrap()).unwrap();
    assert_eq!(glb.json["meshes"][0], before["meshes"][0]);
    assert_eq!(glb.json["meshes"][1]["primitives"][0]["material"], before["meshes"][0]["primitives"][0]["material"]);
    assert_eq!(glb.json["skins"], before["skins"]);
    assert!(glb.binary.starts_with(&original_binary));
    let target = &glb.json["meshes"][1]["primitives"][0]["targets"][0];
    assert!(target.get("POSITION").is_none());
    for name in ["NORMAL", "TANGENT"] {
        let data = glb.read_vertex_accessor(target[name].as_u64().unwrap() as usize).unwrap();
        for (vertex, expected) in [(4, [0.1_f64, 0.2, 0.3]), (7, [0.0; 3]), (10, [0.0; 3])] {
            let actual = data.element(vertex).unwrap();
            for (axis, value) in expected.into_iter().enumerate() {
                assert!((data.component(actual, axis).unwrap() - value).abs() < 1e-6, "{name} {vertex}");
            }
        }
    }
    bevy::gltf::gltf::Gltf::from_slice(&glb.encode().unwrap()).unwrap();
}

#[test]
fn extrusion_rejects_wrong_offset_or_shared_side_corner_atomically() {
    let mut glb = fixture();
    let before = glb.encode().unwrap();
    let (old, old_indices) = glb.primitive_geometry(0, 0).unwrap();
    let (mut vertices, mut positions, indices) = extrusion_edit(&old);
    positions[9].z += 0.2;
    let edit = PrimitiveTopologyEdit { primitive: 0, expected_positions: &old, expected_indices: &old_indices,
        vertices: &vertices, positions: &positions, indices: &indices };
    assert!(glb.replace_mesh_topology(0, 0, &[edit]).is_err());
    assert_eq!(glb.encode().unwrap(), before);
    positions[9].z -= 0.2;
    if let VertexSource::Extruded { side: Some(side), .. } = &mut vertices[8] { side.corner = 0; }
    let edit = PrimitiveTopologyEdit { primitive: 0, expected_positions: &old, expected_indices: &old_indices,
        vertices: &vertices, positions: &positions, indices: &indices };
    assert!(glb.replace_mesh_topology(0, 0, &[edit]).is_err());
    assert_eq!(glb.encode().unwrap(), before);
}
