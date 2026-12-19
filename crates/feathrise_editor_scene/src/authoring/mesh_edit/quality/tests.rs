//! 使用真实来源映射，覆盖负缩放、硬边拆点、反向闭壳和局部多边面翻转。
use super::*;
use super::super::{native_source::NativeOrigin, topology_ops::shape_native_checked, types::ShapeEdit};
use crate::{authoring::source_glbs::{SourceGlbEdits, SourceGlbTarget},
    ui::scene_context_menu::{SceneObjectKey, SceneObjectTarget}};
use bevy::math::Mat4;
use feathrise_editor_animation_model::data::{EditFace, MeshEditingData, VertexSource};
use std::sync::Arc;

fn source(part: Primitive, editing: MeshEditingData) -> (NativeSource, Arc<WorldMesh>) {
    let world = Mat4::from_scale(Vec3::new(-2., 1., 1.));
    let origin = NativeOrigin::Scene {
        object: SceneObjectTarget { scene_id: feathrise_scene_content::SceneId("check".into()), revision: 1,
            key: SceneObjectKey::Placement { index: 0, id: "source".into(), mesh: None },
            name: "网格".into(), hidden: false, locked: false, copyable: true },
        source: SourceGlbTarget { path: "gltf/check.glb".into(), node: None, world },
        edits: SourceGlbEdits::default(), hash: "frozen".into(),
    };
    NativeSource::from_parts(origin, 0, world, (0, vec![part], vec![None], Arc::new(editing)), &Default::default()).unwrap()
}

#[test]
fn reversed_closed_shell_and_single_flipped_face_are_repaired_in_local_space() {
    let cancel = AtomicBool::new(false);
    let points = [Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z];
    let outward = [0,2,1, 0,1,3, 0,3,2, 1,2,3];
    for reversed in [0, 1, 4] {
        let mut indices: Vec<_> = (0..12).collect();
        for tri in indices.chunks_exact_mut(3).take(reversed) { tri.swap(1,2); }
        // 每个三角面使用独立属性角。检查应能跨硬边识别相邻面，负缩放不能把朝外误判为朝内。
        let part = (outward.map(|i| points[i]).to_vec(), indices);
        let (src, mesh) = source(part, MeshEditingData::default());
        let report = check(&mesh, Some(&src), &cancel).unwrap();
        assert_eq!(report.count(Issue::Boundary), 0);
        assert_eq!(report.count(Issue::Winding), if reversed == 1 { 4 } else { 0 });
        assert_eq!(report.count(Issue::Inward), if reversed == 4 { 4 } else { 0 });
        assert_eq!(corrections(&mesh, Some(&src.primitives), None, &cancel).unwrap(), MeshSelection::all(reversed));
        let selected = MeshSelection::single(0);
        let output = shape_native_checked(&src.primitives, &mesh, src.world, ShapeEdit::RecalculateNormals,
            MeshElementKind::Face, &selected, 0., None, &cancel).unwrap();
        assert_eq!(output.primitives[0].indices, (0u32..12).collect::<Vec<_>>());
        assert_eq!(output.selected, selected);
        if reversed == 1 {
            let fixed = |kind, selection| shape_native_checked(&src.primitives, &mesh, src.world,
                ShapeEdit::RecalculateNormals, kind, &selection, 0., None, &cancel).unwrap();
            let vertices = fixed(MeshElementKind::Vertex, mesh.all(MeshElementKind::Vertex));
            assert_eq!(vertices.selected, MeshSelection::all(4));
            let edge = (0..mesh.edges().len()).find(|&i| mesh.edge_corners(i).any(|c| c == (0,0))).unwrap();
            let edges = fixed(MeshElementKind::Edge, MeshSelection::single(edge));
            assert_eq!(edges.selected.len(), 1);
            let restored = edges.selected.iter().next().unwrap();
            assert!(edges.mesh.edge_corners(restored).any(|c| c == (0,2)));
        }
        assert!(check(&mesh, Some(&src), &AtomicBool::new(true)).is_err());
    }
}

#[test]
fn raw_degenerate_loose_nonmanifold_duplicate_and_bad_normals_are_locatable() {
    let part = (vec![Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z, -Vec3::Z],
        vec![0,1,2, 2,1,0, 0,1,3, 0,0,3]);
    let editing = MeshEditingData { bad_normals: vec![(0,1)], ..Default::default() };
    let (src, mesh) = source(part, editing);
    let report = check(&mesh, Some(&src), &AtomicBool::new(false)).unwrap();
    assert_eq!(report.count(Issue::Duplicate), 2);
    assert!(report.count(Issue::NonManifold) > 0);
    assert_eq!(report.count(Issue::Degenerate), 1);
    assert_eq!(report.count(Issue::Loose), 1);
    let map = mesh.source_vertices();
    assert!(report.selection(Issue::Degenerate).1.contains(map[3]));
    assert!(report.selection(Issue::Loose).1.contains(map[4]));
    assert!(report.selection(Issue::Normals).1.contains(map[1]));
}

#[test]
fn flipping_quad_splits_only_shared_corners_and_preserves_neighbors() {
    let part = (vec![Vec3::ZERO, Vec3::X, Vec3::X+Vec3::Y, Vec3::Y, Vec3::X*2.],
        vec![0,1,2, 0,2,3, 1,4,2]);
    let face = EditFace { primitive: 0, boundary: vec![0,1,2,5], triangles: vec![0,1] };
    let (src, mesh) = source(part, MeshEditingData { faces: vec![face], ..Default::default() });
    let selected = MeshSelection::single(0);
    let cancel = AtomicBool::new(false);
    let report = check(&mesh, Some(&src), &cancel).unwrap();
    assert_eq!(report.count(Issue::Boundary), 5);
    assert_eq!(report.count(Issue::Inward), 0);
    let offsets = vec![Some(vec![Vec3::Z;5])];
    let output = shape_native_checked(&src.primitives, &mesh, src.world, ShapeEdit::FlipNormals,
        MeshElementKind::Face, &selected, 0., Some(&offsets), &cancel).unwrap();
    let part = &output.primitives[0];
    assert_eq!(part.positions.len(), 7);
    assert_eq!(&part.indices[6..], &[1,4,2]);
    assert!(matches!(part.vertices[1], VertexSource::Original(1)));
    assert!(matches!(part.vertices[5], VertexSource::Flipped(1)));
    assert_eq!(output.mesh.faces().len(), 2);
    assert_eq!(output.mesh.faces()[0].indices().len(), 4);
    assert!(output.mesh.vertices.iter().all(|v| v.z == 1.));
    assert_eq!(output.selected, selected);
}
