//! 用真实资源写入制造一帧等待。松手只认落点当帧，取消必须先于任务采用。
use super::*;
use crate::authoring::mesh_edit::{MeshUvPreview, uv_preview};

fn unwrapped() -> (App, Entity, Entity) {
    let (mut app, _, node, window) = builtin_app();
    for action in [MeshEditAction::Surface(MeshSurfaceAction::Toggle), MeshEditAction::SelectAll,
        MeshEditAction::Surface(MeshSurfaceAction::Unwrap), MeshEditAction::SelectAll] {
        tests::run_mesh_action(&mut app, node, action);
    }
    assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 1);
    let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(Mesh::from(Cuboid::default()));
    app.insert_resource(RealWrite { mesh, enabled: false }).add_systems(PreUpdate, write_mesh_before_input);
    // 新建干扰网格本身也会发出资源事件。先等首轮核验结束，之后只按用例需要制造写入。
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        fixture::step(&mut app, node, Vec2::ZERO);
        if app.world().resource::<ProjectionStep>().last == Some(Projection::Ready) { break; }
        assert!(Instant::now() < deadline, "{}", app.world().resource::<SceneEditorState>().status);
    }
    (app, node, window)
}

fn paint_app() -> (App, Entity) {
    let (mut app, node, _) = unwrapped();
    tests::run_mesh_action(&mut app, node, MeshEditAction::Surface(MeshSurfaceAction::Paint(PaintAction::Toggle)));
    assert!(app.world().resource::<MeshEditState>().paint_open(), "{}", app.world().resource::<SceneEditorState>().status);
    (app, node)
}

#[test]
fn texture_escape_precedes_ready_result_and_asset_wait() {
    for wait in [false, true] {
        let (mut app, node) = paint_app();
        app.world_mut().resource_mut::<MeshEditState>().request =
            Some(MeshEditAction::Surface(MeshSurfaceAction::Paint(PaintAction::Blank)));
        fixture::step(&mut app, node, Vec2::ZERO);
        assert!(app.world().resource::<MeshEditState>().jobs.waiting() == Some(JobKind::Texture));
        app.world_mut().resource_mut::<RealWrite>().enabled = wait;
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape);
        fixture::step(&mut app, node, Vec2::ZERO);
        assert_eq!(app.world().resource::<ProjectionStep>().last, Some(if wait { Projection::Assets } else { Projection::Ready }));
        assert!(app.world().resource::<MeshEditState>().jobs.waiting().is_none());
        tests::step_until_ready(&mut app, node, Vec2::ZERO);
        assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 1);
    }
}

fn start_stroke() -> (App, Entity, Vec2) {
    press_paint(PaintAction::Brush)
}

fn press_paint(mode: PaintAction) -> (App, Entity, Vec2) {
    let (mut app, node) = paint_app();
    for action in [MeshSurfaceAction::Paint(PaintAction::Blank), MeshSurfaceAction::Color(2)] {
        tests::run_mesh_action(&mut app, node, MeshEditAction::Surface(action));
    }
    assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 2, "{}", app.world().resource::<SceneEditorState>().status);
    if mode != PaintAction::Brush {
        tests::run_mesh_action(&mut app, node, MeshEditAction::Surface(MeshSurfaceAction::Paint(mode)));
    }
    // 真实可见面上的有色笔触，避免白底白笔形成空操作。
    let mesh = tests::mesh(&app);
    let camera = fixture::camera(&app);
    let cursor = (0..mesh.count(MeshElementKind::Face)).find_map(|index|
        camera.project(mesh.visible_representative(MeshElementKind::Face, index, *camera)?)).unwrap();
    fixture::step(&mut app, node, cursor);
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
    fixture::step(&mut app, node, cursor);
    assert!(app.world().resource::<MeshEditState>().surface.paint.drawing());
    (app, node, cursor)
}

#[derive(Resource)]
struct PauseUvPreview;

fn uv_app(mode: UvMode) -> (App, Entity, Entity) {
    use crate::viewport::components::ViewportHost;
    let (mut app, node, window) = unwrapped();
    app.init_resource::<Assets<Image>>().add_systems(PostUpdate,
        uv_preview::sync.run_if(|pause: Option<Res<PauseUvPreview>>| pause.is_none()));
    for action in [UvAction::Expand, UvAction::Mode(mode)] {
        tests::run_mesh_action(&mut app, node, MeshEditAction::Surface(MeshSurfaceAction::Uv(action)));
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while !app.world().resource::<MeshEditState>().surface.view.ready() {
        assert!(Instant::now() < deadline, "UV 画布未就绪");
        fixture::step(&mut app, node, Vec2::ZERO);
    }
    app.world_mut().spawn((MeshUvPreview, ViewportHost::Scene, InheritedVisibility::VISIBLE,
        ComputedNode { size: Vec2::splat(224.), inverse_scale_factor: 1., ..default() },
        UiGlobalTransform::from_xy(128., 128.), feathrise_editor_ui::UiInteraction::Pressed));
    app.world_mut().get_mut::<Window>(window).unwrap().set_physical_cursor_position(Some(Vec2::splat(128.).into()));
    (app, node, window)
}

fn start_uv_move() -> (App, Entity, Vec2) {
    let (mut app, node, window) = uv_app(UvMode::Move);
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(app.world().resource::<MeshEditState>().uv_dragging());
    app.world_mut().get_mut::<Window>(window).unwrap().set_physical_cursor_position(Some(Vec2::new(164., 128.).into()));
    (app, node, Vec2::ZERO)
}

#[test]
fn ordered_uv_shift_picks_finish_before_move_and_cancel_as_a_group() {
    for (third, cancel) in [(2, false), (1, false), (2, true)] {
        let (mut app, node, window) = uv_app(UvMode::Face);
        let before = app.world().resource::<MeshEditState>().selected.clone();
        let centers = uv_preview::face_centers(app.world().resource::<MeshEditState>());
        // 暂停首笔采用，后续按下、释放和 G 走完整输入系统，最后恢复同一个后台槽。
        for (i, face) in [0, 1, third].into_iter().enumerate() {
            if i == 1 {
                app.insert_resource(PauseUvPreview);
                app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ShiftLeft);
            }
            let pos = Vec2::splat(128.) + (centers[face] - Vec2::splat(0.5)) * 224.;
            app.world_mut().get_mut::<Window>(window).unwrap().set_physical_cursor_position(Some(pos.into()));
            app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
            fixture::step(&mut app, node, Vec2::ZERO);
            assert!(app.world().resource::<MeshEditState>().uv_dragging());
            app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
            if i == 2 {
                let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
                keys.release(KeyCode::ShiftLeft);
                keys.press(KeyCode::KeyG);
            }
            fixture::step(&mut app, node, Vec2::ZERO);
            assert!(app.world().resource::<MeshEditState>().surface.view.picking());
        }
        if cancel { app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape); }
        app.world_mut().remove_resource::<PauseUvPreview>();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            fixture::step(&mut app, node, Vec2::ZERO);
            let state = app.world().resource::<MeshEditState>();
            assert!(Instant::now() < deadline, "UV 队列未完成");
            if !state.surface.view.picking() && state.request.is_none() { break; }
            std::thread::yield_now();
        }
        let state = app.world().resource::<MeshEditState>();
        assert!(state.movement.is_none());
        if cancel {
            assert_eq!(state.surface.view.mode, UvMode::Face);
            assert!(state.selected.same_snapshot(&before));
        } else {
            assert_eq!(state.surface.view.mode, UvMode::Move);
            let expected = if third == 1 { MeshSelection::single(0) } else { MeshSelection::all(3) };
            assert_eq!(state.selected, expected);
        }
        assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 1);
    }
}

fn assert_write_intent(app: &mut App, writing: bool) {
    let state = app.world().resource::<MeshEditState>();
    let draft = app.world().resource::<EditorAuthoringSession>().draft.as_ref().unwrap();
    assert_eq!(state.changing_file(Some(draft)).is_some(), writing);
    let (blocked, waiting) = host_observation(app);
    assert_eq!((blocked.is_some(), waiting.is_some()), (writing, writing), "{blocked:?} {waiting:?}");
}

#[test]
fn only_writing_strokes_hold_the_file_and_block_close_and_preview() {
    for mode in [PaintAction::Brush, PaintAction::Sample] {
        let (mut app, node, cursor) = press_paint(mode);
        assert_write_intent(&mut app, mode == PaintAction::Brush);
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
        fixture::step(&mut app, node, cursor);
        let state = app.world().resource::<MeshEditState>();
        if mode == PaintAction::Sample {
            assert!(state.jobs.waiting() == Some(JobKind::SurfaceDraft));
            assert_write_intent(&mut app, false);
        } else {
            assert!(state.confirming() && !state.gesture_in_progress());
            let (blocked, waiting) = host_observation(&mut app);
            assert!(blocked.is_none() && waiting.is_some(), "确认后应等回执，不能提示松开画笔");
        }
    }
}

#[test]
fn uv_move_reserves_the_file_but_view_pan_and_face_selection_do_not() {
    for (mode, button, writing) in [(UvMode::Move, MouseButton::Left, true),
        (UvMode::Move, MouseButton::Middle, false), (UvMode::Face, MouseButton::Left, false)] {
        let (mut app, node, window) = uv_app(mode);
        assert_write_intent(&mut app, false);
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(button);
        fixture::step(&mut app, node, Vec2::ZERO);
        app.world_mut().get_mut::<Window>(window).unwrap().set_physical_cursor_position(Some(Vec2::new(164., 128.).into()));
        fixture::step(&mut app, node, Vec2::ZERO);
        assert!(app.world().resource::<MeshEditState>().uv_dragging());
        assert_write_intent(&mut app, writing);
    }
}

#[test]
fn node_panel_draft_never_claims_the_file_even_when_preview_forces_background_work() {
    use crate::authoring::mesh_edit::NodeAction;
    let results = [false, true].map(|shared| {
        let (mut app, node, _) = unwrapped();
        let action = |edit| MeshEditAction::Surface(MeshSurfaceAction::Nodes(edit));
        tests::run_mesh_action(&mut app, node, action(NodeAction::Toggle));
        // 模拟预览持有图快照。相同的参数编辑走就地更新或后台复制，均未点击烘焙。
        let _preview = shared.then(|| app.world().resource::<MeshEditState>().surface.nodes.graph.clone());
        app.world_mut().resource_mut::<MeshEditState>().request = Some(action(NodeAction::Adjust(1)));
        fixture::step(&mut app, node, Vec2::ZERO);
        let state = app.world().resource::<MeshEditState>();
        assert_eq!(state.jobs.waiting() == Some(JobKind::SurfaceDraft), shared);
        assert_write_intent(&mut app, false);
        tests::step_until_ready(&mut app, node, Vec2::ZERO);
        assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 1);
        serde_json::to_value(app.world().resource::<MeshEditState>().surface.nodes.graph.as_ref()).unwrap()
    });
    assert_eq!(results[0], results[1]);
}

#[test]
fn surface_release_saves_only_after_history_and_escape_discards_the_gesture() {
    for uv in [false, true] {
        for (wait, cancel) in [(false, false), (true, false), (false, true), (true, true)] {
            let (mut app, node, cursor) = if uv { start_uv_move() } else { start_stroke() };
            let before = app.world().resource::<EditorAuthoringSession>().undo.len();
            app.world_mut().resource_mut::<RealWrite>().enabled = wait;
            if cancel {
                app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape);
            } else {
                let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
                keys.press(KeyCode::ControlLeft);
                keys.press(KeyCode::KeyS);
                app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
            }
            fixture::step(&mut app, node, cursor);
            assert_eq!(app.world().resource::<ProjectionStep>().last, Some(if wait { Projection::Assets } else { Projection::Ready }));
            assert!(!app.world().resource::<SceneEditorState>().save_requested);
            assert_eq!(app.world().resource::<MeshEditState>().confirming(), !cancel,
                "UV {uv}，等待 {wait}，{}", app.world().resource::<SceneEditorState>().status);
            if cancel {
                app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
                tests::step_until_ready(&mut app, node, cursor);
            }
            let deadline = Instant::now() + Duration::from_secs(5);
            while app.world().resource::<MeshEditState>().confirming() {
                assert!(Instant::now() < deadline, "{}", app.world().resource::<SceneEditorState>().status);
                fixture::step(&mut app, node, cursor);
            }
            let editor = app.world().resource::<SceneEditorState>();
            assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), before + usize::from(!cancel),
                "UV {uv}，等待 {wait}，取消 {cancel}，{}", editor.status);
            assert_eq!(editor.save_requested, !cancel, "{}", editor.status);
        }
    }
}

#[test]
fn uv_click_without_movement_saves_the_existing_draft_without_an_extra_edit() {
    let (mut app, node, cursor) = start_uv_move();
    let world = app.world_mut();
    let mut window = world.query_filtered::<&mut Window, With<bevy::window::PrimaryWindow>>();
    window.single_mut(world).unwrap().set_physical_cursor_position(Some(Vec2::splat(128.).into()));
    world.resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
    let mut keys = world.resource_mut::<ButtonInput<KeyCode>>();
    keys.press(KeyCode::ControlLeft);
    keys.press(KeyCode::KeyS);
    fixture::step(&mut app, node, cursor);
    assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 1);
    assert!(app.world().resource::<SceneEditorState>().save_requested);
}

#[test]
fn waiting_stroke_rejects_changed_instance_and_its_save() {
    let (mut app, node, cursor) = start_stroke();
    app.world_mut().resource_mut::<RealWrite>().enabled = true;
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
    let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
    keys.press(KeyCode::ControlLeft);
    keys.press(KeyCode::KeyS);
    fixture::step(&mut app, node, cursor);
    assert!(app.world().resource::<MeshEditState>().confirming());
    app.world_mut().resource_mut::<ProjectionStep>().replaced_root = true;
    fixture::step(&mut app, node, cursor);
    app.world_mut().resource_mut::<ProjectionStep>().replaced_root = false;
    tests::step_until_ready(&mut app, node, cursor);
    assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 2);
    assert!(!app.world().resource::<SceneEditorState>().save_requested);
}
