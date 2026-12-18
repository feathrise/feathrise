//! 由正式网格菜单请求进入后台选环、参数预览与提交，检查换参数、取消和撤销的边界。
use super::*;
use feathrise_scene_content::{EditableMeshGeometry, MeshFace};
use super::run_mesh_action as action;

fn surface(geometry: EditableMeshGeometry) -> (App, Entity, ScenePlacementRecord) {
    let (mut app, root, node) = ortho_app();
    let mut before = current(&app).clone();
    before.asset_target = ScenePlacementAssetTarget::EditableMesh {
        geometry, color_srgb: [180; 3], roughness_milli: 600, collision: true,
    };
    let scene = {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        let draft = session.draft.as_mut().unwrap();
        draft.placements.placements[0] = before.clone();
        draft.scene_id.clone()
    };
    app.world_mut().entity_mut(root).insert(feathrise_scene::ScenePlacementInstance::new(&scene, &before));
    enter_empty(&mut app, node);
    (app, node, before)
}

#[test]
fn menu_selects_ring_and_loop_then_slide_locks_cancels_and_undoes_one_commit() {
    use MeshEditAction::*;
    let points = (0..9).map(|i| [(i % 3 - 1) * 2000, (i / 3 - 1) * 2000, 0]).collect();
    let faces = [0, 1, 3, 4].map(|a| MeshFace::new(&[a, a + 1, a + 4, a + 3]).unwrap());
    let grid = EditableMeshGeometry::from_open_surface(points, faces.to_vec()).unwrap();
    let (mut app, node, before) = surface(grid.clone());
    let mesh = app.world().resource::<MeshEditState>().world_mesh.as_ref().unwrap();
    let edge = |a, b| 1u128 << mesh.edges().iter().position(|e| e.contains(&a) && e.contains(&b)).unwrap();
    let seed = edge(3, 4);
    let ring = edge(0, 1) | seed | edge(6, 7);
    let chain = seed | edge(4, 5);
    selection(&mut app, node, MeshElementKind::Edge, seed);
    action(&mut app, node, SelectLoop { ring: true });
    assert_eq!(app.world().resource::<MeshEditState>().selected, ring);
    selection(&mut app, node, MeshElementKind::Edge, seed);
    action(&mut app, node, SelectLoop { ring: false });
    assert_eq!(app.world().resource::<MeshEditState>().selected, chain);

    for sign in [1, -1] {
        action(&mut app, node, Slide);
        action(&mut app, node, AdjustParameter(sign * 10));
        action(&mut app, node, AdjustParameter(sign));
        let after = preview(&app);
        let geometry = after.asset_target.editable_geometry().unwrap();
        assert_eq!(geometry.faces(), grid.faces());
        for (i, &point) in grid.vertices().iter().enumerate() {
            let mut expected = point;
            if (3..6).contains(&i) { expected[1] = i32::from(sign) * 220; }
            assert_eq!(geometry.vertices()[i], expected, "11% 应始终从按下时的网格计算");
        }
        // 指针经过视口去点确认时，不可把按钮锁定的位置替换成新的落点。
        fixture::step(&mut app, node, Vec2::new(0.18, -0.08));
        assert_eq!(app.world().resource::<MeshEditState>().adjustment(), Some((true, f32::from(sign) * 0.11, true)));
        assert_eq!(preview(&app), after);
        assert_eq!(current(&app), &before);
        assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
        if sign > 0 {
            action(&mut app, node, Cancel);
            assert!(!app.world().resource::<MeshEditState>().moving());
            assert_eq!(current(&app), &before);
            assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
        } else {
            action(&mut app, node, Confirm);
            assert_one_commit(&app, &before, &after);
        }
        assert_eq!(app.world().resource::<MeshEditState>().selected, chain);
    }

    action(&mut app, node, Toggle);
    install_history(&mut app);
    app.world_mut().resource_mut::<SceneEditorState>().undo_requested = true;
    app.world_mut().run_system_once(crate::authoring::apply_undo_redo).unwrap();
    assert_eq!(current(&app), &before);
    let history = app.world().resource::<EditorAuthoringSession>();
    assert!(history.undo.is_empty());
    assert_eq!(history.redo.len(), 1);
}

#[test]
fn distance_step_rejects_the_previous_weld_until_the_threshold_is_restored() {
    use MeshEditAction::*;
    // 底边长恰好 1 mm，0.9 mm 不能采用刚才有效的 1 mm 预览。
    let geometry = EditableMeshGeometry::from_open_surface(
        vec![[0,0,0], [2,0,0], [2000,2000,0], [-2000,2000,0]],
        vec![MeshFace::new(&[0,1,2,3]).unwrap()],
    ).unwrap();
    let (mut app, node, before) = surface(geometry);
    selection(&mut app, node, MeshElementKind::Vertex, 0b11);
    action(&mut app, node, Shape(ShapeEdit::MergeByDistance));
    action(&mut app, node, AdjustParameter(10));
    let after = preview(&app);
    let triangle = after.asset_target.editable_geometry().unwrap();
    assert_eq!(triangle.vertices(), &[[1,0,0], [2000,2000,0], [-2000,2000,0]]);
    assert_eq!(triangle.faces()[0].indices(), &[0,1,2]);
    action(&mut app, node, AdjustParameter(-1));
    let state = app.world().resource::<MeshEditState>();
    assert_eq!(state.adjustment(), Some((false, 0.0009, true)));
    assert!(!state.movement.as_ref().unwrap().valid);
    action(&mut app, node, Confirm);
    assert!(app.world().resource::<MeshEditState>().moving());
    assert_eq!(current(&app), &before);
    assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
    action(&mut app, node, AdjustParameter(1));
    fixture::step(&mut app, node, Vec2::new(-0.17, 0.04));
    assert_eq!(app.world().resource::<MeshEditState>().adjustment(), Some((false, 0.001, true)));
    assert_eq!(preview(&app), after);
    action(&mut app, node, Confirm);
    assert_one_commit(&app, &before, &after);
}
