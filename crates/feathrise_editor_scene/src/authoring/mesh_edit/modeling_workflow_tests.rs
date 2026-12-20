//! 由正式网格菜单请求进入后台选环、参数预览与提交，检查换参数、取消和撤销的边界。
use super::*;
use feathrise_scene_content::{EditableMeshGeometry, MeshFace};
use super::run_mesh_action as action;

fn surface(geometry: EditableMeshGeometry) -> (App, Entity, ScenePlacementRecord) {
    let mut before = record();
    before.asset_target = ScenePlacementAssetTarget::EditableMesh {
        geometry, color_srgb: [180; 3], roughness_milli: 600, collision: true,
    };
    let (mut app, _, node) = app_with_record(before.clone());
    app.world_mut().resource_mut::<SceneEditorState>().orthographic = true;
    enter_empty(&mut app, node);
    (app, node, before)
}

#[test]
fn menu_selects_ring_and_loop_then_slide_locks_cancels_and_undoes_one_commit() {
    use MeshEditAction::*;
    let points = (0..9).map(|i| [(i % 3 - 1) * 2000, (i / 3 - 1) * 2000, 0]).collect();
    let faces = [0, 1, 3, 4].map(|a| MeshFace::new(&[a, a + 1, a + 4, a + 3]).unwrap());
    let grid = EditableMeshGeometry::from_open_surface(points, faces.to_vec()).unwrap();
    let (mut app, node, before) = surface(grid);
    let original = mesh(&app);
    // 从几何位置找回格点，不依赖 GLB 各面角首次出现的顺序。
    let center = Vec3::from_array(before.translation);
    let vertex = |i: i32| {
        let target = center + Vec3::new((i % 3 - 1) as f32, (i / 3 - 1) as f32, 0.0);
        original.vertices.iter().position(|&p| p == target).unwrap()
    };
    let edge = |a, b| {
        let pair = [vertex(a), vertex(b)];
        1u128 << original.edges().iter().position(|e| e.iter().all(|v| pair.contains(v))).unwrap()
    };
    let seed = edge(3, 4);
    let ring = edge(0, 1) | seed | edge(6, 7);
    let chain = seed | edge(4, 5);
    // 滑移方向取决于首条有向边的左侧。GLB 面角排序可让该边从右指向左。
    let [a, b] = original.edges()[chain.trailing_zeros() as usize];
    let up = (original.vertices[b].x - original.vertices[a].x).signum();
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
        let after = preview_mesh(&app);
        assert_eq!(after.faces(), original.faces());
        assert_eq!(after.vertices.len(), 9);
        for (i, &point) in original.vertices.iter().enumerate() {
            let offset = if point.y == center.y { up * f32::from(sign) * 0.11 } else { 0.0 };
            let expected = point + Vec3::Y * offset;
            assert!(after.vertices[i].abs_diff_eq(expected, 1e-5), "11% 应始终从按下时的网格计算");
        }
        // 指针经过视口去点确认时，不可把按钮锁定的位置替换成新的落点。
        fixture::step(&mut app, node, Vec2::new(0.18, -0.08));
        assert_eq!(app.world().resource::<MeshEditState>().adjustment(), Some((true, f32::from(sign) * 0.11, true)));
        assert_eq!(preview_mesh(&app).vertices, after.vertices);
        assert_eq!(current(&app), &before);
        assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
        if sign > 0 {
            action(&mut app, node, Cancel);
            assert!(!app.world().resource::<MeshEditState>().moving());
            assert_eq!(current(&app), &before);
            assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
        } else {
            action(&mut app, node, Confirm);
            assert_committed(&app, &before, &after);
        }
        assert_eq!(app.world().resource::<MeshEditState>().selected, chain);
    }

    action(&mut app, node, Toggle);
    install_history(&mut app);
    app.world_mut().resource_mut::<SceneEditorState>().undo_requested = true;
    crate::authoring::drive_undo_redo_to_completion(&mut app);
    assert_eq!(current(&app), &before);
    let history = app.world().resource::<EditorAuthoringSession>();
    assert!(history.undo.is_empty());
    assert_eq!(history.redo.len(), 1);
}

fn weld_preview() -> (App, Entity, ScenePlacementRecord) {
    use MeshEditAction::*;
    // 底边长恰好 1 mm，0.9 mm 不能采用刚才有效的 1 mm 预览。
    let geometry = EditableMeshGeometry::from_open_surface(
        vec![[0,0,0], [2,0,0], [2000,2000,0], [-2000,2000,0]],
        vec![MeshFace::new(&[0,1,2,3]).unwrap()],
    ).unwrap();
    let (mut app, node, before) = surface(geometry);
    let center = Vec3::from_array(before.translation);
    let original = mesh(&app);
    let bottom = original.vertices.iter().enumerate()
        .filter(|(_, point)| point.y == center.y)
        .fold(0u128, |mask, (i, _)| mask | 1 << i);
    assert_eq!(bottom.count_ones(), 2);
    selection(&mut app, node, MeshElementKind::Vertex, bottom);
    action(&mut app, node, Shape(ShapeEdit::MergeByDistance));
    action(&mut app, node, AdjustParameter(10));
    (app, node, before)
}

#[test]
fn first_weld_rechecks_the_converted_surface_after_a_same_value_mesh_write() {
    use crate::ui::scene_source_glb::SceneProjection;
    use std::time::{Duration, Instant};

    let (mut app, node, before) = weld_preview();
    let after = preview_mesh(&app);
    assert_eq!(after.vertices.len(), 3);
    request(&mut app, MeshEditAction::Confirm);
    let deadline = Instant::now() + Duration::from_secs(5);
    let (mut rewritten, mut retried) = (false, false);
    loop {
        fixture::step(&mut app, node, Vec2::ZERO);
        let state = app.world().resource::<MeshEditState>();
        let projection = app.world().resource::<SceneProjection>();
        if let Some(entry) = state.native_scene_base() && let Some(reason) = projection.error(&entry) {
            panic!("焊接后的三角面必须按首次转换的表面重验，不能退回磁盘四边面：{reason}");
        }
        retried |= projection.retrying_comparison();
        if state.input_ready() && state.jobs.waiting().is_none() && !state.committing() { break; }
        if !rewritten && let Some(handle) = projection.compared_source_mesh() {
            // 第一次比较通过、包装前用原值写回真实资产，让 Bevy 发出正常的 Modified 事件。
            let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
            let same = meshes.get(&handle).unwrap().clone();
            meshes.insert(handle.id(), same).unwrap();
            rewritten = true;
        }
        assert!(Instant::now() < deadline, "{}", app.world().resource::<SceneEditorState>().status);
        std::thread::yield_now();
    }
    assert!(rewritten && retried, "应在认领新根前撤销第一份比较并重新核验");
    assert_committed(&app, &before, &after);
}

#[test]
fn distance_step_rejects_the_previous_weld_until_the_threshold_is_restored() {
    use MeshEditAction::*;
    let (mut app, node, before) = weld_preview();
    let center = Vec3::from_array(before.translation);
    let after = preview_mesh(&app);
    assert_eq!(after.vertices.len(), 3);
    assert_eq!(after.faces().len(), 1);
    let corners = after.faces()[0].indices();
    assert_eq!(corners.len(), 3);
    let expected = [Vec3::X * 0.0005, Vec3::new(1., 1., 0.), Vec3::new(-1., 1., 0.)];
    let start = corners.iter().position(|&i| after.vertices[i as usize].y == center.y).unwrap();
    for (&corner, point) in corners.iter().cycle().skip(start).zip(expected) {
        assert!(after.vertices[corner as usize].abs_diff_eq(center + point, 1e-5));
    }
    action(&mut app, node, AdjustParameter(-1));
    let state = app.world().resource::<MeshEditState>();
    assert_eq!(state.adjustment(), Some((false, 0.0009, true)));
    assert!(!state.movement.as_ref().unwrap().gesture.valid);
    action(&mut app, node, Confirm);
    assert!(app.world().resource::<MeshEditState>().moving());
    assert_eq!(current(&app), &before);
    assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
    action(&mut app, node, AdjustParameter(1));
    fixture::step(&mut app, node, Vec2::new(-0.17, 0.04));
    assert_eq!(app.world().resource::<MeshEditState>().adjustment(), Some((false, 0.001, true)));
    assert_eq!(preview_mesh(&app).vertices, after.vertices);
    action(&mut app, node, Confirm);
    assert_committed(&app, &before, &after);
}
