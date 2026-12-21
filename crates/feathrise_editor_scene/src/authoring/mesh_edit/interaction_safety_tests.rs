//! 建模整合的实际输入回归：布局身份、框选确认、真实面标记及工具栏即时拓扑候选。

use feathrise_editor_mesh_session::test_support::SelectElements;
use feathrise_editor_mesh::OPERATIONS;
use super::*;
use bevy::ui::RelativeCursorPosition;
use feathrise_scene_content::{EditableMeshGeometry, MeshFace};

#[test]
fn malformed_mesh_never_enters_the_dynamic_selection_or_render_index_path() {
    let geometry = record().asset_target.editable_geometry().unwrap();
    let mut before = serde_json::to_value(record()).unwrap();
    before["asset_target"] = serde_json::to_value(ScenePlacementAssetTarget::EditableMesh {
        geometry,
        color_srgb: [31, 41, 59],
        roughness_milli: 700,
        collision: true,
    }).unwrap();
    before["asset_target"]["geometry"]["faces"][0]["vertices"][0] = 63.into();
    assert!(serde_json::from_value::<ScenePlacementRecord>(before).is_err(),
        "加载时拒绝坏索引，不能生成可进入拾取或渲染的类型");
}

fn ortho_app() -> (App, Entity, Entity) {
    let (mut app, root, node) = app();
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .orthographic = true;
    (app, root, node)
}

fn mouse(app: &mut App, down: bool) {
    let mut input = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
    if down {
        input.press(MouseButton::Left);
    } else {
        input.release(MouseButton::Left);
    }
}

#[test]
fn model_navigation_pauses_mesh_input_without_losing_selection_or_masking_a_stale_target() {
    use feathrise_editor_animation_model::media::{AssetPreviewDrag, AssetPreviewNavigation};
    let (mut app, _, node) = app();
    enter(&mut app, node);
    let selected = app.world().resource::<MeshEditState>().selected.clone();
    for drag in [AssetPreviewDrag::ModelOrbit, AssetPreviewDrag::ModelPan] {
        // 模型控制器在松键帧清除 drag，但仍独占这次释放。
        for held in [true, false] {
            app.insert_resource(AssetPreviewNavigation {
                drag: held.then_some(drag), mouse_captured: true, ..default()
            });
            let mut mouse = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
            if held { mouse.press(drag.button()); } else { mouse.release(drag.button()); }
            request(&mut app, MeshEditAction::Kind(MeshElementKind::Face));
            fixture::step(&mut app, node, Vec2::ZERO);
            let state = app.world().resource::<MeshEditState>();
            assert!(state.input_ready() && state.selected.same_snapshot(&selected));
            assert_eq!(state.kind, MeshElementKind::Vertex);
        }
        app.insert_resource(AssetPreviewNavigation::default());
        fixture::step(&mut app, node, Vec2::ZERO);
        assert_eq!(app.world().resource::<MeshEditState>().kind, MeshElementKind::Vertex);
    }
    app.insert_resource(AssetPreviewNavigation { drag: Some(AssetPreviewDrag::ModelOrbit), ..default() });
    app.world_mut().resource_mut::<EditorAuthoringSession>().revision += 1;
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(!app.world().resource::<MeshEditState>().active());
}

#[test]
fn tree_menu_owns_input_but_keeps_the_current_mesh_and_selection() {
    use crate::ui::scene_context_menu::SceneContextMenuState;
    let (mut app, _, node) = app();
    enter(&mut app, node);
    let selected = app.world().resource::<MeshEditState>().selected.clone();
    app.insert_resource(SceneContextMenuState::captured_for_test());
    request(&mut app, MeshEditAction::Kind(MeshElementKind::Face));
    fixture::step(&mut app, node, Vec2::ZERO);
    let state = app.world().resource::<MeshEditState>();
    assert!(state.input_ready() && state.selected.same_snapshot(&selected));
    assert_eq!(state.kind, MeshElementKind::Vertex);
    app.world_mut().resource_mut::<EditorAuthoringSession>().revision += 1;
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(!app.world().resource::<MeshEditState>().active());
}

#[test]
fn mesh_quick_drag_keeps_both_box_corners() {
    use crate::authoring::test_support::{pointer_canvas, quick_drag};
    for same_frame in [false, true] {
        let (mut app, _, node) = ortho_app();
        pointer_canvas(&mut app, node);
        enter_empty(&mut app, node);
        let (start, end) = (Vec2::splat(-0.3), Vec2::splat(0.3));
        press(&mut app, KeyCode::KeyB);
        if !same_frame { fixture::step(&mut app, node, start); }
        quick_drag(&mut app, start, end);
        fixture::step(&mut app, node, Vec2::ZERO);
        let state = app.world().resource::<MeshEditState>();
        assert!(!state.boxing());
        assert!(state.selected_count() > 1);
        assert_eq!(state.selected, (OPERATIONS.input.in_box)(&super::mesh(&app),
            MeshElementKind::Vertex, *fixture::camera(&app), start, end, &Default::default()).unwrap());
    }
}

#[test]
fn interrupted_box_selection_keeps_the_previous_vertices() {
    for button in [MouseButton::Right, MouseButton::Middle] {
        let (mut app, _, node) = ortho_app();
        enter(&mut app, node);
        app.world_mut().resource_mut::<MeshEditState>().selected = (1 << 7).into();
        press(&mut app, KeyCode::KeyB);
        fixture::step(&mut app, node, Vec2::ZERO);
        mouse(&mut app, true);
        fixture::step(&mut app, node, Vec2::splat(-0.3));
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(button);
        mouse(&mut app, false);
        fixture::step(&mut app, node, Vec2::splat(0.3));
        let state = app.world().resource::<MeshEditState>();
        assert!(!state.boxing());
        assert_eq!(state.selected, 1 << 7);
        assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
    }
}

#[test]
fn box_selection_rejects_layout_resize_even_before_render_camera_changes() {
    let (mut app, _, node) = ortho_app();
    enter(&mut app, node);
    app.world_mut().resource_mut::<MeshEditState>().selected = (1 << 7).into();
    let before = current(&app).clone();
    press(&mut app, KeyCode::KeyB);
    fixture::step(&mut app, node, Vec2::splat(-0.3));
    mouse(&mut app, true);
    fixture::step(&mut app, node, Vec2::splat(-0.3));
    fixture::step(&mut app, node, Vec2::splat(0.3));
    let camera = app
        .world()
        .resource::<MeshEditState>()
        .box_selection
        .as_ref()
        .unwrap()
        .camera;
    app.world_mut()
        .entity_mut(node)
        .get_mut::<ComputedNode>()
        .unwrap()
        .size += Vec2::X * 100.0;
    assert_eq!(
        fixture::camera(&app),
        camera,
        "渲染尺寸未更新时仍须检测节点布局变化"
    );
    mouse(&mut app, false);
    fixture::step(&mut app, node, Vec2::splat(0.3));
    let state = app.world().resource::<MeshEditState>();
    assert!(!state.boxing());
    assert!(state.releasing_mouse());
    assert_eq!(state.selected, 1 << 7);
    assert_eq!(current(&app), &before);
    assert!(
        app.world()
            .resource::<EditorAuthoringSession>()
            .undo
            .is_empty()
    );
}

#[test]
fn boxing_confirm_uses_last_rectangle_and_without_rectangle_exits_without_changes() {
    for has_rectangle in [false, true] {
        let (mut app, _, node) = ortho_app();
        enter(&mut app, node);
        app.world_mut().resource_mut::<MeshEditState>().selected = (1 << 7).into();
        let before = current(&app).clone();
        press(&mut app, KeyCode::KeyB);
        fixture::step(&mut app, node, Vec2::splat(-0.3));
        if has_rectangle {
            mouse(&mut app, true);
            fixture::step(&mut app, node, Vec2::splat(-0.3));
            fixture::step(&mut app, node, Vec2::splat(0.3));
        }
        app.world_mut()
            .entity_mut(node)
            .get_mut::<RelativeCursorPosition>()
            .unwrap()
            .cursor_over = false;
        if has_rectangle {
            request(&mut app, MeshEditAction::Confirm);
        } else {
            press(&mut app, KeyCode::Enter);
        }
        fixture::step(&mut app, node, Vec2::splat(0.45));
        let state = app.world().resource::<MeshEditState>();
        assert!(!state.boxing(), "确认入口必须结束当前框选");
        assert!(state.releasing_mouse());
        if has_rectangle {
            let mesh = super::mesh(&app);
            assert_eq!(
                state.selected,
                (OPERATIONS.input.in_box)(&mesh,
                    MeshElementKind::Vertex,
                    *fixture::camera(&app),
                    Vec2::splat(-0.3),
                    Vec2::splat(0.3),
                    &Default::default(),
                ).unwrap()
            );
            assert!(state.selected_count() > 1);
        } else {
            assert_eq!(state.selected, 1 << 7);
        }
        assert_eq!(current(&app), &before);
        assert!(
            app.world()
                .resource::<EditorAuthoringSession>()
                .undo
                .is_empty()
        );
        assert!(!app.world().resource::<SceneEditorState>().dirty);
        mouse(&mut app, false);
        fixture::step(&mut app, node, Vec2::splat(0.45));
        assert!(!app.world().resource::<MeshEditState>().boxing());
    }
}

fn concave_prism() -> EditableMeshGeometry {
    let boundary = [
        [-2000, -2000],
        [-2000, 2000],
        [2000, 2000],
        [2000, 0],
        [0, 0],
        [0, -2000],
    ];
    let mut vertices = Vec::new();
    for y in [-2000, 2000] {
        vertices.extend(boundary.iter().map(|&[x, z]| [x, y, z]));
    }
    let mut faces = vec![
        MeshFace::new(&[5, 4, 3, 2, 1, 0]).unwrap(),
        MeshFace::new(&[6, 7, 8, 9, 10, 11]).unwrap(),
    ];
    for side in 0..6 {
        let next = (side + 1) % 6;
        faces.push(MeshFace::new(&[side, next, next + 6, side + 6]).unwrap());
    }
    EditableMeshGeometry::from_parts(&vertices, &faces).unwrap()
}

#[test]
fn face_markers_and_small_box_selection_share_real_visible_surface_points() {
    let (app, _, _) = ortho_app();
    let camera = fixture::camera(&app);
    let mut geometries = vec![record().asset_target.editable_geometry().unwrap()];
    let mut warped = geometries[0].vertices().to_vec();
    warped[7][1] += 600;
    let warped = geometries[0].with_vertices(warped).unwrap();
    geometries.extend([warped, concave_prism()]);
    for geometry in geometries {
        let mut record = record();
        record.asset_target = ScenePlacementAssetTarget::EditableMesh {
            geometry,
            color_srgb: [31, 41, 59],
            roughness_milli: 700,
            collision: true,
        };
        record.asset_target.validate().unwrap();
        let mesh = world_mesh(&record).unwrap();
        let mut visible = 0;
        for face in 0..mesh.faces().len() {
            let Some(marker) = mesh.visible_representative(MeshElementKind::Face, face, *camera)
            else {
                continue;
            };
            visible += 1;
            let screen = camera.project(marker).unwrap();
            assert_eq!(
                mesh.nearest_face(camera.ray(screen).unwrap()).unwrap().0,
                face,
                "标记应位于该面真实可见三角内"
            );
            let chosen = (OPERATIONS.input.in_box)(&mesh,
                MeshElementKind::Face,
                *camera,
                screen - Vec2::splat(0.0001),
                screen + Vec2::splat(0.0001),
                &Default::default(),
            ).unwrap();
            assert!(chosen.contains(face), "围住实际标记的小框必须选中同一面");
        }
        assert!(visible > 0);
    }
}

#[test]
fn pressing_the_active_mode_key_or_toolbar_button_keeps_only_two_opposite_edges() {
    let (mut app, _, node) = ortho_app();
    enter_empty(&mut app, node);
    run_mesh_action(&mut app, node, MeshEditAction::Kind(MeshElementKind::Edge));
    let mesh = super::mesh(&app);
    let face = mesh.faces()[0].indices();
    let edge = |i: usize| mesh.edges().iter().position(|ends|
        ends.contains(&(face[i] as usize)) && ends.contains(&(face[i + 1] as usize))).unwrap();
    let opposite: MeshSelection = [edge(0), edge(2)].into_iter().collect();
    app.world_mut().resource_mut::<MeshEditState>().selected = opposite.clone();
    press(&mut app, KeyCode::Digit2);
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(app.world().resource::<MeshEditState>().selected.same_snapshot(&opposite));
    run_mesh_action(&mut app, node, MeshEditAction::Kind(MeshElementKind::Edge));
    assert!(app.world().resource::<MeshEditState>().selected.same_snapshot(&opposite));
}

fn large_sheet() -> ScenePlacementRecord {
    let mut before = record();
    let count = super::super::jobs::IMMEDIATE_VERTICES as u32 + 1;
    let points = (0..=count).flat_map(|i| {
        let x = i as i32 * 10;
        [[x, 0, 0], [x, 100, 0]]
    }).collect();
    let faces = (0..count).map(|i| {
        let a = i * 2;
        MeshFace::new(&[a, a + 2, a + 3, a + 1]).unwrap()
    }).collect();
    before.asset_target = ScenePlacementAssetTarget::EditableMesh {
        geometry: EditableMeshGeometry::from_open_surface(points, faces).unwrap(),
        color_srgb: [160; 3], roughness_milli: 700, collision: false,
    };
    before
}

#[test]
fn uv_select_all_preserves_the_view_and_face_selection_for_immediate_and_queued_edges() {
    check_uv_edges(record(), false);
    check_uv_edges(large_sheet(), true);
}

fn check_uv_edges(record: ScenePlacementRecord, queued: bool) {
    use std::time::{Duration, Instant};
    let (mut app, _, node) = app_with_record(record);
    // 正式 UV 同步每帧都会核对来源，覆盖从发起全选到后台采用之间的画面和边集。
    app.init_resource::<Assets<Image>>().add_systems(PostUpdate, super::super::uv_preview::sync);
    enter_empty(&mut app, node);
    for command in [
        MeshSurfaceAction::Toggle, MeshSurfaceAction::Uv(UvAction::Expand),
        MeshSurfaceAction::Uv(UvAction::Mode(UvMode::Edge)),
    ] {
        run_mesh_action(&mut app, node, MeshEditAction::Surface(command));
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while !app.world().resource::<MeshEditState>().surface.view.ready() {
        assert!(Instant::now() < deadline, "UV 预览未就绪");
        fixture::step(&mut app, node, Vec2::ZERO);
        std::thread::yield_now();
    }
    let mesh = super::mesh(&app);
    let face = MeshSelection::single(0);
    app.world_mut().resource_mut::<MeshEditState>().selected = face.clone();
    press(&mut app, KeyCode::KeyA);
    fixture::step(&mut app, node, Vec2::ZERO);
    let state = app.world().resource::<MeshEditState>();
    assert_eq!(state.pending_selection.is_some(), queued);
    assert!(state.surface.view.ready());
    press(&mut app, KeyCode::KeyG);
    step_until_ready(&mut app, node, Vec2::ZERO);
    let state = app.world().resource::<MeshEditState>();
    // 连续四边面每增加一个面就多三条边，独立核对数量，不能让两个空选区相等也算通过。
    let expected_edges = if queued { 3 * mesh.faces().len() + 1 } else { 12 };
    assert_eq!(state.surface.view.edges.len(), expected_edges);
    assert_eq!(state.surface.view.edges, mesh.all(MeshElementKind::Edge));
    assert_eq!(state.surface.view.mode, UvMode::Move);
    assert!(state.selected.same_snapshot(&face));
    assert!(state.movement.is_none());
}

#[test]
fn shift_click_during_a_dense_pick_keeps_both_points_before_move() {
    let (mut app, _, node) = app_with_record(large_sheet());
    enter_empty(&mut app, node);
    let mesh = super::mesh(&app);
    let camera = fixture::camera(&app);
    let points = [0, mesh.vertices.len() - 1];
    let [first, second] = points.map(|index| {
        let cursor = camera.project(mesh.vertices[index]).unwrap();
        assert_eq!((OPERATIONS.input.pick)(&mesh, MeshElementKind::Vertex, *camera, cursor, None), Some(index));
        cursor
    });
    // 第一笔已派发但输入系统尚未轮询它，后续 Shift 按下与 G 走真实输入顺序。
    app.world_mut().resource_mut::<MeshEditState>().select_at(OPERATIONS.input.pick, &mesh, camera, first, false);
    press(&mut app, KeyCode::ShiftLeft);
    mouse(&mut app, true);
    fixture::step(&mut app, node, second);
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::ShiftLeft);
    mouse(&mut app, false);
    press(&mut app, KeyCode::KeyG);
    fixture::step(&mut app, node, second);
    step_until_ready(&mut app, node, second);
    let state = app.world().resource::<MeshEditState>();
    let movement = state.movement.as_ref().unwrap();
    assert_eq!(movement.gesture.start_cursor, Some(second));
    assert_eq!(movement.gesture.selected_elements, points.into_iter().collect::<MeshSelection>());
    assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
}

/// 占用现有悬停工作槽，只延迟真实选区计算，不代替计算或输入回执。
fn hold_hover_slot(app: &mut App, hold: Arc<std::sync::atomic::AtomicBool>) {
    use super::super::jobs::JobKind;
    use std::{sync::atomic::{AtomicBool, Ordering}, time::{Duration, Instant}};
    let started = Arc::new(AtomicBool::new(false));
    let running = started.clone();
    let deadline = Instant::now() + Duration::from_secs(6);
    let mut state = app.world_mut().resource_mut::<MeshEditState>();
    state.jobs.submit(JobKind::Hover, move |_| {
        running.store(true, Ordering::Release);
        while hold.load(Ordering::Acquire) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        Err("测试占位已结束".into())
    });
    while !started.load(Ordering::Acquire) {
        assert!(Instant::now() < deadline);
        let _ = state.jobs.poll();
        std::thread::yield_now();
    }
}

#[test]
fn repeated_shift_clicks_and_move_match_sequential_picks_in_a_busy_slot() {
    use std::sync::atomic::{AtomicBool, Ordering};

    for (busy, repeat) in [(false, false), (true, false), (false, true), (true, true)] {
        let (mut app, _, node) = app_with_record(large_sheet());
        enter_empty(&mut app, node);
        let mesh = super::mesh(&app);
        let camera = fixture::camera(&app);
        let second = mesh.vertices.len() - 1;
        let third = if repeat { second } else { 1 };
        let cursors = [0, second, third].map(|i| {
            let cursor = camera.project(mesh.vertices[i]).unwrap();
            assert_eq!((OPERATIONS.input.pick)(&mesh, MeshElementKind::Vertex, *camera, cursor, None), Some(i));
            cursor
        });

        // 只占用原悬停槽，三个点击、Shift 和 G 都走真实输入系统。快组每次等待完整选区。
        let hold = Arc::new(AtomicBool::new(busy));
        if busy { hold_hover_slot(&mut app, hold.clone()); }
        for (i, cursor) in cursors.into_iter().enumerate() {
            if i == 1 { press(&mut app, KeyCode::ShiftLeft); }
            for down in [true, false] {
                mouse(&mut app, down);
                fixture::step(&mut app, node, cursor);
            }
            if busy {
                assert!(app.world().resource::<MeshEditState>().pending_selection.is_some());
            } else {
                step_until_ready(&mut app, node, cursor);
            }
        }
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::ShiftLeft);
        press(&mut app, KeyCode::KeyG);
        fixture::step(&mut app, node, cursors[2]);
        hold.store(false, Ordering::Release);
        step_until_ready(&mut app, node, cursors[2]);
        let state = app.world().resource::<MeshEditState>();
        let movement = state.movement.as_ref().expect("G 启动移动");
        let expected = if repeat { vec![0] } else { vec![0, second, third] };
        assert_eq!(movement.gesture.selected_elements, expected.into_iter().collect::<MeshSelection>(), "等待 {busy}，重复 {repeat}");
        assert_eq!(movement.gesture.start_cursor, Some(cursors[2]));
    }
}

fn release_box(big: bool, kind: MeshElementKind, hold: Option<Arc<std::sync::atomic::AtomicBool>>) -> (App, Entity, MeshSelection) {
    let (mut app, _, node) = if big { app_with_record(large_sheet()) } else { app() };
    enter_empty(&mut app, node);
    run_mesh_action(&mut app, node, MeshEditAction::Kind(kind));
    run_mesh_action(&mut app, node, MeshEditAction::Tool(ViewportMode::Move));
    let extent = Vec2::splat(0.42);
    press(&mut app, KeyCode::KeyB);
    fixture::step(&mut app, node, -extent);
    mouse(&mut app, true);
    fixture::step(&mut app, node, -extent);
    fixture::step(&mut app, node, extent);
    if let Some(hold) = hold { hold_hover_slot(&mut app, hold); }
    mouse(&mut app, false);
    fixture::step(&mut app, node, extent);
    let state = app.world().resource::<MeshEditState>();
    assert!(!state.boxing());
    assert_eq!(state.pending_selection.is_some(), big);
    let mesh = super::mesh(&app);
    let expected = (OPERATIONS.input.in_box)(&mesh, kind, *fixture::camera(&app), -extent, extent, &Default::default()).unwrap();
    assert!(expected.len() > 1);
    if !big {
        assert_eq!(state.selected, expected);
        let mask = mesh.selected_vertices(kind, &expected);
        assert_eq!(state.display_origin(&mesh), selection_center(&mesh.vertices, &mask), "松手帧应同时发布选区和手柄");
    }
    (app, node, expected)
}

fn start_loop_selection(ring: bool, hold: Option<Arc<std::sync::atomic::AtomicBool>>) -> (App, Entity, MeshSelection) {
    let (mut app, _, node) = if ring { app() } else { app_with_record(large_sheet()) };
    enter_empty(&mut app, node);
    run_mesh_action(&mut app, node, MeshEditAction::Kind(MeshElementKind::Edge));
    let mesh = super::mesh(&app);
    let edge = if ring { 0 } else { (0..mesh.edges().len()).find(|&i| mesh.edge_faces(i).count() == 1).unwrap() };
    let seeds = MeshSelection::single(edge);
    let expected = (feathrise_editor_mesh::OPERATIONS.brush.select)(&mesh, &seeds, ring, &Default::default()).unwrap();
    assert!(expected.len() > 1);
    app.world_mut().resource_mut::<MeshEditState>().selected = seeds;
    if let Some(hold) = hold { hold_hover_slot(&mut app, hold); }
    request(&mut app, MeshEditAction::SelectLoop { ring });
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(app.world().resource::<MeshEditState>().pending_selection.is_some());
    (app, node, expected)
}

fn assert_next_transform((mut app, node, expected): (App, Entity, MeshSelection), key: KeyCode, tool: MeshEditTool) {
    use std::time::{Duration, Instant};
    let start = Vec2::new(-0.125, 0.125);
    let mesh = super::mesh(&app);
    press(&mut app, key);
    fixture::step(&mut app, node, start);
    let deadline = Instant::now() + Duration::from_secs(5);
    // 只等选区交接，不能额外垫一帧，让普通拾取修复本该在发布时就绪的支点。
    while app.world().resource::<MeshEditState>().selected != expected {
        assert!(app.world().resource::<MeshEditState>().pending_selection.is_some());
        assert!(Instant::now() < deadline, "{}", app.world().resource::<SceneEditorState>().status);
        fixture::step(&mut app, node, Vec2::splat(0.1));
        std::thread::yield_now();
    }
    let state = app.world().resource::<MeshEditState>();
    let movement = state.movement.as_ref().expect("后续变换必须在选区发布时启动");
    let vertices = mesh.selected_vertices(state.kind, &expected);
    assert_eq!(movement.gesture.tool, tool);
    assert_eq!(movement.gesture.start_cursor, Some(start));
    assert_eq!(movement.gesture.selected_elements, expected);
    assert_eq!(movement.gesture.selected_vertices, vertices);
    assert_eq!(Some(movement.gesture.origin), selection_center(&mesh.vertices, &vertices));
    assert_eq!(state.cached_origin(&mesh), Some(movement.gesture.origin));
    assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
}

#[test]
fn box_and_loop_publish_the_pivot_before_the_next_transform() {
    for (key, tool) in [(KeyCode::KeyG, MeshEditTool::Move), (KeyCode::KeyR, MeshEditTool::Rotate),
        (KeyCode::KeyS, MeshEditTool::Scale)] {
        for big in [false, true] {
            let kind = if key == KeyCode::KeyS { MeshElementKind::Edge } else { MeshElementKind::Vertex };
            assert_next_transform(release_box(big, kind, None), key, tool);
        }
        for ring in [false, true] {
            assert_next_transform(start_loop_selection(ring, None), key, tool);
        }
    }
}

#[test]
fn shift_after_box_or_loop_extends_the_new_selection_before_move() {
    use std::sync::atomic::{AtomicBool, Ordering};
    for boxed in [false, true] {
        let hold = Arc::new(AtomicBool::new(true));
        let (mut app, node, mut expected) = if boxed {
            release_box(true, MeshElementKind::Edge, Some(hold.clone()))
        } else {
            start_loop_selection(true, Some(hold.clone()))
        };
        let mesh = super::mesh(&app);
        let camera = fixture::camera(&app);
        let (cursor, hit) = mesh.edges().iter().find_map(|&[a, b]| {
            let cursor = camera.project((mesh.vertices[a] + mesh.vertices[b]) * 0.5)?;
            let hit = (OPERATIONS.input.pick)(&mesh, MeshElementKind::Edge, *camera, cursor, None)?;
            Some((cursor, hit))
        }).unwrap();
        // 松手捕获结束后，真实 Shift 点击要接在前一个未完成的结果上。
        fixture::step(&mut app, node, cursor);
        press(&mut app, KeyCode::ShiftLeft);
        for down in [true, false] {
            mouse(&mut app, down);
            fixture::step(&mut app, node, cursor);
        }
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::ShiftLeft);
        press(&mut app, KeyCode::KeyG);
        fixture::step(&mut app, node, cursor);
        hold.store(false, Ordering::Release);
        step_until_ready(&mut app, node, cursor);
        expected.pick(Some(hit), true);
        let state = app.world().resource::<MeshEditState>();
        let movement = state.movement.as_ref().expect("Shift 后应启动移动");
        assert_eq!(movement.gesture.selected_elements, expected, "框选 {boxed}");
        assert_eq!(movement.gesture.selected_vertices, mesh.selected_vertices(MeshElementKind::Edge, &expected));
    }
}

#[test]
fn cancelled_or_reframed_selection_never_moves_the_previous_elements() {
    for camera_change in [false, true] {
        let (mut app, node, _) = release_box(true, MeshElementKind::Vertex, None);
        let original = app.world().resource::<MeshEditState>().selected.clone();
        if camera_change {
            let mut editor = app.world_mut().resource_mut::<SceneEditorState>();
            editor.orthographic = !editor.orthographic;
            press(&mut app, KeyCode::KeyG);
        } else {
            press(&mut app, KeyCode::Escape);
        }
        step_until_ready(&mut app, node, Vec2::splat(0.1));
        let state = app.world().resource::<MeshEditState>();
        assert!(state.selected.same_snapshot(&original));
        assert!(state.pending_selection.is_none() && state.movement.is_none());
        assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
    }
}

#[test]
fn queued_loop_keeps_axis_and_confirmation_or_cancels_the_whole_command() {
    use std::{sync::atomic::{AtomicBool, Ordering}, time::{Duration, Instant}};
    for finish in [Some(KeyCode::Escape), None, Some(KeyCode::Enter)] {
        let hold = Arc::new(AtomicBool::new(true));
        let (mut app, node, expected) = start_loop_selection(true, Some(hold.clone()));
        let before = super::mesh(&app);
        let seeds = app.world().resource::<MeshEditState>().selected.clone();
        let end = Vec2::new(0.025, 0.);
        for key in [KeyCode::KeyG, KeyCode::KeyX] {
            press(&mut app, key);
            fixture::step(&mut app, node, Vec2::ZERO);
        }
        let state = app.world().resource::<MeshEditState>();
        let pending = state.pending_selection.as_ref().unwrap().transform.unwrap();
        assert_eq!(pending.constraint, MoveConstraint::X);
        if let Some(key) = finish { press(&mut app, key); } else {
            let mut editor = app.world_mut().resource_mut::<SceneEditorState>();
            editor.orthographic = !editor.orthographic;
        }
        fixture::step(&mut app, node, end);
        hold.store(false, Ordering::Release);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            fixture::step(&mut app, node, Vec2::splat(-0.1));
            if app.world().resource::<MeshEditState>().input_ready() { break; }
            assert!(Instant::now() < deadline, "{}", app.world().resource::<SceneEditorState>().status);
            std::thread::yield_now();
        }
        let state = app.world().resource::<MeshEditState>();
        let history = app.world().resource::<EditorAuthoringSession>().undo.len();
        if finish == Some(KeyCode::Enter) {
            assert_eq!(history, 1);
            assert_eq!(state.selected, expected);
            let delta = super::mesh(&app).vertices[0] - before.vertices[0];
            assert!(delta.x.abs() > 0.001 && delta.y.abs() < 0.001 && delta.z.abs() < 0.001);
        } else {
            assert_eq!(history, 0);
            assert!(state.selected.same_snapshot(&seeds));
        }
    }
}

#[test]
fn locating_vertex_issues_from_face_scale_restores_the_move_tool_and_pivot() {
    use super::super::MeshIssue;
    use feathrise_editor_animation_model::data::MeshEditingData;
    for big in [false, true] {
        let (mut app, _, node) = if big { app_with_record(large_sheet()) } else { app() };
        enter_empty(&mut app, node);
        run_mesh_action(&mut app, node, MeshEditAction::Kind(MeshElementKind::Face));
        run_mesh_action(&mut app, node, MeshEditAction::Tool(ViewportMode::Scale));
        // 夹具只标记来源法线缺失，检查、选择映射和工具切换全部经过生产入口。
        {
            let mut state = app.world_mut().resource_mut::<MeshEditState>();
            let Some(EditTarget::Native(target)) = state.target.as_mut() else { panic!("应已加载内置网格"); };
            let source = Arc::make_mut(target.source.as_mut().unwrap());
            let bad_normals = (0..source.primitives[0].0.len()).map(|i| (0, i)).collect();
            source.editing = Arc::new(MeshEditingData { bad_normals, ..default() });
        }
        run_mesh_action(&mut app, node, MeshEditAction::Inspect);
        let state = app.world().resource::<MeshEditState>();
        assert_eq!(state.tool, ViewportMode::Scale);
        let count = state.issue_count(MeshIssue::Normals);
        assert!(count > 0);
        request(&mut app, MeshEditAction::SelectIssue(MeshIssue::Normals));
        fixture::step(&mut app, node, Vec2::ZERO);
        let state = app.world().resource::<MeshEditState>();
        assert_eq!(state.pending_selection.is_some(), big);
        if big {
            assert_eq!((state.kind, state.tool), (MeshElementKind::Face, ViewportMode::Scale));
            step_until_ready(&mut app, node, Vec2::ZERO);
        }
        let state = app.world().resource::<MeshEditState>();
        assert_eq!(state.kind, MeshElementKind::Vertex);
        assert_eq!(state.tool, ViewportMode::Move);
        assert_eq!(state.selected_count(), count);
        assert!(state.transform_handles().shows(ViewportMode::Move));
        assert!(state.display_origin(&super::mesh(&app)).is_some());
        assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
    }
}

#[test]
fn select_all_followed_by_move_uses_the_new_pivot_and_original_pointer() {
    let (mut app, _, node) = app_with_record(large_sheet());
    enter_empty(&mut app, node);
    run_mesh_action(&mut app, node, MeshEditAction::Kind(MeshElementKind::Face));
    let mesh = super::mesh(&app);
    app.world_mut().resource_mut::<MeshEditState>().selected = MeshSelection::single(0);
    press(&mut app, KeyCode::KeyA);
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(app.world().resource::<MeshEditState>().pending_selection.is_some());
    let start = Vec2::new(-0.125, 0.125);
    press(&mut app, KeyCode::KeyG);
    fixture::step(&mut app, node, start);
    step_until_ready(&mut app, node, Vec2::new(0.1, 0.1));
    let state = app.world().resource::<MeshEditState>();
    let movement = state.movement.as_ref().unwrap();
    assert_eq!(movement.gesture.start_cursor, Some(start));
    assert_eq!(movement.gesture.selected_elements, mesh.all(MeshElementKind::Face));
    assert_eq!(movement.gesture.selected_vertices, mesh.all(MeshElementKind::Vertex));
    assert_eq!(Some(movement.gesture.origin), selection_center(&mesh.vertices, &movement.gesture.selected_vertices));
    assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());

    // 全选超过即时计算预算，重读完成时必须已带有去重后的支点，无需再排一次选区任务。
    let landing = selection_center(&preview_mesh(&app).vertices, &movement.gesture.selected_vertices).unwrap();
    request(&mut app, MeshEditAction::Confirm);
    step_until_ready(&mut app, node, Vec2::new(0.1, 0.1));
    let state = app.world().resource::<MeshEditState>();
    assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 1);
    assert_eq!(state.selected, mesh.all(MeshElementKind::Face));
    assert!(state.cached_origin(&mesh).is_none());
    assert!(state.cached_origin(&super::mesh(&app)).is_some_and(|p| p.abs_diff_eq(landing, 0.001)));
}

#[test]
fn loop_cut_previews_and_commits_only_the_new_ring_without_reusing_the_seed_index() {
    let (mut app, _, node) = ortho_app();
    enter(&mut app, node);
    request(&mut app, MeshEditAction::Kind(MeshElementKind::Edge));
    fixture::step(&mut app, node, Vec2::ZERO);
    let original = super::mesh(&app);
    app.world_mut().resource_mut::<MeshEditState>().selected = MeshSelection::single(0);
    request(&mut app, MeshEditAction::LoopCut);
    fixture::step(&mut app, node, Vec2::ZERO);
    step_until_ready(&mut app, node, Vec2::ZERO);
    let state = app.world().resource::<MeshEditState>();
    assert!(state.movement.as_ref().unwrap().gesture.valid);
    let mesh = preview_mesh(&app);
    assert_eq!(mesh.faces().len(), 10);
    let ring: MeshSelection = mesh.edges().iter().enumerate()
        .filter(|(_, edge)| edge.iter().all(|&v| !original.vertices.contains(&mesh.vertices[v])))
        .map(|(index, _)| index).collect();
    assert_eq!(ring.len(), 4);
    assert_eq!(state.display_selection(), (MeshElementKind::Edge, &ring));
    assert_eq!(state.selected_count(), ring.len());
    assert_eq!(
        (state.kind, state.selected.clone()),
        (MeshElementKind::Edge, 1.into()),
        "预览绘制不能提前改写作者选择"
    );
    assert!(
        app.world()
            .resource::<EditorAuthoringSession>()
            .undo
            .is_empty()
    );
    run_mesh_action(&mut app, node, MeshEditAction::Confirm);
    let state = app.world().resource::<MeshEditState>();
    assert_eq!((state.kind, &state.selected), (MeshElementKind::Edge, &ring));
    assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 1);
}

#[test]
fn toolbar_subdivide_previews_immediately_and_confirms_without_entering_viewport() {
    let (mut app, _, node) = ortho_app();
    enter(&mut app, node);
    request(&mut app, MeshEditAction::Kind(MeshElementKind::Face));
    fixture::step(&mut app, node, Vec2::ZERO);
    let before = current(&app).clone();
    app.world_mut()
        .entity_mut(node)
        .get_mut::<RelativeCursorPosition>()
        .unwrap()
        .cursor_over = false;
    request(&mut app, MeshEditAction::Subdivide);
    step_until_ready(&mut app, node, Vec2::ZERO);
    let state = app.world().resource::<MeshEditState>();
    assert!(state.movement.as_ref().unwrap().gesture.valid, "无参数细分无需进入视口就应生成可确认候选");
    let candidate = preview_mesh(&app);
    assert_eq!(candidate.faces().len(), 24);
    assert_eq!(current(&app), &before);
    assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
    run_mesh_action(&mut app, node, MeshEditAction::Confirm);
    assert_committed(&app, &before, &candidate);
}

#[test]
fn repaired_neighbor_keeps_the_new_edge_point_pickable_and_movable_along_its_edge() {
    let (mut app, _, node) = ortho_app();
    enter(&mut app, node);
    let mesh = super::mesh(&app);
    let camera = fixture::camera(&app);
    let (edge_index, start, end) = mesh.edges().iter().enumerate().find_map(|(index, &[a, b])| {
        let [start, end] = [mesh.vertices[a], mesh.vertices[b]];
        let midpoint = start.lerp(end, 0.5);
        (mesh.visible(*camera, midpoint) && camera.project(midpoint).is_some()).then_some((index, start, end))
    }).expect("斜视夹具需要一条可见外边");
    let cursor = camera.project(start.lerp(end, 0.5)).unwrap();
    request(&mut app, MeshEditAction::Kind(MeshElementKind::Edge));
    fixture::step(&mut app, node, cursor);
    app.world_mut().resource_mut::<MeshEditState>().selected = MeshSelection::single(edge_index);
    request(&mut app, MeshEditAction::Subdivide);
    step_until_ready(&mut app, node, cursor);
    request(&mut app, MeshEditAction::Confirm);
    step_until_ready(&mut app, node, cursor);
    let cut_mesh = super::mesh(&app);
    let midpoint = cut_mesh.vertices.iter().position(|v| v.distance(start.lerp(end, 0.5)) < 1e-5).unwrap();
    let state = app.world().resource::<MeshEditState>();
    assert_eq!(cut_mesh.faces().len(), 6);
    assert_eq!(state.kind, MeshElementKind::Edge);
    assert_eq!(state.selected.len(), 2);
    assert!(state.selected.iter().all(|i| cut_mesh.edges()[i].contains(&midpoint)),
        "确认后保留边模式，并选中经过新中点的两段");

    request(&mut app, MeshEditAction::Kind(MeshElementKind::Vertex));
    fixture::step(&mut app, node, cursor);
    mouse(&mut app, true);
    fixture::step(&mut app, node, cursor);
    assert_eq!(app.world().resource::<MeshEditState>().selected, MeshSelection::single(midpoint),
        "真实视口拾取需要选中新增共享点，而非原来被拆成两段的边");
    mouse(&mut app, false);
    fixture::step(&mut app, node, cursor);

    let target = start.lerp(end, 0.625);
    let target_cursor = camera.project(target).unwrap();
    let axis = (end - start).abs();
    let key = if axis.x > 0.0 { KeyCode::KeyX } else if axis.y > 0.0 { KeyCode::KeyY } else { KeyCode::KeyZ };
    press(&mut app, KeyCode::KeyG);
    fixture::step(&mut app, node, cursor);
    press(&mut app, key);
    step_until_ready(&mut app, node, target_cursor);
    let movement = app.world().resource::<MeshEditState>().movement.as_ref().unwrap();
    assert!(movement.gesture.valid, "沿边移动新增点必须仍得到有效闭壳");
    request(&mut app, MeshEditAction::Confirm);
    step_until_ready(&mut app, node, target_cursor);
    let mesh = super::mesh(&app);
    assert_eq!((mesh.vertices.len(), mesh.edges().len(), mesh.faces().len()), (9, 13, 6));
    assert!(mesh.vertices[midpoint].distance(target) < 0.001);
    assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 2);
}

#[test]
fn extrusion_new_element_selection_move_and_box_continue_one_authoring_session() {
    let mut before = record();
    let metadata = std::sync::Arc::make_mut(&mut before.editor);
    metadata.name = "连续建模灰模".into();
    metadata.group = "建筑草模".into();
    before.asset_target = ScenePlacementAssetTarget::Cuboid {
        size_mm: [2000; 3],
        color_srgb: [23, 47, 89],
        roughness_milli: 421,
        collision: false,
    };
    let (mut app, root, node) = app_with_record(before.clone());
    app.world_mut().resource_mut::<SceneEditorState>().orthographic = true;
    let revision = app.world().resource::<EditorAuthoringSession>().revision;
    enter(&mut app, node);
    request(&mut app, MeshEditAction::Kind(MeshElementKind::Face));
    fixture::step(&mut app, node, Vec2::ZERO);
    let initial = super::mesh(&app);
    let camera = fixture::camera(&app);
    let right = initial.faces().iter().enumerate().max_by(|(a, _), (b, _)|
        initial.center(MeshElementKind::Face, *a).x.total_cmp(&initial.center(MeshElementKind::Face, *b).x)
    ).unwrap().0;
    app.world_mut().resource_mut::<MeshEditState>().selected = MeshSelection::single(right);
    let cap_center = initial.center(MeshElementKind::Face, right);
    let start = camera.project(cap_center).unwrap();
    let end = camera.project(cap_center + Vec3::X * 0.4).unwrap();
    press(&mut app, KeyCode::KeyE);
    fixture::step(&mut app, node, start);
    step_until_ready(&mut app, node, end);
    assert_eq!(current(&app), &before);
    let candidate = preview_mesh(&app);
    request(&mut app, MeshEditAction::Confirm);
    step_until_ready(&mut app, node, end);
    assert_committed(&app, &before, &candidate);
    let extruded = current(&app).clone();
    let mesh = super::mesh(&app);
    let cap = app.world().resource::<MeshEditState>().selected.clone();
    assert_eq!(cap.len(), 1);
    assert_eq!(
        (mesh.vertices.len(), mesh.edges().len(), mesh.faces().len()),
        (12, 20, 10)
    );

    // 顶帽依据实际编辑面和面角恢复。图元重排后不能假定面序或新增点编号。
    request(&mut app, MeshEditAction::Kind(MeshElementKind::Vertex));
    step_until_ready(&mut app, node, end);
    let cap_mask = mesh.selected_vertices(MeshElementKind::Face, &cap);
    assert_eq!(cap_mask.len(), 4);
    assert!(cap_mask.iter().all(|v| mesh.vertices[v].x > cap_center.x));
    assert_eq!(
        app.world().resource::<MeshEditState>().selected,
        cap_mask
    );
    request(&mut app, MeshEditAction::Kind(MeshElementKind::Edge));
    step_until_ready(&mut app, node, end);
    let edges = &app.world().resource::<MeshEditState>().selected;
    assert_eq!(edges.len(), 4);
    assert!(edges.iter().all(|i| mesh.edges()[i].iter().all(|&v| cap_mask.contains(v))));
    assert_eq!(
        mesh.selected_vertices(MeshElementKind::Edge, edges),
        cap_mask
    );
    request(&mut app, MeshEditAction::Kind(MeshElementKind::Face));
    step_until_ready(&mut app, node, end);
    assert_eq!(app.world().resource::<MeshEditState>().selected, cap);
    request(&mut app, MeshEditAction::Kind(MeshElementKind::Vertex));
    step_until_ready(&mut app, node, end);

    let origin = selection_center(&mesh.vertices, &cap_mask).unwrap();
    let start = camera.project(origin).unwrap();
    let end = camera.project(origin + Vec3::X * 0.25).unwrap();
    press(&mut app, KeyCode::KeyG);
    fixture::step(&mut app, node, start);
    press(&mut app, KeyCode::KeyX);
    step_until_ready(&mut app, node, end);
    assert!(app.world().resource::<MeshEditState>().movement.as_ref().unwrap().gesture.valid);
    let candidate = preview_mesh(&app);
    assert_eq!(current(&app), &extruded);
    assert_eq!(
        app.world().resource::<EditorAuthoringSession>().undo.len(),
        1
    );
    for (index, point) in candidate.vertices.iter().enumerate() {
        let expected = mesh.vertices[index]
            + if cap_mask.contains(index) {
                Vec3::X * 0.25
            } else {
                Vec3::ZERO
            };
        assert!(point.distance(expected) < 0.001);
    }
    request(&mut app, MeshEditAction::Confirm);
    step_until_ready(&mut app, node, end);
    let moved = current(&app).clone();
    let mesh = super::mesh(&app);
    assert_eq!(mesh.vertices, candidate.vertices);
    assert_eq!(mesh.faces(), candidate.faces());
    let projected = mesh
        .vertices
        .iter()
        .map(|&point| camera.project(point).unwrap())
        .collect::<Vec<_>>();
    let start = projected
        .iter()
        .copied()
        .fold(Vec2::splat(f32::INFINITY), Vec2::min)
        - Vec2::splat(0.01);
    let end = projected
        .iter()
        .copied()
        .fold(Vec2::splat(f32::NEG_INFINITY), Vec2::max)
        + Vec2::splat(0.01);
    press(&mut app, KeyCode::KeyB);
    fixture::step(&mut app, node, start);
    mouse(&mut app, true);
    fixture::step(&mut app, node, start);
    fixture::step(&mut app, node, end);
    mouse(&mut app, false);
    step_until_ready(&mut app, node, end);
    let expected: MeshSelection = mesh.vertices.iter().enumerate()
        .filter_map(|(index, &point)| mesh.visible(*camera, point).then_some(index)).collect();
    let state = app.world().resource::<MeshEditState>();
    assert!(state.active() && !state.moving());
    assert_eq!(state.selected, expected);
    assert!(expected.iter().any(|v| cap_mask.contains(v)), "连续框选必须包含新建并可见的共享点");
    assert_eq!(current(&app), &moved);
    let session = app.world().resource::<EditorAuthoringSession>();
    assert_eq!(session.revision, revision + 2);
    assert_eq!(session.undo.len(), 2, "只有挤出和移动各贡献一条完整历史");
    let EditorCommand::SourceGlbsChanged { after: first, .. } = &session.undo[0] else {
        panic!("挤出应写入主场景 GLB");
    };
    let EditorCommand::SourceGlbsChanged { before: previous, after, .. } = &session.undo[1] else {
        panic!("移动应写入同一主场景 GLB");
    };
    // 首笔修改已由 assert_committed 校验摆放转换。后续点移动只换几何版本，不应再次转换摆放或替换材质。
    assert!(previous.same_working_copy(first));
    assert!(!after.same_working_copy(previous));
    assert!(after.same_working_copy(&session.draft.as_ref().unwrap().source_glb_edits));
    assert!(after.surface_change_since(previous).is_none());
    assert_eq!(moved, extruded);
    assert_eq!((&moved.id, &moved.editor), (&before.id, &before.editor));
    assert!(!moved.asset_target.is_builtin_mesh());
    assert!(!moved.asset_target.has_gltf_collision());
    let decoded: ScenePlacementRecord =
        serde_json::from_str(&serde_json::to_string(&moved).unwrap()).unwrap();
    assert_eq!(decoded, moved);
    decoded.asset_target.validate().unwrap();
    // 首次写入文档后，正式根保留原始配方。后续手势必须指向当前作者预览拥有的实例。
    let EditTarget::Native(active) = state.target.as_ref().unwrap() else {
        panic!("保存到主场景文档后应继续以图元编辑");
    };
    assert_ne!(active.root, root);
    assert_eq!(session.placement_previews.get(&moved.id), Some(&active.root));
    let instance = app.world().get::<feathrise_scene::ScenePlacementInstance>(active.root).unwrap();
    assert!(instance.is_active());
    assert_eq!(instance.id(), moved.id);
    assert_eq!(instance.asset_target(), moved.asset_target);
}
