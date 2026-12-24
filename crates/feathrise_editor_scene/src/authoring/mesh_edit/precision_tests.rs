//! 真实场景网格通过同一输入调度和显示回执应用一笔 XYZ 参数。
use super::*;
use feathrise_editor_mesh_model::precision::{Action, Mode, Pivot};

fn command(app: &mut App, node: Entity, action: Action) {
    run_mesh_action(app, node, MeshEditAction::Precision(action));
}

#[test]
fn precision_transforms_commit_once_with_selection_object_and_custom_pivots() {
    for (kind, mode, pivot, values) in [
        (MeshElementKind::Vertex, Mode::Translate, Pivot::Selection, Vec3::new(0.125, -0.025, 0.2)),
        (MeshElementKind::Vertex, Mode::Rotate, Pivot::Custom, Vec3::new(-10., 12., 7.)),
        (MeshElementKind::Edge, Mode::Rotate, Pivot::Object, Vec3::new(18., 0., 0.)),
        (MeshElementKind::Face, Mode::Scale, Pivot::Selection, Vec3::new(1.1, 1.2, 0.9)),
        (MeshElementKind::Vertex, Mode::Scale, Pivot::Object, Vec3::new(1.2, 1., 0.8)),
    ] {
        let (mut app, _, node) = app();
        enter_empty(&mut app, node);
        let before = mesh(&app);
        app.world_mut().resource_mut::<MeshEditState>().select_for_test(kind, 1);
        command(&mut app, node, Action::Toggle);
        command(&mut app, node, Action::Mode(Mode::Coordinates));
        command(&mut app, node, Action::ReadSelection);
        let center = app.world().resource::<MeshEditState>().precision.coordinates;
        let object = app.world().resource::<MeshEditState>().object_origin().unwrap();
        let custom = object + Vec3::new(0.12, -0.17, 0.09);
        let origin = match pivot {
            Pivot::Selection => center, Pivot::Custom => custom, Pivot::Object => object, Pivot::World => Vec3::ZERO,
        };
        app.world_mut().resource_mut::<MeshEditState>().precision.set_values(custom).unwrap();
        command(&mut app, node, Action::Pivot(pivot));
        command(&mut app, node, Action::Mode(mode));
        let mask = before.selected_vertices_checked(kind, &MeshSelection::single(0), &Default::default()).unwrap();
        assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
        let mut state = app.world_mut().resource_mut::<MeshEditState>();
        assert_eq!(state.display_origin(&before), Some(origin));
        state.precision.set_values(values).unwrap();
        command(&mut app, node, Action::Apply);
        assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 1,
            "{kind:?} {mode:?} {}", app.world().resource::<SceneEditorState>().status);
        let after = mesh(&app);
        assert_eq!(before.vertices.len(), after.vertices.len());
        for (id, &point) in before.vertices.iter().enumerate() {
            let expected = if !mask.contains(id) { point } else {
                match mode {
                    Mode::Translate => point + values,
                    Mode::Scale => origin + (point - origin) * values,
                    Mode::Rotate => origin + Quat::from_rotation_z(values.z.to_radians())
                        * (Quat::from_rotation_y(values.y.to_radians())
                        * (Quat::from_rotation_x(values.x.to_radians()) * (point - origin))),
                    Mode::Coordinates => unreachable!(),
                }
            };
            assert!(after.vertices.iter().any(|v| v.abs_diff_eq(expected, 0.00001)), "{kind:?} {mode:?} {expected:?}");
        }
    }
}

#[test]
fn precision_absolute_position_uses_center_and_rejects_invalid_scale() {
    let (mut app, _, node) = app();
    enter(&mut app, node);
    command(&mut app, node, Action::Toggle);
    command(&mut app, node, Action::Mode(Mode::Scale));
    for bad in [Vec3::ZERO, Vec3::NEG_X, Vec3::splat(f32::NAN)] {
        let mut state = app.world_mut().resource_mut::<MeshEditState>();
        assert!(state.precision.set_values(bad).is_err());
        assert_eq!(state.precision.values(), Vec3::ONE);
    }
    command(&mut app, node, Action::Mode(Mode::Coordinates));
    command(&mut app, node, Action::Pivot(Pivot::World));
    let target = Vec3::new(0.125, 0.5, -1.75);
    app.world_mut().resource_mut::<MeshEditState>().precision.set_values(target).unwrap();
    command(&mut app, node, Action::Apply);
    command(&mut app, node, Action::ReadSelection);
    assert!(app.world().resource::<MeshEditState>().precision.coordinates.abs_diff_eq(target, 1e-5));
    assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 1);
}
