//! 模式键、全选与直接启动变换共用生产选区及其网格快照。

use feathrise_editor_mesh::OPERATIONS;
use super::*;
use super::super::{mesh_geometry::{selection_center, selection_center_checked}, jobs::IMMEDIATE_VERTICES};
use crate::authoring::mesh_edit::mesh_geometry::native_edit_mesh;
use std::time::{Duration, Instant};

fn separated_triangles(count: usize) -> Arc<WorldMesh> {
    let points = (0..count).flat_map(|i| {
        let p = Vec3::X * (i * 2) as f32;
        [p, p + Vec3::X, p + Vec3::Y]
    }).collect::<Vec<_>>();
    let indices = (0..points.len() as u32).collect();
    Arc::new(native_edit_mesh(&[(points, indices)], None, Mat4::IDENTITY, Default::default()).unwrap())
}

fn complete(state: &mut MeshEditState, mesh: &Arc<WorldMesh>) -> Result<PendingSelection, String> {
    assert!(state.jobs.waiting() == Some(JobKind::SelectionGeometry));
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some((kind, result)) = state.jobs.poll() {
            assert!(kind == JobKind::SelectionGeometry);
            if let Some(done) = state.finish_selection(OPERATIONS.input.pick, mesh, result, false)? { return Ok(done); }
        }
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
}

#[test]
fn repeated_edge_mode_keeps_only_the_two_opposite_edges_and_their_cached_pivot() {
    let quad = (vec![Vec3::ZERO, Vec3::X, Vec3::X + Vec3::Y, Vec3::Y], vec![0, 1, 2, 0, 2, 3]);
    let mesh = Arc::new(native_edit_mesh(&[quad], None, Mat4::IDENTITY, Default::default()).unwrap());
    let opposite = mesh.edges().iter().enumerate().filter_map(|(id, &[a, b])|
        (mesh.vertices[a].y == mesh.vertices[b].y).then_some(id)).collect::<MeshSelection>();
    assert_eq!(opposite.len(), 2);
    let mut state = MeshEditState::default();
    state.kind = MeshElementKind::Edge;
    state.selected = opposite.clone();
    assert!(state.ensure_selection(&mesh, &opposite));
    assert_eq!(state.cached_origin(&mesh), Some(Vec3::new(0.5, 0.5, 0.0)));
    let vertices = state.pivot.as_ref().unwrap().vertices.clone();
    state.change_selection(&mesh, MeshElementKind::Edge, false);
    assert!(mesh.convert_selection(state.kind, state.kind, &opposite, &Default::default()).unwrap().same_snapshot(&opposite));
    assert!(state.selected.same_snapshot(&opposite));
    assert!(state.pivot.as_ref().unwrap().vertices.same_snapshot(&vertices));
    assert!(state.jobs.waiting().is_none());
}

#[test]
fn empty_and_sparse_picks_are_local_even_on_large_meshes() {
    let mesh = separated_triangles(IMMEDIATE_VERTICES + 1);
    let mut state = MeshEditState::default();
    let empty = state.selected.clone();
    state.change_selection(&mesh, MeshElementKind::Face, false);
    assert_eq!(state.kind, MeshElementKind::Face);
    assert!(state.selected.same_snapshot(&empty));
    assert!(state.pivot.is_none());
    let last = MeshSelection::single(mesh.faces().len() - 1);
    assert!(state.ensure_selection(&mesh, &last));
    assert_eq!(state.pivot.as_ref().unwrap().vertices.len(), 3);
    assert!(state.jobs.waiting().is_none());
    let high = MeshSelection::single(usize::MAX - 1);
    assert_eq!(high.iter().collect::<Vec<_>>(), [usize::MAX - 1]);
    assert!(high.fits(usize::MAX));
    assert!(!high.fits(usize::MAX - 1));
}

#[test]
fn cancelled_selection_never_publishes_partial_vertices_or_pivots() {
    let mesh = separated_triangles(IMMEDIATE_VERTICES + 1);
    let cancel = AtomicBool::new(true);
    let all = mesh.all(MeshElementKind::Face);
    assert!(MeshSelection::all_checked(mesh.count(MeshElementKind::Face), &cancel).is_err());
    assert!(mesh.convert_selection(MeshElementKind::Face, MeshElementKind::Edge, &all, &cancel).is_err());
    assert!(SelectionGeometry::build(&mesh, MeshElementKind::Face, all, false, &cancel).is_err());
    assert!(selection_center_checked(&mesh.vertices, &MeshSelection::single(0), &cancel).is_err());
}

#[test]
fn large_selection_and_pivot_publish_together_and_reject_late_results() {
    let mesh = separated_triangles(IMMEDIATE_VERTICES + 1);
    let mut state = MeshEditState::default();
    state.kind = MeshElementKind::Face;
    let initial = MeshSelection::single(0);
    state.selected = initial.clone();
    let old_center = state.selection_origin(&mesh).unwrap();
    state.change_selection(&mesh, MeshElementKind::Face, true);
    assert!(state.selected.same_snapshot(&initial));
    assert_eq!(state.cached_origin(&mesh), Some(old_center));
    complete(&mut state, &mesh).unwrap();
    assert_eq!(state.selected.len(), mesh.faces().len());
    let all = state.selected.clone();
    let pivot = state.pivot.as_ref().unwrap();
    assert_eq!(pivot.vertices.len(), mesh.vertices.len());
    assert_eq!(pivot.origin, selection_center(&mesh.vertices, &MeshSelection::all(mesh.vertices.len())));
    assert!(state.ensure_selection(&mesh, &all));
    assert!(state.jobs.waiting().is_none());

    state.change_selection(&mesh, MeshElementKind::Edge, false);
    assert_eq!(state.kind, MeshElementKind::Face);
    let other = separated_triangles(mesh.faces().len());
    assert!(complete(&mut state, &other).is_err());
    assert!(state.cached_origin(&other).is_none());
    assert!(state.selected.same_snapshot(&all));

    state.change_selection(&mesh, MeshElementKind::Vertex, false);
    state.selected = initial.clone();
    assert!(complete(&mut state, &mesh).is_err());
    assert!(state.selected.same_snapshot(&initial));
    assert_eq!(state.kind, MeshElementKind::Face);
}
