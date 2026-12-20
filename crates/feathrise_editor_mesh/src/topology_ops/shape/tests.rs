//! 以完整场景配方和原生三角面验证焊接、边界操作与镜像。输入快照不随候选变化。

use super::*;
use feathrise_editor_mesh_model::geometry::native_world_mesh;
use crate::topology_ops::{extrude_native, extrude_record};
use bevy::math::Vec3;
use std::sync::atomic::AtomicBool;
use feathrise_scene_content::{ScenePlacementAssetTarget, EditableMeshGeometry};

fn cube() -> ScenePlacementRecord {
    serde_json::from_value(serde_json::json!({
        "id":"shape", "asset_path":"", "asset_target":ScenePlacementAssetTarget::DEFAULT_CUBOID,
        "translation":[0,0,0], "scale":[1,1,1], "yaw_degrees":0
    })).unwrap()
}

fn shape_record(
    record: &ScenePlacementRecord, action: ShapeEdit, kind: MeshElementKind, selected: &MeshSelection,
    distance: f32, world: Option<Mat4>,
) -> Result<ScenePlacementRecord, String> {
    super::super::fixtures::run(record, world, kind, selected, |s, m, selected| {
        shape_native_checked(&s.primitives, m, s.world, action, kind, selected, distance, None, &AtomicBool::new(false)).map(Some)
    }).map(|out| out.record)
}

fn geometry(record: &ScenePlacementRecord) -> EditableMeshGeometry {
    record.asset_target.editable_geometry().unwrap()
}

#[test]
fn delete_opens_the_shell_and_fill_restores_a_checked_closed_mesh() {
    for kind in [MeshElementKind::Face, MeshElementKind::Edge, MeshElementKind::Vertex] {
        let original = cube();
        let open = shape_record(&original, ShapeEdit::Delete, kind, &MeshSelection::single(0), 0.0, None).unwrap();
        let geo = geometry(&open);
        assert!(geo.is_open());
        assert!(!geometry(&original).is_open());
        let boundary = geo.edges().iter().enumerate().filter_map(|(i, _)|
            geo.edge_faces()[i].contains(&usize::MAX).then_some(i)).collect();
        if kind == MeshElementKind::Face {
            let closed = shape_record(&open, ShapeEdit::Fill, MeshElementKind::Edge, &boundary, 0.0, None).unwrap();
            assert!(!geometry(&closed).is_open());
            assert_eq!(geometry(&closed).face_count(), 6);
            assert_eq!(geometry(&closed).vertex_count(), 8);
            let text = serde_json::to_string(&closed).unwrap();
            let reopened: ScenePlacementRecord = serde_json::from_str(&text).unwrap();
            assert_eq!(geometry(&closed), geometry(&reopened));
        }
    }
    assert!(shape_record(&cube(), ShapeEdit::Delete, MeshElementKind::Face, &MeshSelection::all(6), 0.0, None).is_err());
}

#[test]
fn normal_tools_repair_an_inside_out_cube_without_changing_points_or_diagonals() {
    use feathrise_editor_mesh_model::{geometry::world_mesh, quality::Issue};
    use crate::quality::check;
    let original = cube();
    let all = MeshSelection::all(6);
    let face = MeshElementKind::Face;
    let report = check(&world_mesh(&original).unwrap(), None, &AtomicBool::new(false)).unwrap();
    assert!(Issue::ALL.into_iter().all(|issue| report.count(issue) == 0));
    let flipped = shape_record(&original, ShapeEdit::FlipNormals, face, &all, 0., None).unwrap();
    let report = check(&world_mesh(&flipped).unwrap(), None, &AtomicBool::new(false)).unwrap();
    assert_eq!(report.count(Issue::Inward), 6);
    let repaired = shape_record(&flipped, ShapeEdit::RecalculateNormals, face, &all, 0., None).unwrap();
    assert_eq!(geometry(&repaired), geometry(&original));
    assert_eq!(geometry(&repaired).triangles(), geometry(&original).triangles());
    assert_eq!(shape_record(&original, ShapeEdit::RecalculateNormals, face, &all, 0., None).unwrap(), original);
    let first = MeshSelection::single(0);
    let open = shape_record(&original, ShapeEdit::Delete, face, &first, 0., None).unwrap();
    assert!(shape_record(&open, ShapeEdit::FlipNormals, face, &first, 0., None).is_err());
    let flip = |record| shape_record(record, ShapeEdit::FlipNormals, face, &MeshSelection::all(5), 0., None).unwrap();
    let flipped = flip(&open);
    assert_ne!(geometry(&flipped), geometry(&open));
    assert_eq!(geometry(&flip(&flipped)), geometry(&open));
}

#[test]
fn scene_extrusion_keeps_adjacent_caps_and_does_not_build_an_internal_wall() {
    let record = cube();
    let geo = geometry(&record);
    let selected = geo.edge_faces()[0].into_iter().collect();
    let after = extrude_record(&record, &selected, 0.2, None).unwrap();
    assert_eq!(geometry(&after).face_count(), 12);
    assert_eq!(geometry(&after).vertex_count(), 14);
    assert!(!geometry(&after).is_open());
    let next = extrude_record(&after, &selected, 0.1, None).unwrap();
    assert_eq!(geometry(&next).face_count(), 18);
    assert!(extrude_record(&record, &MeshSelection::all(6), 1.0, None).is_err());
}

#[test]
fn native_region_skips_shared_diagonal_and_selects_both_caps_after_another_extrusion() {
    let mut parts = vec![(vec![Vec3::ZERO, Vec3::X, Vec3::X + Vec3::Y, Vec3::Y], vec![0,1,2,0,2,3])];
    let mut selected = MeshSelection::all(2);
    let mut mesh = std::sync::Arc::new(native_world_mesh(&parts, Mat4::IDENTITY).unwrap());
    for (count, triangles) in [(6, 10), (10, 18)] {
        let result = extrude_native(&parts, &mesh, Mat4::IDENTITY, &selected, 0.25, None, &Default::default()).unwrap().unwrap();
        assert_eq!(result.mesh.faces().len(), count);
        assert_eq!(result.mesh.source_faces().len(), triangles);
        mesh = result.mesh;
        let part = &result.primitives[0];
        assert_eq!(part.indices.iter().collect::<HashSet<_>>().len(), part.positions.len(), "旧顶帽不得留下孤点");
        assert_eq!(result.selected, MeshSelection::all(2));
        selected = result.selected;
        parts = result.primitives.iter().map(|p| (p.positions.clone(), p.indices.clone())).collect();
    }
}

#[test]
fn native_delete_and_weld_compact_unused_vertices_and_reject_empty_primitives() {
    let parts = vec![(vec![Vec3::ZERO, Vec3::X, Vec3::X + Vec3::Y, Vec3::Y], vec![0,1,2,0,2,3])];
    let mesh = native_world_mesh(&parts, Mat4::IDENTITY).unwrap();
    for (action, kind, selection) in [
        (ShapeEdit::Delete, MeshElementKind::Face, MeshSelection::single(0)),
        (ShapeEdit::Delete, MeshElementKind::Vertex, MeshSelection::single(1)),
        (ShapeEdit::Merge, MeshElementKind::Vertex, MeshSelection::all(2)),
        (ShapeEdit::MergeByDistance, MeshElementKind::Vertex, MeshSelection::all(2)),
    ] {
        let result = shape_native_checked(&parts, &mesh, Mat4::IDENTITY, action, kind, &selection, 1.0, None, &AtomicBool::new(false)).unwrap();
        assert_eq!(result.primitives[0].positions.len(), 3);
        assert_eq!(result.mesh.faces().len(), 1);
    }
    assert!(shape_native_checked(&parts, &mesh, Mat4::IDENTITY, ShapeEdit::Delete,
        MeshElementKind::Face, &MeshSelection::all(2), 0.0, None, &AtomicBool::new(false)).is_err());
    assert_eq!(mesh.faces().len(), 2);
}

#[test]
fn native_mirror_reverses_winding_and_shares_the_center_edge() {
    let parts = vec![(vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![0,1,2])];
    let mesh = native_world_mesh(&parts, Mat4::IDENTITY).unwrap();
    let result = shape_native_checked(&parts, &mesh, Mat4::IDENTITY, ShapeEdit::Mirror,
        MeshElementKind::Face, &MeshSelection::single(0), 0.0, None, &AtomicBool::new(false)).unwrap();
    assert_eq!(result.mesh.vertices.len(), 4);
    assert_eq!(result.mesh.edges().len(), 5);
    let part = &result.primitives[0];
    for tri in part.indices.chunks_exact(3) {
        let [a,b,c] = [tri[0],tri[1],tri[2]].map(|v| part.positions[v as usize]);
        assert!((b - a).cross(c - a).z > 0.0);
    }
}

#[test]
fn bridge_two_open_triangles_joins_only_their_boundaries() {
    let mut points = vec![Vec3::ZERO, Vec3::X, Vec3::Y];
    points.extend([Vec3::Z, Vec3::Z + Vec3::X, Vec3::Z + Vec3::Y]);
    let parts = vec![(points, vec![0,2,1,3,4,5])];
    let mesh = native_world_mesh(&parts, Mat4::IDENTITY).unwrap();
    let result = shape_native_checked(&parts, &mesh, Mat4::IDENTITY, ShapeEdit::Bridge,
        MeshElementKind::Edge, &MeshSelection::all(6), 0.0, None, &AtomicBool::new(false)).unwrap();
    assert_eq!(result.mesh.faces().len(), 5);
    assert_eq!(result.mesh.source_faces().len(), 8);
    assert_eq!(result.mesh.vertices.len(), 6);
    assert_eq!(result.mesh.edges().len(), 9);
    assert!(shape_native_checked(&parts, &mesh, Mat4::IDENTITY, ShapeEdit::Bridge,
        MeshElementKind::Edge, &MeshSelection::all(5), 0.0, None, &AtomicBool::new(false)).is_err());
}

#[test]
fn subdivision_surface_rounds_the_cube_and_preserves_the_new_author_topology_after_reopen() {
    let record = cube();
    let old = geometry(&record);
    let after = shape_record(&record, ShapeEdit::SubdivisionSurface, MeshElementKind::Vertex,
        &MeshSelection::default(), 0.0, None).unwrap();
    let geo = geometry(&after);
    assert_eq!((geo.vertex_count(), geo.face_count()), (26,24));
    let expected = old.vertices()[0].map(|n| (f64::from(n) * 5.0 / 9.0).round() as i32);
    assert_eq!(geo.vertices()[0], expected);
    let reloaded: ScenePlacementRecord = serde_json::from_str(&serde_json::to_string(&after).unwrap()).unwrap();
    assert_eq!(geometry(&reloaded), geo);
    let next = shape_record(&after, ShapeEdit::SubdivisionSurface, MeshElementKind::Face,
        &MeshSelection::all(24), 0.0, None).unwrap();
    assert_eq!(geometry(&next).face_count(), 96);
}

#[test]
fn subdivision_surface_keeps_the_glb_seam_and_smooths_open_boundaries() {
    let parts = vec![(vec![Vec3::ZERO, Vec3::X, Vec3::ONE - Vec3::Z], vec![0,1,2]),
        (vec![Vec3::ZERO, Vec3::ONE - Vec3::Z, Vec3::Y], vec![0,1,2])];
    let mesh = native_world_mesh(&parts, Mat4::IDENTITY).unwrap();
    let result = shape_native_checked(&parts, &mesh, Mat4::IDENTITY, ShapeEdit::SubdivisionSurface,
        MeshElementKind::Vertex, &MeshSelection::default(), 0.0, None, &AtomicBool::new(false)).unwrap();
    assert_eq!(result.mesh.vertices.len(), 11);
    assert_eq!(result.mesh.faces().len(), 6);
    assert_eq!(result.mesh.source_faces().len(), 12);
    assert!(result.mesh.faces().iter().all(|f| f.indices().len() == 4));
    assert_eq!(result.primitives[0].positions[0], Vec3::new(0.125, 0.125, 0.0));
    assert_eq!(result.primitives[0].positions[0], result.primitives[1].positions[0]);
    assert!(matches!(result.primitives[0].vertices[0], feathrise_editor_animation_model::data::VertexSource::Refined { .. }));
}

#[test]
fn subdivision_reclaims_only_replaced_corners_and_keeps_morphed_loose_points() {
    use feathrise_editor_mesh_model::geometry::native_edit_mesh;
    use feathrise_editor_animation_model::data::{EditFace, MeshEditingData};
    // 对角线的两端各有两个渲染角。最后一点是原文件中的孤点，有独立形态偏移。
    let xy = Vec3::X + Vec3::Y;
    let parts = [(vec![Vec3::ZERO, Vec3::X, xy, Vec3::ZERO, xy, Vec3::Y, Vec3::Z], vec![0,1,2,3,4,5])];
    let offsets = [Some(vec![Vec3::Z, Vec3::Z, Vec3::Z, Vec3::Z, Vec3::Z, Vec3::Z, Vec3::Z * 2.])];
    let face = EditFace { primitive: 0, triangles: vec![0,1], boundary: vec![0,1,4,5] };
    let data = MeshEditingData { faces: vec![face], ..Default::default() };
    let mesh = native_edit_mesh(&parts, Some(&offsets), Mat4::IDENTITY, std::sync::Arc::new(data)).unwrap();
    let result = shape_native_checked(&parts, &mesh, Mat4::IDENTITY, ShapeEdit::SubdivisionSurface,
        MeshElementKind::Face, &MeshSelection::all(1), 0., Some(&offsets), &AtomicBool::new(false)).unwrap();
    assert_eq!(result.mesh.vertices.len(), 10);
    assert_eq!(result.mesh.faces().len(), 4);
    assert!(result.mesh.vertices.contains(&(Vec3::Z * 3.)));
    assert_eq!(result.mesh.vertices.iter().filter(|v| v.z == 1.).count(), 9);
}

#[test]
fn distance_welding_uses_world_scale_and_transitive_neighbors() {
    let points = [DVec3::ZERO, DVec3::X, DVec3::X * 2.0, DVec3::X * 6.0];
    assert!(weld::nearby(&[0, 1], &points, 1.0, |p| p * 2.0, &AtomicBool::new(false)).is_err());
    assert_eq!(weld::nearby(&[0, 1, 2, 3], &points, 2.0, |p| p * 2.0, &AtomicBool::new(false)).unwrap(), vec![vec![0, 1, 2]]);
}

#[test]
fn weld_interrupts_a_dense_bucket_during_pair_comparisons() {
    use std::{cell::Cell, sync::atomic::Ordering};
    let count = 1024;
    let work = MeshWork {
        points: (0..count).map(|i| DVec3::X * (i as f64 / count as f64)).collect(),
        faces: vec![], edges: vec![],
    };
    for stop in [1, 1000] {
        let cancel = AtomicBool::new(false);
        let calls = Cell::new(0);
        let result = changes(&work, ShapeEdit::MergeByDistance, MeshElementKind::Vertex,
            &MeshSelection::all(count), 1., |v| {
                calls.set(calls.get() + 1);
                if calls.get() == stop { cancel.store(true, Ordering::Release); }
                v
            }, &cancel);
        assert!(result.is_err());
        assert_eq!(calls.get(), stop, "取消后不应再换算下一次点对距离");
    }
}
