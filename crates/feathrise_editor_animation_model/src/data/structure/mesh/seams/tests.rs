//! 沿真实的多图元网格、蒙皮和形态数据核对手工 UV 缝。每次重开都从标准 GLB 读回。
use super::*;
use crate::data::structure::mesh::{MeshSurfaceEdit, PrimitivePositionEdit, PrimitivePositionTransform, position::tests::fixture};
use bevy::prelude::{Mat3, Transform, Vec2, Vec3};
use std::sync::atomic::AtomicBool;

fn reopen(glb: &GlbStructure) -> GlbStructure {
    GlbStructure::from_bytes(&glb.encode().unwrap()).unwrap()
}

#[test]
fn uv_seams_are_sorted_validated_and_isolated_without_uv0() {
    let mut glb = fixture();
    glb.json["meshes"][0]["primitives"][1]["attributes"].as_object_mut().unwrap().remove("TEXCOORD_0");
    let original = glb.encode().unwrap();
    assert!(!glb.set_uv_seams(0, &[(0, 1)], false).unwrap());
    assert!(glb.set_uv_seams(0, &[(0, 0), (0, 3)], true).is_err());
    assert_eq!(glb.encode().unwrap(), original);
    assert!(glb.set_uv_seams(0, &[(1, 0), (0, 2), (1, 0)], true).unwrap());
    let mut glb = reopen(&glb);
    assert_eq!(glb.node(0).unwrap().mesh, Some(1));
    assert!(glb.uv_seams(1).unwrap().is_empty());
    assert_eq!(glb.uv_seams(0).unwrap(), [(0, 2), (1, 0)]);
    assert!(!glb.set_uv_seams(0, &[(1, 0)], true).unwrap());
    assert!(glb.set_uv_seams(0, &[(1, 0)], false).unwrap());
    assert_eq!(glb.uv_seams(0).unwrap(), [(0, 2)]);
    let parts = glb.polygon_parts(1).unwrap();
    for (field, invalid) in [("version", json!(3)), ("hash", json!("bad")), ("edges", json!([[0,3]]))] {
        let mut broken = glb.clone();
        broken.json["meshes"][1]["extras"][KEY][field] = invalid;
        let data = broken.mesh_editing_data(1, &parts, &AtomicBool::new(false)).unwrap();
        assert!(data.stale && data.seams.is_empty());
        assert!(broken.uv_seams(0).unwrap().is_empty());
    }
    assert!(glb.set_uv_seams(0, &[(0, 2)], false).unwrap());
    assert!(glb.json["meshes"][1]["extras"].get(KEY).is_none());
    assert_eq!(glb.json["meshes"][1]["extras"]["targetNames"], json!(["smile"]));
}

#[test]
fn reversed_cut_keeps_only_marked_uv_edges_including_clipped_segments() {
    let mut glb = fixture();
    glb.set_uv_seams(0, &[(0, 0), (1, 2)], true).unwrap();
    let (old, indices) = glb.primitive_geometry(0, 0).unwrap();
    let mut positions = old.clone();
    let mut vertices = (0..old.len()).map(|i| VertexSource::Reversed(vec![(i, 1.)])).collect::<Vec<_>>();
    positions.push((old[0] + old[1]) * 0.5);
    vertices.push(VertexSource::Reversed(vec![(0, 0.5), (1, 0.5)]));
    // 反向后原 0→1 边分成 1→4 与 4→0。另一个图元及共享原网格的实例不受影响。
    let edit = PrimitiveTopologyEdit { primitive: 0, expected_positions: &old, expected_indices: &indices,
        positions: &positions, vertices: &vertices, indices: &[2, 4, 0, 2, 1, 4] };
    glb.replace_mesh_topology(0, 1, &[edit]).unwrap();
    let glb = reopen(&glb);
    assert_eq!(glb.uv_seams(0).unwrap(), [(0, 1), (0, 4), (1, 2)]);
    assert!(glb.uv_seams(1).unwrap().is_empty());
}

#[test]
fn uv_seams_follow_subdivision_uv_splits_and_material_primitives() {
    let mut glb = fixture();
    glb.set_uv_seams(0, &[(0, 0), (1, 2)], true).unwrap();
    let before = glb.encode().unwrap();
    let (old, indices) = glb.primitive_geometry(0, 0).unwrap();
    let mut positions = old.clone();
    positions.push((old[0] + old[1]) * 0.5);
    let mut vertices = (0..old.len()).map(VertexSource::Original).collect::<Vec<_>>();
    vertices.push(VertexSource::Interpolated(vec![(0, 0.5), (1, 0.5)]));
    let edit = PrimitiveTopologyEdit { primitive: 0, expected_positions: &old, expected_indices: &indices,
        positions: &positions, vertices: &vertices, indices: &[0, 4, 2, 4, 1, 2] };
    glb.replace_mesh_topology(0, 1, &[edit]).unwrap();
    assert_eq!(glb.uv_seams(0).unwrap(), [(0, 0), (0, 3), (1, 2)]);
    GlbStructure::verify_mesh_geometry_transition(&before, &glb.encode().unwrap(), 0).unwrap();
    glb.edit_mesh_surface(0, 1, &[(0, 0)], MeshSurfaceEdit::Transform {
        angle: 0., offset: Vec2::new(0.1, 0.2), scale: 1.,
    }).unwrap();
    let mut glb = reopen(&glb);
    assert_eq!(glb.uv_seams(0).unwrap(), [(0, 0), (0, 3), (1, 2)]);
    glb.edit_mesh_surface(0, 1, &[(0, 1)], MeshSurfaceEdit::Assign(1)).unwrap();
    let glb = reopen(&glb);
    assert_eq!(glb.uv_seams(0).unwrap(), [(0, 0), (1, 2), (2, 0)]);
    assert!(glb.uv_seams(1).unwrap().is_empty());
}

#[test]
fn uv_seams_and_polygons_survive_a_single_vertex_move() {
    let mut glb = fixture();
    glb.json["bufferViews"][9] = json!({"buffer":0,"byteOffset":352,"byteLength":12});
    glb.json["accessors"][9]["count"] = json!(6);
    let face = crate::data::structure::mesh::EditFace {
        primitive: 1, triangles: vec![0, 1], boundary: vec![0, 1, 2, 5],
    };
    glb.set_uv_seams(0, &[(1, 2)], true).unwrap();
    glb.json["meshes"][1]["extras"][KEY]["hash"] = json!("old");
    let stale = glb.encode().unwrap();
    glb.set_edit_faces(0, &[face.clone()]).unwrap();
    assert!(glb.json["meshes"][1]["extras"].get(KEY).is_none());
    GlbStructure::verify_mesh_geometry_transition(&stale, &glb.encode().unwrap(), 0).unwrap();
    assert!(glb.set_uv_seams(0, &[(1, 2), (1, 3)], true).is_err(), "内部对角线不可成为手工缝");
    glb.set_uv_seams(0, &[(1, 5), (1, 0)], true).unwrap();
    let before = glb.encode().unwrap();
    let (old, indices) = glb.primitive_geometry(0, 1).unwrap();
    let mut positions = old.clone();
    positions[1] += Vec3::X * 0.125;
    let translate = PrimitivePositionTransform {
        primitive: 1, local_linear: Mat3::IDENTITY, affected: &[1], mirrored: &[], weighted: &[],
    };
    glb.replace_mesh_positions_transformed(0, 1, &[PrimitivePositionEdit {
        primitive: 1, expected_positions: &old, expected_indices: &indices, positions: &positions,
    }], &[translate]).unwrap();
    GlbStructure::verify_mesh_geometry_transition(&before, &glb.encode().unwrap(), 0).unwrap();
    let glb = reopen(&glb);
    let parts = glb.polygon_parts(1).unwrap();
    let data = glb.mesh_editing_data(1, &parts, &AtomicBool::new(false)).unwrap();
    assert!(!data.stale);
    assert_eq!(data.faces, [face]);
    assert_eq!(data.seams, [(1, 0), (1, 5)]);
}

#[test]
fn uv_seams_from_external_geometry_are_dropped_instead_of_rehashed() {
    let mut glb = fixture();
    glb.set_uv_seams(0, &[(0, 0)], true).unwrap();
    let before = glb.encode().unwrap();
    let old_marks = glb.json["meshes"][1]["extras"][KEY].clone();
    let shift = |doc: &mut GlbStructure| {
        let (old, indices) = doc.primitive_geometry(0, 0).unwrap();
        let mut positions = old.clone();
        positions[0] += Vec3::Y * 0.125;
        doc.replace_mesh_positions_transformed(0, 1, &[PrimitivePositionEdit {
            primitive: 0, expected_positions: &old, expected_indices: &indices, positions: &positions,
        }], &[PrimitivePositionTransform {
            primitive: 0, local_linear: Mat3::IDENTITY, affected: &[0], mirrored: &[], weighted: &[],
        }]).unwrap();
    };
    shift(&mut glb);
    let shifted = glb.encode().unwrap();
    GlbStructure::verify_mesh_geometry_transition(&before, &shifted, 0).unwrap();
    // 模拟外部工具写入新 POSITION，但仍附带原始角号和摘要。
    glb.json["meshes"][1]["extras"][KEY] = old_marks;
    let stale = glb.encode().unwrap();
    assert!(GlbStructure::verify_mesh_geometry_transition(&before, &stale, 0).is_err());
    let mut glb = reopen(&glb);
    assert!(glb.uv_seams(0).unwrap().is_empty());
    shift(&mut glb);
    assert!(glb.json["meshes"][1]["extras"].get(KEY).is_none());
    GlbStructure::verify_mesh_geometry_transition(&stale, &glb.encode().unwrap(), 0).unwrap();
}

#[test]
fn uv_seams_reverse_edge_origin_when_applying_negative_scale() {
    let mut glb = fixture();
    glb.json["nodes"][0] = json!({"mesh":0, "scale":[-1,1,1]});
    for primitive in glb.json["meshes"][0]["primitives"].as_array_mut().unwrap() {
        primitive.as_object_mut().unwrap().remove("targets");
    }
    glb.set_uv_seams(0, &[(0, 0), (1, 2)], true).unwrap();
    assert!(glb.bake_mesh_transform(0, Transform::IDENTITY).unwrap());
    assert_eq!(reopen(&glb).uv_seams(0).unwrap(), [(0, 2), (1, 0)]);
}

#[test]
fn uv_seams_use_corner_sources_and_reject_ambiguous_or_deleted_edges() {
    use VertexSource::{Interpolated, Original};
    let vertices = [Original(0), Original(1), Original(2), Original(3),
        Interpolated(vec![(0, 0.75), (1, 0.25)]), Interpolated(vec![(1, 0.75), (0, 0.25)])];
    let positions = [Vec3::ZERO; 6];
    let mut edit = PrimitiveTopologyEdit {
        primitive: 0, expected_positions: &positions[..4], expected_indices: &[0, 1, 2],
        vertices: &vertices, positions: &positions, indices: &[5, 1, 2, 2, 0, 4, 2, 4, 5],
    };
    let marked = vec![(0, 0)];
    assert_eq!(remap(marked.clone(), std::slice::from_ref(&edit)), [(0, 0), (0, 4), (0, 7)]);
    edit.expected_indices = &[0, 1, 2, 0, 1, 3];
    assert!(remap(marked.clone(), std::slice::from_ref(&edit)).is_empty(), "两个同向来源只有一个有标记");
    edit.expected_indices = &[0, 1, 2];
    edit.indices = &[0, 2, 3];
    assert!(remap(marked, &[edit]).is_empty(), "同角号已经变成无关边");
}
