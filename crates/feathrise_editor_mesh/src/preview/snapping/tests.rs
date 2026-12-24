//! 走实际预览接口。选择模式、目标模式互相独立，命中点取自冻结的世界网格。
use super::*;
use feathrise_editor_animation_model::gizmo::handles::{MoveCamera, MoveHandle};
use feathrise_editor_mesh_model::{geometry::native_world_mesh, quality::SourceGeometry};
use MeshElementKind::{Edge, Face, Vertex};

type Part = (Vec<Vec3>, Vec<u32>);

fn source(parts: &[Part]) -> PreviewSource<'_> {
    let world = Mat4::from_scale_rotation_translation(Vec3::new(1.1, 0.8, 1.4),
        Quat::from_rotation_z(0.24), Vec3::new(0.125, 0.21, 0.));
    PreviewSource { geometry: SourceGeometry { primitives: parts, offsets: None, bad_normals: &[] },
        world, previous: None }
}

fn gesture(mesh: &WorldMesh, selected: MeshElementKind, target: MeshElementKind) -> Gesture {
    let camera = MoveCamera::from_projection(&Projection::Perspective(PerspectiveProjection::default()),
        &GlobalTransform::from(Transform::from_xyz(0., 0., 10.)), Vec2::splat(1200.), 0.75).unwrap();
    let selected_elements = MeshSelection::single(0);
    let selected_vertices = mesh.selected_vertices(selected, &selected_elements);
    let origin = mesh.center(selected, 0);
    Gesture {
        selected_vertices, selected_elements, origin, snap_target: Some(target.into()), exact: None,
        symmetry_x: false, proportional: Default::default(), start_cursor: camera.project(origin), camera,
        constraint: MoveConstraint::View, handle: None, tool: MeshEditTool::Move, topology: None,
        parameter: None, dragging: false, valid: true, snapping: Default::default(), last_input: None,
        confirm_pending: false, confirmation: None,
    }
}

fn pair() -> [Part; 1] {
    [(vec![Vec3::new(-2., -0.4, 0.), Vec3::new(-1.2, -0.4, 0.), Vec3::new(-2., 0.4, 0.),
        Vec3::new(0.2, -1., 0.), Vec3::new(1.6, -0.8, -0.7), Vec3::new(1.6, 0.6, 0.2)],
        vec![0, 1, 2, 3, 4, 5])]
}

#[test]
fn all_selection_kinds_snap_to_real_points_before_grid_in_transformed_space() {
    let parts = pair();
    let src = source(&parts);
    let mesh = native_world_mesh(&parts, src.world).unwrap();
    let [a, b, c] = [3, 4, 5].map(|i| src.world.transform_point3(parts[0].0[i]));
    let destinations = [(Vertex, a), (Edge, a.lerp(b, 0.31)), (Face, a * 0.2 + b * 0.3 + c * 0.5)];
    for kind in [Vertex, Edge, Face] {
        for (target, point) in destinations {
            let g = gesture(&mesh, kind, target);
            let cursor = g.camera.project(point).unwrap();
            let PreviewChange::Positions(out, _, Some(hit)) = pointer_preview(&src, &g, &mesh, kind, cursor, true,
                &Default::default()).unwrap() else { panic!("{kind:?} 未吸到 {target:?}"); };
            assert!(point.abs_diff_eq(hit, 1e-5));
            for (i, &original) in parts[0].0.iter().enumerate() {
                if g.selected_vertices.contains(mesh.source_vertices()[i]) {
                    let delta = src.world.transform_vector3(out[0][i] - original);
                    assert!(delta.abs_diff_eq(point - g.origin, 1e-5));
                } else { assert_eq!(out[0][i], original); }
            }
        }
    }
}

#[test]
fn world_axis_plane_and_exact_input_keep_their_constraints() {
    let parts = pair();
    let src = source(&parts);
    let mesh = native_world_mesh(&parts, src.world).unwrap();
    let goal = src.world.transform_point3(parts[0].0[4]);
    let mut g = gesture(&mesh, Vertex, Vertex);
    let cursor = g.camera.project(goal).unwrap();
    for (constraint, handle, axes) in [(MoveConstraint::X, None, Vec3::X),
        (MoveConstraint::View, Some(MoveHandle::XyPlane), Vec3::new(1., 1., 0.))] {
        g.constraint = constraint;
        g.handle = handle;
        let PreviewChange::Positions(out, _, Some(hit)) = pointer_preview(&src, &g, &mesh, Vertex, cursor, false,
            &Default::default()).unwrap() else { panic!("约束后应保留命中点"); };
        assert_eq!(hit, goal);
        let delta = src.world.transform_vector3(out[0][0] - parts[0].0[0]);
        assert!(delta.abs_diff_eq((goal - g.origin) * axes, 1e-5));
    }
    g.exact = Some(ElementTransform::Move(Vec3::Z * 0.27));
    let PreviewChange::Positions(out, _, None) = pointer_preview(&src, &g, &mesh, Vertex, cursor, true,
        &Default::default()).unwrap() else { panic!("精确输入不能吸附"); };
    assert!(src.world.transform_point3(out[0][0]).abs_diff_eq(g.origin + Vec3::Z * 0.27, 1e-5));
}

#[test]
fn radius_is_logical_and_misses_fall_back_to_ctrl_grid() {
    let parts = pair();
    let src = source(&parts);
    let mesh = native_world_mesh(&parts, src.world).unwrap();
    let g = gesture(&mesh, Vertex, Vertex);
    let point = src.world.transform_point3(parts[0].0[4]);
    let offset = |px| g.camera.project(point).unwrap() + Vec2::X * px / g.camera.size / g.camera.inverse_scale;
    let snap = |px| pointer_preview(&src, &g, &mesh, Vertex, offset(px), true, &Default::default()).unwrap();
    assert!(matches!(snap(9.), PreviewChange::Positions(_, _, Some(p)) if p == point));
    let PreviewChange::Positions(out, _, None) = snap(11.) else { panic!("半径外应回退到步进吸附"); };
    let result = src.world.transform_point3(out[0][0]);
    assert!(result.abs_diff_eq(result.round(), 1e-5));
}

#[test]
fn selection_obstruction_and_symmetry_prevent_self_snaps() {
    let parts = [(vec![Vec3::NEG_X, Vec3::X, Vec3::Y, Vec3::NEG_Z * 2., Vec3::new(0.2, 0., -2.),
        Vec3::new(0., 0.4, -2.)], vec![0, 1, 2, 3, 4, 5])];
    let src = source(&parts);
    let mesh = native_world_mesh(&parts, src.world).unwrap();
    let mut g = gesture(&mesh, Vertex, Vertex);
    let project = |p| g.camera.project(src.world.transform_point3(p)).unwrap();
    let pick = |kind, p| crate::input::pick_target(&mesh, kind, *g.camera, project(p), Some(&g.selected_vertices), None);
    assert!(pick(Vertex, Vec3::NEG_X).is_none());
    assert!(pick(Edge, Vec3::NEG_X * 0.6).is_none());
    assert!(pick(Face, Vec3::Y * 0.3).is_none());
    assert!(pick(Vertex, Vec3::new(0., 0.4, -2.)).is_none());
    let cursor = project(Vec3::X);
    g.symmetry_x = true;
    let snap = |cancel: bool| hit(&src, &g, &mesh, &g.selected_vertices, cursor, &AtomicBool::new(cancel));
    assert!(snap(true).is_err());
    let exclusions = &g.snap_target.as_ref().unwrap().exclusions;
    assert!(exclusions.get().is_none());
    assert_eq!(snap(false).unwrap(), None);
    assert_eq!(exclusions.get().unwrap().len(), 2);
}
