//! 实际元素输入系统的工具切换、手柄拖动与旋转事务；始终复用正式投影和几何配方。

use super::*;
use crate::authoring::mesh_edit::selection::MeshSelection;
use feathrise_editor_animation_model::gizmo::{move_arrows, rotation_rings};
use crate::viewport::{modes::ViewportMode, placement_move::{MoveAxis, MoveHandle}};
use bevy::ui::RelativeCursorPosition;

fn orthographic_app() -> (App, Entity, Entity) {
    let (mut app, root, node) = app();
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .orthographic = true;
    (app, root, node)
}

fn choose_tool(app: &mut App, node: Entity, tool: ViewportMode) {
    request(app, MeshEditAction::Tool(tool));
    fixture::step(app, node, Vec2::ZERO);
    fixture::step(app, node, Vec2::ZERO); // 工具按钮完成点击后经过完整静默帧，才允许抓取手柄。
}

fn mouse(app: &mut App, pressed: bool) {
    let mut input = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
    if pressed {
        input.press(MouseButton::Left);
    } else {
        input.release(MouseButton::Left);
    }
}

// 顶点编号由 GLB 的面角排列决定。拖动测试选中同一几何位置的右上前角。
pub(super) fn select_corner(app: &mut App) -> usize {
    let points = &mesh(app).vertices;
    let max = points.iter().copied().reduce(Vec3::max).unwrap();
    let corner = points.iter().position(|point| *point == max).unwrap();
    app.world_mut().resource_mut::<MeshEditState>().selected = MeshSelection::single(corner);
    corner
}

fn select_top(app: &mut App) -> MeshSelection {
    let center = current(app).translation[1];
    let mask: MeshSelection = mesh(app).vertices.iter().enumerate()
        .filter_map(|(i,p)| (p.y > center).then_some(i)).collect();
    assert_eq!(mask.len(), 4);
    app.world_mut().resource_mut::<MeshEditState>().selected = mask.clone();
    mask
}

fn x_handle(app: &App, origin: Vec3) -> (Vec2, Vec3) {
    let camera = fixture::camera(app);
    let arrow = move_arrows(*camera, origin)
        .into_iter()
        .flatten()
        .find(|arrow| arrow.constraint == MoveConstraint::X)
        .expect("正面视角应提供真实 X 箭头");
    (
        arrow.screen[0].lerp(arrow.screen[1], 0.60) / (camera.size * camera.inverse_scale),
        arrow.world[0].lerp(arrow.world[1], 0.60),
    )
}

fn z_ring_points(app: &App, origin: Vec3) -> (Vec2, Vec2) {
    let camera = fixture::camera(app);
    let ring = rotation_rings(*camera, origin)
        .into_iter()
        .flatten()
        .find(|ring| ring.constraint == MoveConstraint::Z)
        .expect("正面视角应提供真实 Z 旋转圆环");
    let logical = camera.size * camera.inverse_scale;
    // 相邻两段只转5.625度，足以改变顶点。
    (ring.screen[8] / logical, ring.screen[9] / logical)
}

#[test]
fn tool_choice_preserves_vertex_mode_selection_and_author_record_without_starting_gesture() {
    let (mut app, _, node) = orthographic_app();
    enter(&mut app, node);
    let before = current(&app).clone();
    let revision = app.world().resource::<EditorAuthoringSession>().revision;
    app.world_mut().resource_mut::<MeshEditState>().selected = (0b00001100).into();
    for tool in [
        ViewportMode::Move,
        ViewportMode::Rotate,
        ViewportMode::Transform,
        ViewportMode::Select,
    ] {
        choose_tool(&mut app, node, tool);
        let state = app.world().resource::<MeshEditState>();
        assert!(state.active());
        assert!(!state.moving());
        assert_eq!(state.kind, MeshElementKind::Vertex);
        assert_eq!(state.tool, tool);
        assert_eq!(state.selected, 0b00001100);
        assert_eq!(current(&app), &before);
    }
    app.world_mut().resource_mut::<MeshEditState>().selected = (0).into();
    request(&mut app, MeshEditAction::Move);
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(!app.world().resource::<MeshEditState>().moving());
    assert_eq!(current(&app), &before);
    let session = app.world().resource::<EditorAuthoringSession>();
    assert_eq!(session.revision, revision);
    assert!(session.undo.is_empty());
    assert!(!app.world().resource::<SceneEditorState>().dirty);
}

// 夹具只含一个立方体。沿实际图元的父链读取可见性和世界坐标，独立于工具的线框缓存。
fn assert_visible_body(app: &mut App, expected: &[Vec3], kind: MeshElementKind) {
    let world = app.world_mut();
    let mut query = world.query::<(Entity, &Mesh3d)>();
    let meshes = world.resource::<Assets<Mesh>>();
    let mut visible = Vec::new();
    for (entity, handle) in query.iter(world) {
        let mut pose = GlobalTransform::IDENTITY;
        let mut visibility = Visibility::Inherited;
        let mut cursor = Some(entity);
        while let Some(e) = cursor {
            if visibility == Visibility::Inherited {
                visibility = world.get::<Visibility>(e).copied().unwrap_or_default();
            }
            if let Some(transform) = world.get::<Transform>(e) {
                pose = GlobalTransform::from(*transform) * pose;
            }
            cursor = world.get::<ChildOf>(e).map(ChildOf::parent);
        }
        if visibility == Visibility::Hidden { continue; }
        let mesh = meshes.get(&handle.0).expect("可见图元必须有实际网格");
        let positions = mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap().as_float3().unwrap();
        let actual: Vec<_> = positions.iter().map(|p| pose.transform_point(Vec3::from_array(*p))).collect();
        // GLB 三角面可以拆角，但不能夹杂旧位置或缺少新位置。
        let covered = |a: &[Vec3], b: &[Vec3]| a.iter().all(|p| b.iter().any(|q| p.abs_diff_eq(*q, 0.001)));
        assert!(covered(&actual, expected) && covered(expected, &actual),
            "{kind:?} 模型本体闪回 {entity:?}，{}，预期 {expected:?}，实际 {actual:?}", world.resource::<SceneEditorState>().status);
        visible.push(entity);
    }
    assert_eq!(visible.len(), 1, "{kind:?} 模型本体断帧或重叠 {visible:?}，{}", world.resource::<SceneEditorState>().status);
}

#[test]
fn combined_transform_uses_the_object_xy_plane_for_vertices_edges_and_faces() {
    for (kind, index) in [(MeshElementKind::Vertex, 7), (MeshElementKind::Edge, 3), (MeshElementKind::Face, 3)] {
        let (mut app, root, mut node) = orthographic_app();
        app.world_mut().entity_mut(root).insert(crate::components::EditorPlacedAsset);
        // 分别覆盖新建预览和同一场景从磁盘重新打开两次。每次都检查首次转换及紧接着的第二笔。
        for opening in 0..3 {
            if opening > 0 {
                (app, _, node) = document_fixture::reopen_builtin(app);
                app.world_mut().resource_mut::<SceneEditorState>().orthographic = true;
            }
            enter_empty(&mut app, node);
            check_combined_transform(&mut app, node, kind, index, true);
            check_combined_transform(&mut app, node, kind, index, false);
        }
    }
}

fn check_combined_transform(app: &mut App, node: Entity, kind: MeshElementKind, index: usize, first: bool) {
    request(app, MeshEditAction::Kind(kind));
    fixture::step(app, node, Vec2::ZERO);
    app.world_mut().resource_mut::<MeshEditState>().selected = MeshSelection::single(index);
    choose_tool(app, node, ViewportMode::Transform);

    let before = current(app).clone();
    let vertices = &mesh(app).vertices;
    let mask = mesh(app).selected_vertices(kind, &MeshSelection::single(index));
    let origin = selection_center(vertices, &mask).unwrap();
    let camera = fixture::camera(app);
    let length = camera.handle_length(origin).unwrap();
    let grab = origin + Vec3::new(0.36, 0.36, 0.0) * length;
    let start = camera.project(grab).unwrap();
    let delta = Vec3::new(0.10, 0.08, 0.0);
    let end = camera.project(grab + delta).unwrap();
    fixture::step(app, node, start);
    assert_eq!(camera.pick_mesh_move(origin, start, false), Some(MoveHandle::XyPlane));
    assert_eq!(app.world().resource::<MeshEditState>().handle_hover, Some(MoveHandle::XyPlane));

    mouse(app, true);
    fixture::step(app, node, start);
    step_until_ready(app, node, end);
    assert_eq!(current(app), &before);
    let preview = preview_mesh(app);
    let landing = selection_center(&preview.vertices, &mask).unwrap();
    // 首次拖动可见时就核对绘制入口实际采用的线框和三轴，松手及历史接管继续逐帧核对。
    let mut display = bevy::ecs::system::SystemState::<crate::ui::mesh_display::MeshDisplay>::new(app.world_mut());
    let mut assert_frame = |app: &mut App| {
        assert_visible_body(app, &preview.vertices, kind);
        let state = app.world().resource::<MeshEditState>();
        let displayed = state.display_mesh().filter(|_| !display.get(app.world()).unwrap().rejects_overlay(state))
            .expect("拖动到新网格接手之间仍要保留线框");
        assert_eq!(state.display_selection(), (kind, &MeshSelection::single(index)));
        let handle = state.display_origin(displayed);
        assert!(handle.is_some_and(|point| point.abs_diff_eq(landing, 0.001)),
            "{kind:?} 手柄丢失或偏移，预期 {landing:?}，实际 {handle:?}，已就绪 {}", state.input_ready());
        assert_eq!(displayed.vertices.len(), preview.vertices.len());
        for (point, expected) in displayed.vertices.iter().zip(&preview.vertices) {
            assert!(point.abs_diff_eq(*expected, 0.001), "{kind:?} 线框闪回 {point:?}，应在 {expected:?}");
        }
        if state.input_ready() {
            assert_eq!(state.cached_origin(displayed), handle, "工作网格应当自带可操作的支点");
        }
    };
    assert_frame(app);
    mouse(app, false);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut awaiting_history = false;
    loop {
        fixture::step(app, node, end);
        assert_frame(app);
        let state = app.world().resource::<MeshEditState>();
        if state.committing() {
            awaiting_history = true;
            assert_eq!(&state.world_mesh.as_ref().unwrap().vertices, vertices, "提交前工作网格必须保持原件");
        }
        if state.input_ready() {
            assert!(awaiting_history && state.confirmed_overlay.is_none());
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{kind:?} {}", app.world().resource::<SceneEditorState>().status);
        std::thread::yield_now();
    }
    if first { assert_committed(app, &before, &preview); }
    fixture::step(app, node, end);
    assert_frame(app);
    for (i, (old, new)) in vertices.iter().zip(&mesh(app).vertices).enumerate() {
        let expected = *old + if mask.contains(i) { delta } else { Vec3::ZERO };
        assert!(new.abs_diff_eq(expected, 0.001), "{kind:?} {i} {new:?} != {expected:?}");
    }
    assert_eq!(app.world().resource::<MeshEditState>().tool, ViewportMode::Transform);
    assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), if first { 1 } else { 2 });
}

#[test]
fn rebound_idle_history_keys_preserve_element_selection_and_global_dispatch_edge() {
    for (action, key) in [
        (feathrise_editor_core::EditorShortcutAction::Undo, KeyCode::KeyR),
        (feathrise_editor_core::EditorShortcutAction::Redo, KeyCode::KeyG),
    ] {
        let (mut app, _, node) = orthographic_app();
        {
            let mut settings = app.world_mut().resource_mut::<feathrise_editor_core::EditorSettings>();
            // R 默认属于对象缩放；先正常解绑，确保使用设置系统实际接受的合法重绑。
            settings
                .editor_keybindings
                .assign(feathrise_editor_core::EditorShortcutAction::ScaleSelected, None)
                .unwrap();
            settings
                .editor_keybindings
                .assign(action, Some(feathrise_editor_core::EditorKeyBinding::plain(key)))
                .unwrap();
        }
        enter(&mut app, node);
        app.world_mut().resource_mut::<MeshEditState>().selected = (0b00001100).into();
        let before = current(&app).clone();
        let revision = app.world().resource::<EditorAuthoringSession>().revision;
        press(&mut app, key);
        app.update(); // 保留边沿，检查同帧原历史分派仍能接收它。
        let state = app.world().resource::<MeshEditState>();
        assert!(state.active());
        assert!(!state.moving());
        assert_eq!(state.kind, MeshElementKind::Vertex);
        assert_eq!(state.tool, ViewportMode::Select);
        assert_eq!(state.selected, 0b00001100);
        assert!(
            app.world()
                .resource::<ButtonInput<KeyCode>>()
                .just_pressed(key)
        );
        assert_eq!(current(&app), &before);
        let session = app.world().resource::<EditorAuthoringSession>();
        assert_eq!(session.revision, revision);
        assert!(session.undo.is_empty());
        assert!(!app.world().resource::<SceneEditorState>().dirty);
    }
}

#[test]
fn mesh_handle_quick_drag_applies_the_release_on_the_selected_vertex() {
    use crate::authoring::test_support::{pointer_canvas, quick_drag};
    let (mut app, _, node) = orthographic_app();
    pointer_canvas(&mut app, node);
    enter(&mut app, node);
    let corner = select_corner(&mut app);
    choose_tool(&mut app, node, ViewportMode::Move);
    let before = current(&app).clone();
    let points = &mesh(&app).vertices;
    let (start, start_world) = x_handle(&app, points[corner]);
    let end = fixture::camera(&app).project(start_world + Vec3::X * 0.125).unwrap();
    quick_drag(&mut app, start, end);
    fixture::step(&mut app, node, end);
    // 同帧按下、释放后，下一帧才计算冻结的松手位置，后续光标不能替换它。
    step_until_ready(&mut app, node, Vec2::ZERO);
    let moved = mesh(&app);
    for (i, point) in points.iter().enumerate() {
        let delta = if i == corner { Vec3::X * 0.125 } else { Vec3::ZERO };
        assert!(moved.vertices[i].abs_diff_eq(*point + delta, 0.001));
    }
    assert_committed(&app, &before, &moved);
}

#[test]
fn move_tool_drags_only_selected_vertex_and_release_commits_one_complete_history() {
    let (mut app, _, node) = orthographic_app();
    enter(&mut app, node);
    let corner = select_corner(&mut app);
    choose_tool(&mut app, node, ViewportMode::Move);
    let before = current(&app).clone();
    let points = &mesh(&app).vertices;
    let (start, start_world) = x_handle(&app, points[corner]);
    fixture::step(&mut app, node, start);
    assert_eq!(
        app.world().resource::<MeshEditState>().handle_hover,
        Some(MoveHandle::Axis(MoveAxis::X))
    );
    mouse(&mut app, true);
    fixture::step(&mut app, node, start);
    {
        let movement = app
            .world()
            .resource::<MeshEditState>()
            .movement
            .as_ref()
            .unwrap();
        assert!(movement.gesture.dragging);
        assert_eq!(movement.gesture.tool, MeshEditTool::Move);
        assert_eq!(movement.gesture.selected_vertices, MeshSelection::single(corner));
        assert_eq!(movement.gesture.constraint, MoveConstraint::X);
    }
    let end = fixture::camera(&app)
        .project(start_world + Vec3::X * 0.125)
        .unwrap();
    step_until_ready(&mut app, node, end);
    assert_eq!(current(&app), &before);
    assert!(
        app.world()
            .resource::<EditorAuthoringSession>()
            .undo
            .is_empty()
    );
    let preview = preview_mesh(&app);
    assert!((preview.vertices[corner] - points[corner] - Vec3::X * 0.125).length() < 0.001);
    for (index, point) in points.iter().enumerate() {
        if index != corner { assert_eq!(preview.vertices[index], *point); }
    }
    mouse(&mut app, false);
    step_until_ready(&mut app, node, end);
    assert_eq!(app.world().resource::<MeshEditState>().kind, MeshElementKind::Vertex);
    assert_committed(&app, &before, &preview);
}

#[test]
fn modal_r_rotates_four_top_vertices_about_mean_and_cancel_discards_later_preview() {
    let (mut app, _, node) = orthographic_app();
    enter(&mut app, node);
    let points = &mesh(&app).vertices;
    let mask = select_top(&mut app);
    let before = current(&app).clone();
    let pivot = selection_center(points, &mask).unwrap();
    let (start, end) = z_ring_points(&app, pivot);
    press(&mut app, KeyCode::KeyR);
    fixture::step(&mut app, node, start);
    assert_eq!(
        app.world().resource::<MeshEditState>().tool,
        ViewportMode::Rotate
    );
    assert!(
        !app.world()
            .resource::<MeshEditState>()
            .movement
            .as_ref()
            .unwrap()
            .gesture.dragging
    );
    press(&mut app, KeyCode::KeyZ);
    step_until_ready(&mut app, node, end);
    let preview = preview_mesh(&app);
    let rotated = &preview.vertices;
    assert!((selection_center(rotated, &mask).unwrap() - pivot).length() < 0.001);
    for (i, point) in points.iter().enumerate() {
        if mask.contains(i) { assert!(rotated[i].distance(*point) > 0.01); }
        else { assert_eq!(rotated[i], *point); }
    }
    assert_eq!(current(&app), &before);
    press(&mut app, KeyCode::Enter);
    step_until_ready(&mut app, node, end);
    assert_committed(&app, &before, &preview);

    let pivot = selection_center(&mesh(&app).vertices, &mask).unwrap();
    let (start, end) = z_ring_points(&app, pivot);
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .release(KeyCode::KeyZ);
    request(&mut app, MeshEditAction::Rotate);
    fixture::step(&mut app, node, start);
    press(&mut app, KeyCode::KeyZ);
    step_until_ready(&mut app, node, end);
    assert_ne!(preview_mesh(&app).vertices, preview.vertices);
    request(&mut app, MeshEditAction::Cancel);
    step_until_ready(&mut app, node, end);
    assert!(!app.world().resource::<MeshEditState>().moving());
    assert_committed(&app, &before, &preview);
}

#[test]
fn modal_r_from_selection_center_waits_for_valid_pointer_then_commits_one_rotation() {
    let (mut app, _, node) = orthographic_app();
    enter(&mut app, node);
    let points = &mesh(&app).vertices;
    let mask = select_top(&mut app);
    let before = current(&app).clone();
    let pivot = selection_center(points, &mask).unwrap();
    let center = fixture::camera(&app).project(pivot).unwrap();
    let (start, end) = z_ring_points(&app, pivot);
    press(&mut app, KeyCode::KeyR);
    fixture::step(&mut app, node, center);
    fixture::step(&mut app, node, center); // 轴心没有有效旋转方向，继续等待而非永久冻结此起点。
    {
        let movement = app
            .world()
            .resource::<MeshEditState>()
            .movement
            .as_ref()
            .unwrap();
        assert!(!movement.gesture.dragging);
        assert!(!movement.gesture.valid);
        assert!(movement.gesture.start_cursor.is_none());
    }
    press(&mut app, KeyCode::KeyZ);
    step_until_ready(&mut app, node, start);
    {
        let movement = app
            .world()
            .resource::<MeshEditState>()
            .movement
            .as_ref()
            .unwrap();
        assert!(movement.gesture.valid);
        assert_eq!(movement.gesture.start_cursor, Some(start));
        assert_eq!(preview_mesh(&app).vertices, *points); // 第一个有效方向只建立基准，模型不能跳转。
    }
    step_until_ready(&mut app, node, end);
    let preview = preview_mesh(&app);
    let rotated = &preview.vertices;
    assert!((selection_center(rotated, &mask).unwrap() - pivot).length() < 0.001);
    for (i, point) in points.iter().enumerate() {
        if mask.contains(i) { assert!(rotated[i].distance(*point) > 0.01); }
        else { assert_eq!(rotated[i], *point); }
    }
    assert_eq!(current(&app), &before);
    assert!(
        app.world()
            .resource::<EditorAuthoringSession>()
            .undo
            .is_empty()
    );
    press(&mut app, KeyCode::Enter);
    step_until_ready(&mut app, node, end);
    let state = app.world().resource::<MeshEditState>();
    assert!(!state.moving());
    assert_eq!(state.kind, MeshElementKind::Vertex);
    assert_eq!(state.selected, mask);
    assert_committed(&app, &before, &preview);
}

#[test]
fn single_vertex_rotation_keeps_parameter_recipe_revision_and_redo() {
    let (mut app, _, node) = orthographic_app();
    enter(&mut app, node);
    let corner = select_corner(&mut app);
    let before = current(&app).clone();
    let revision = app.world().resource::<EditorAuthoringSession>().revision;
    super::workflows::seed_redo(&mut app);
    let pivot = mesh(&app).vertices[corner];
    let (start, end) = z_ring_points(&app, pivot);
    request(&mut app, MeshEditAction::Rotate);
    fixture::step(&mut app, node, start);
    assert!(!app.world().resource::<MeshEditState>().moving());
    press(&mut app, KeyCode::KeyR);
    fixture::step(&mut app, node, end);
    assert!(!app.world().resource::<MeshEditState>().moving());
    assert_eq!(current(&app), &before);
    assert!(matches!(
        current(&app).asset_target,
        ScenePlacementAssetTarget::Cuboid { .. }
    ));
    let session = app.world().resource::<EditorAuthoringSession>();
    assert_eq!(session.revision, revision);
    assert!(session.undo.is_empty());
    assert_eq!(session.redo.len(), 1);
    assert!(!app.world().resource::<SceneEditorState>().dirty);
}

#[test]
fn invalid_handle_release_keeps_the_last_valid_vertex_preview_once() {
    // 即时和比例编辑后台路径都先穿过相邻顶点，再回到恰好重合的无效位置。
    for background in [false, true] {
        let (mut app, _, node) = orthographic_app();
        enter(&mut app, node);
        let original = mesh(&app);
        let corner = select_corner(&mut app);
        app.world_mut().resource_mut::<MeshEditState>().proportional.enabled = background;
        choose_tool(&mut app, node, ViewportMode::Move);
        let before = current(&app).clone();
        let pivot = original.vertices[corner];
        let (start, handle) = x_handle(&app, pivot);
        let camera = fixture::camera(&app);
        let at = |x: f32| camera.project(handle + Vec3::X * x).unwrap();
        mouse(&mut app, true);
        fixture::step(&mut app, node, start);
        step_until_ready(&mut app, node, at(-0.25));
        step_until_ready(&mut app, node, at(-2.5));
        let last = preview_mesh(&app);
        assert!(app.world().resource::<MeshEditState>().movement.as_ref().unwrap().gesture.valid);
        assert!((last.vertices[corner] - pivot + Vec3::X * 2.5).length() < 0.001);
        assert_eq!(current(&app), &before);
        // 同步路径先停在无效位置，后台路径在松手当帧才收到无效落点。
        if !background { fixture::step(&mut app, node, at(-2.0)); }
        mouse(&mut app, false);
        step_until_ready(&mut app, node, at(-2.0));
        let edit = app.world().resource::<MeshEditState>();
        assert!(!edit.moving());
        assert_eq!(edit.selected, MeshSelection::single(corner));
        assert_committed(&app, &before, &last);
        let committed = current(&app).clone();

        fixture::step(&mut app, node, Vec2::ZERO);
        super::workflows::install_history(&mut app);
        // 不离开编辑模式就撤销和重做，应能沿用原选点继续拖动。
        for (undo, wait) in [(true, true), (false, true), (true, false), (false, true)] {
            let mut editor = app.world_mut().resource_mut::<SceneEditorState>();
            editor.undo_requested = undo;
            editor.redo_requested = !undo;
            crate::authoring::drive_undo_redo_to_completion(&mut app);
            let (expected, geometry) = if undo { (&before, &original) } else { (&committed, &last) };
            assert_eq!(current(&app), expected);
            // 第二轮在撤销后立即重做，真实实例和工作网格来不及在两次历史操作间恢复。
            if !wait {
                assert!(app.world().resource::<MeshEditState>().world_mesh.is_none());
                continue;
            }
            step_until_ready(&mut app, node, Vec2::ZERO);
            let edit = app.world().resource::<MeshEditState>();
            assert!(edit.active(), "历史操作不应退出当前网格");
            assert_eq!(edit.selected, MeshSelection::single(corner));
            assert_eq!(mesh(&app).vertices, geometry.vertices);
        }
    }
}

#[test]
fn invalid_first_sample_or_outside_handle_release_keeps_original_without_history() {
    for outside in [false, true] {
        let (mut app, root, node) = orthographic_app();
        enter(&mut app, node);
        let corner = select_corner(&mut app);
        choose_tool(&mut app, node, ViewportMode::Move);
        let before = current(&app).clone();
        let pivot = mesh(&app).vertices[corner];
        let (start, start_world) = x_handle(&app, pivot);
        mouse(&mut app, true);
        fixture::step(&mut app, node, start);
        let end = fixture::camera(&app)
            .project(start_world + Vec3::X * if outside { 0.125 } else { -2.0 })
            .unwrap();
        step_until_ready(&mut app, node, end);
        assert_eq!(
            app.world()
                .resource::<MeshEditState>()
                .movement
                .as_ref()
                .unwrap()
                .gesture.valid,
            outside
        );
        if outside {
            app.world_mut()
                .entity_mut(node)
                .get_mut::<RelativeCursorPosition>()
                .unwrap()
                .cursor_over = false;
        }
        mouse(&mut app, false);
        step_until_ready(
            &mut app,
            node,
            if outside { Vec2::splat(0.75) } else { end },
        );
        assert!(!app.world().resource::<MeshEditState>().moving());
        assert_eq!(current(&app), &before);
        assert_eq!(
            app.world().get::<Visibility>(root),
            Some(&Visibility::Inherited)
        );
        assert!(
            app.world()
                .resource::<EditorAuthoringSession>()
                .undo
                .is_empty()
        );
        assert!(!app.world().resource::<SceneEditorState>().dirty);
    }
}
