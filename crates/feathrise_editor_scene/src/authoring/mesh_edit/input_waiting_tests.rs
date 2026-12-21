//! 资源事件尚未收口时，公共网格输入保留真实手势起点和确认，不放宽来源校验。

use feathrise_editor_mesh_session::test_support::SelectElements;
use feathrise_editor_mesh::OPERATIONS;
use super::*;
use super::super::tests;
use crate::viewport::placement_move::interaction_tests as fixture;
use std::time::{Duration, Instant};

#[path = "input_surface_tests.rs"]
mod surface;

/// 只在生产采样之后延迟输入或注入失败。就绪、来源、实例和文档全部来自实际系统。
#[derive(Resource, Default)]
struct ProjectionStep {
    pause: Option<Projection>,
    last: Option<Projection>,
    changed_source: bool,
    replaced_root: bool,
    hide_instance: bool,
}

fn sequence(In(mut frame): In<SessionFrame>, mut step: ResMut<ProjectionStep>) -> SessionFrame {
    if step.hide_instance { frame.native = None; }
    if let Some(native) = &mut frame.native {
        if let Some(pause) = &step.pause { native.projection = pause.clone(); }
        if step.changed_source && let NativeOrigin::Scene { hash, .. } = &mut native.origin {
            *hash = "changed".into();
        }
        if step.replaced_root { native.root = Entity::PLACEHOLDER; }
    }
    step.last = frame.native.as_ref().map(|native| native.projection.clone());
    frame
}

#[test]
fn pending_scene_assets_preserve_confirmation_until_escape_focus_or_source_change() {
    for cancel in 0..3 {
        let (mut app, _, node, window) = waiting_app();
        let record = tests::current(&app).clone();
        ready(&mut app);
        app.world_mut().resource_mut::<MeshEditState>().request = Some(MeshEditAction::Move);
        fixture::step(&mut app, node, Vec2::ZERO);
        assert!(app.world().resource::<MeshEditState>().movement.is_some());
        app.world_mut().resource_mut::<ProjectionStep>().pause = Some(Projection::Assets);
        app.world_mut().resource_mut::<MeshEditState>().request = Some(MeshEditAction::Confirm);
        let confirmed = Vec2::new(0.04, 0.01);
        fixture::step(&mut app, node, confirmed);
        let movement = app.world().resource::<MeshEditState>().movement.as_ref().unwrap();
        assert!(movement.gesture.confirm_pending, "收口前的确认必须排队");
        assert_eq!(movement.gesture.last_input.map(|input| input.0), Some(confirmed));
        assert_no_extra_history(&app);

        fixture::step(&mut app, node, Vec2::new(0.08, 0.03));
        let movement = app.world().resource::<MeshEditState>().movement.as_ref().unwrap();
        assert_eq!(movement.gesture.last_input.map(|input| input.0), Some(confirmed), "确认后不能采用更晚的落点");
        match cancel {
            0 => app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape),
            1 => app.world_mut().resource_mut::<ProjectionStep>().pause = Some(Projection::Canvas),
            _ => app.world_mut().get_mut::<Window>(window).unwrap().focused = false,
        }
        fixture::step(&mut app, node, confirmed);
        assert!(!app.world().resource::<MeshEditState>().moving());
        assert_no_extra_history(&app);
        assert_eq!(tests::current(&app), &record);
    }
}

fn builtin_app() -> (App, Entity, Entity, Entity) {
    let (mut app, root, node) = tests::base_app(tests::record());
    app.init_resource::<ProjectionStep>().add_systems(Update, sample.pipe(sequence).pipe(handle_input)
        .in_set(super::super::MeshEditInput).before(crate::viewport::placement_move::handle_placement_move));
    let window = app.world_mut().spawn((Window { focused: true, ..default() },
        bevy::window::PrimaryWindow)).id();
    tests::enter(&mut app, node);
    (app, root, node, window)
}

fn waiting_app() -> (App, Entity, Entity, Entity) {
    let (mut app, _, node, window) = builtin_app();
    // 通过首次分配材质获取真正的主场景节点和角点映射，禁止用另一份三角网覆盖来源。
    for action in [
        MeshEditAction::Surface(MeshSurfaceAction::Toggle),
        MeshEditAction::SelectAll,
        MeshEditAction::Surface(MeshSurfaceAction::NewMaterial),
    ] {
        tests::run_mesh_action(&mut app, node, action);
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while !matches!(app.world().resource::<ProjectionStep>().last, Some(Projection::Ready)) {
        assert!(Instant::now() < deadline, "{}", app.world().resource::<SceneEditorState>().status);
        fixture::step(&mut app, node, Vec2::ZERO);
        std::thread::yield_now();
    }
    let entry = app.world().resource::<MeshEditState>().native_scene_base()
        .unwrap_or_else(|| panic!("首次材质修改未完成：{}", app.world().resource::<SceneEditorState>().status));
    for action in [MeshEditAction::Surface(MeshSurfaceAction::Toggle),
        MeshEditAction::Kind(MeshElementKind::Vertex), MeshEditAction::SelectAll] {
        tests::run_mesh_action(&mut app, node, action);
    }
    assert_no_extra_history(&app);
    app.world_mut().resource_mut::<ProjectionStep>().pause = Some(Projection::Assets);
    (app, entry.root, node, window)
}

fn assert_no_extra_history(app: &App) {
    let session = app.world().resource::<EditorAuthoringSession>();
    assert_eq!(session.undo.len(), 1, "等待和取消不能在首次材质分配之外新增历史");
    assert!(matches!(&session.undo[0], crate::authoring::EditorCommand::SourceGlbsChanged { after, .. }
        if session.draft.as_ref().unwrap().source_glb_edits.same_working_copy(after)));
}

fn start(app: &mut App, node: Entity, point: Vec2) {
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::KeyG);
    fixture::step(app, node, point);
    let state = app.world().resource::<MeshEditState>();
    let movement = state.movement.as_ref().expect("等待资产时必须保留 G 手势");
    assert!(movement.waiting_source.is_some());
    assert_eq!(movement.gesture.start_cursor, Some(point));
    assert!(state.jobs.waiting().is_none(), "未收口前不能计算或发布候选");
}

fn ready(app: &mut App) {
    app.world_mut().resource_mut::<ProjectionStep>().pause = None;
}

#[test]
fn close_and_switch_during_a_frozen_transform_wait_for_the_original_mesh() {
    for builtin in [true, false] {
        for close in [true, false] {
            let (mut app, _, node, _) = if builtin { builtin_app() } else { waiting_app() };
            let history = app.world().resource::<EditorAuthoringSession>().undo.len();
            app.world_mut().resource_mut::<ProjectionStep>().pause = Some(Projection::Assets);
            start(&mut app, node, Vec2::ZERO);
            let cursor = Vec2::new(0.03, 0.01);
            app.world_mut().resource_mut::<MeshEditState>().request = Some(MeshEditAction::Confirm);
            fixture::step(&mut app, node, cursor);
            let mut editor = app.world_mut().resource_mut::<SceneEditorState>();
            if close {
                editor.request_close();
            } else {
                editor.queue_scene_transition(feathrise_scene_content::SceneId::parse("MAP-next").unwrap(), "等待切换");
            }
            fixture::step(&mut app, node, cursor);
            assert!(app.world().resource::<MeshEditState>().confirming());
            ready(&mut app);
            let deadline = Instant::now() + Duration::from_secs(5);
            while app.world().resource::<MeshEditState>().confirming() {
                assert!(Instant::now() < deadline, "{}", app.world().resource::<SceneEditorState>().status);
                fixture::step(&mut app, node, cursor);
                std::thread::yield_now();
            }
            let editor = app.world().resource::<SceneEditorState>();
            assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), history + 1, "{}", editor.status);
            assert_eq!(editor.close_requested, close);
            assert_eq!(editor.pending_scene_transition.is_some(), !close);
        }
    }
}

#[test]
fn a_frozen_gesture_cannot_cancel_commands_in_another_scene() {
    let (mut app, _, node, _) = waiting_app();
    start(&mut app, node, Vec2::ZERO);
    app.world_mut().resource_mut::<MeshEditState>().request = Some(MeshEditAction::Confirm);
    fixture::step(&mut app, node, Vec2::splat(0.02));
    assert!(app.world().resource::<MeshEditState>().confirming());
    let mut editor = app.world_mut().resource_mut::<SceneEditorState>();
    editor.selected_scene_id = Some(feathrise_scene_content::SceneId::parse("OTHER").unwrap());
    editor.request_close();
    editor.save_requested = true;
    fixture::step(&mut app, node, Vec2::ZERO);
    let editor = app.world().resource::<SceneEditorState>();
    assert!(editor.close_requested && editor.save_requested);
    assert!(!app.world().resource::<MeshEditState>().active());
    assert_no_extra_history(&app);
}

#[test]
fn escape_leaves_an_edit_when_its_visible_instance_is_missing() {
    let (mut app, root, node, _) = builtin_app();
    app.world_mut().entity_mut(root).remove::<feathrise_scene::ScenePlacementInstance>();
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(app.world().resource::<MeshEditState>().active());
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape);
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(!app.world().resource::<MeshEditState>().active());
    assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
}

#[test]
fn successive_pose_changes_keep_the_selection_and_allow_same_frame_tab() {
    for builtin in [true, false] {
        let (mut app, root, node, _) = if builtin { builtin_app() } else { waiting_app() };
        ready(&mut app);
        let selected = app.world().resource::<MeshEditState>().selected.clone();
        let history = app.world().resource::<EditorAuthoringSession>().undo.len();
        assert!(!selected.is_empty());
        let shift = |app: &mut App| {
            let mut pose = *app.world().get::<Transform>(root).unwrap();
            pose.translation.x += 0.1;
            app.world_mut().entity_mut(root).insert((pose, GlobalTransform::from(pose)));
        };
        // 不在两次变化之间等待后台读取，最后一次必须取回原选区和最新世界姿态。
        for _ in 0..2 {
            shift(&mut app);
            fixture::step(&mut app, node, Vec2::ZERO);
            assert!(app.world().resource::<MeshEditState>().jobs.waiting() == Some(JobKind::Enter));
        }
        tests::step_until_ready(&mut app, node, Vec2::ZERO);
        let edit = app.world().resource::<MeshEditState>();
        assert!(edit.input_ready() && edit.reload_selection.is_none());
        assert_eq!(edit.selected, selected);
        assert_eq!(edit.surface_source().unwrap().world, app.world().get::<GlobalTransform>(root).unwrap().to_matrix());

        shift(&mut app);
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.release(KeyCode::Tab);
        keys.press(KeyCode::Tab);
        fixture::step(&mut app, node, Vec2::ZERO);
        assert!(!app.world().resource::<MeshEditState>().active());
        assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), history);
    }
}

#[test]
fn duplicate_active_roots_report_the_failure_and_cancel_the_old_gesture() {
    let (mut app, root, node, _) = builtin_app();
    app.world_mut().resource_mut::<MeshEditState>().request = Some(MeshEditAction::Move);
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(app.world().resource::<MeshEditState>().movement.is_some());
    // 两个同 ID 的正式根必须报告冲突。解决冲突后可以恢复编辑，但不能恢复原手势。
    app.world_mut().resource_mut::<EditorAuthoringSession>().placement_previews.clear();
    let instance = app.world().get::<feathrise_scene::ScenePlacementInstance>(root).unwrap().clone();
    let duplicate = app.world_mut().spawn((instance, Transform::IDENTITY, GlobalTransform::IDENTITY, Visibility::Inherited)).id();
    for _ in 0..2 {
        fixture::step(&mut app, node, Vec2::ZERO);
        assert!(app.world().resource::<SceneEditorState>().status.contains("多个活动实例根"));
        assert!(!app.world().resource::<MeshEditState>().moving());
    }
    app.world_mut().despawn(duplicate);
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(!app.world().resource::<SceneEditorState>().status.contains("多个活动实例根"));
    assert!(app.world().resource::<MeshEditState>().input_ready());
    assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
}

#[test]
fn same_root_primitive_replacement_renews_the_witness_even_without_an_outline() {
    // 对照正常轮廓和刚超过 64 图元缓存的情况。只替换子图元，不更换根或作者版本。
    for count in [2, 65] {
        let (mut app, root, node) = tests::base_app(tests::record());
        let scene = app.world().resource::<EditorAuthoringSession>().draft.as_ref().unwrap().scene_id.clone();
        let id = tests::current(&app).id.clone();
        let add = |app: &mut App| {
            app.world_mut().spawn((ChildOf(root), Mesh3d::default(), feathrise_scene::ScenePlacementPrimitiveVisual));
        };
        let witness = |app: &mut App| {
            for _ in 0..3 { fixture::step(app, node, Vec2::ZERO); }
            let (actual, entity) = app.world().resource::<crate::SelectedPlacementViewportState>()
                .direct_mesh_witness(&scene, &id).expect("已解析同一个活动根");
            assert_eq!(actual, root);
            assert!(app.world().get::<Mesh3d>(entity).is_some());
            entity
        };
        for _ in 1..count { add(&mut app); }
        let old = witness(&mut app);
        assert!(app.world_mut().despawn(old));
        add(&mut app);
        let current = witness(&mut app);
        assert_ne!(current, old);
        // 另一根接管原实体时，不能因为 Mesh3d 仍在就继续把它当成本根的图元。
        let other = app.world_mut().spawn_empty().id();
        app.world_mut().entity_mut(current).insert(ChildOf(other));
        add(&mut app);
        assert_ne!(witness(&mut app), current);
    }
}

#[test]
fn unready_scene_instance_keeps_tab_until_projection_ready_or_failed() {
    for fail in [false, true] {
        let (mut app, _, node, _) = waiting_app();
        tests::run_mesh_action(&mut app, node, MeshEditAction::Toggle);
        fixture::step(&mut app, node, Vec2::ZERO);
        app.world_mut().resource_mut::<ProjectionStep>().hide_instance = true;
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.release(KeyCode::Tab);
        keys.press(KeyCode::Tab);
        fixture::step(&mut app, node, Vec2::ZERO);
        let state = app.world().resource::<MeshEditState>();
        assert!(matches!(&state.pending_entry, Some((EntrySource::Choice { .. }, _))),
            "显示实体尚未就绪时须记住场景选区，{}", app.world().resource::<SceneEditorState>().status);

        app.world_mut().resource_mut::<ProjectionStep>().hide_instance = false;
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.world().resource::<MeshEditState>().pending_scene_entry().is_none() {
            fixture::step(&mut app, node, Vec2::ZERO);
            assert!(app.world().resource::<MeshEditState>().entering() && Instant::now() < deadline,
                "没有从作者选区取得真实实例，{}", app.world().resource::<SceneEditorState>().status);
        }
        app.world_mut().resource_mut::<ProjectionStep>().pause = fail.then(|| Projection::Failed("图元加载失败".into()));
        loop {
            fixture::step(&mut app, node, Vec2::ZERO);
            if !app.world().resource::<MeshEditState>().entering() { break; }
            assert!(Instant::now() < deadline, "{}", app.world().resource::<SceneEditorState>().status);
        }
        if fail {
            assert!(!app.world().resource::<MeshEditState>().active());
            assert!(app.world().resource::<SceneEditorState>().status.contains("图元加载失败"));
        } else {
            tests::step_until_ready(&mut app, node, Vec2::ZERO);
            assert!(app.world().resource::<MeshEditState>().input_ready());
        }
        assert_no_extra_history(&app);
    }
}

fn host_observation(app: &mut App) -> (Option<String>, Option<&'static str>) {
    use crate::standalone::{embedded_sources, project_close_snapshot};
    use feathrise_editor_embedded_preview::embedded_snapshot;
    app.insert_resource(embedded_sources::SOURCES);
    app.init_resource::<embedded_snapshot::EmbeddedSnapshotState>();
    app.world_mut().resource_mut::<embedded_snapshot::EmbeddedSnapshotState>().enabled = true;
    (project_close_snapshot(app.world()).blocked, embedded_snapshot::waiting_reason(app.world()))
}

#[test]
fn scene_revision_refreshes_the_requested_projection_even_when_the_glb_is_unchanged() {
    let (mut app, _, node, _) = waiting_app();
    let previous = app.world().resource::<MeshEditState>().native_scene_base().unwrap();
    assert_eq!(host_observation(&mut app), (None, None));
    app.world_mut().resource_mut::<EditorAuthoringSession>().revision += 1;
    app.world_mut().resource_mut::<ProjectionStep>().pause = Some(Projection::Canvas);
    fixture::step(&mut app, node, Vec2::ZERO);
    let state = app.world().resource::<MeshEditState>();
    let requested = state.native_scene_base().unwrap();
    assert_eq!(requested.object.revision, previous.object.revision + 1);
    assert_eq!(requested.hash, previous.hash);
    assert!(state.reloading() && !state.confirming() && state.movement.is_none());
    assert_no_extra_history(&app);
    assert_eq!(host_observation(&mut app), (None, None), "工作网格重读不能阻挡关闭或工程预览");
}

#[test]
fn projection_blocks_only_the_obsolete_overlay_and_recovers_the_selection() {
    for builtin in [true, false] {
        let (mut app, _, node, _) = if builtin { builtin_app() } else { waiting_app() };
        let original = app.world().resource::<MeshEditState>();
        let mesh = original.world_mesh.clone().unwrap();
        let selected = original.selected.clone();
        assert!(!selected.is_empty());
        for (projection, visible) in [
            (Some(Projection::Assets), true),
            (Some(Projection::Failed("原件已变化".into())), false),
            (Some(Projection::Canvas), false),
            (None, true),
        ] {
            app.world_mut().resource_mut::<ProjectionStep>().pause = projection.clone();
            fixture::step(&mut app, node, Vec2::ZERO);
            let state = app.world().resource::<MeshEditState>();
            assert_eq!(state.display_mesh().is_some(), visible, "内置 {builtin} 投影 {projection:?}");
            assert!(state.selected.same_snapshot(&selected));
            assert!(Arc::ptr_eq(state.world_mesh.as_ref().unwrap(), &mesh));
        }
    }
}

#[test]
fn scene_overlay_stays_on_the_second_move_but_not_another_scene() {
    for switch in [false, true] {
        let (mut app, _, node, _) = waiting_app();
        ready(&mut app);
        tests::run_mesh_action(&mut app, node, MeshEditAction::Move);
        let cursor = Vec2::new(0.04, 0.02);
        tests::step_until_ready(&mut app, node, cursor);
        let state = app.world().resource::<MeshEditState>();
        let landing = state.display_origin(state.display_mesh().unwrap()).unwrap();
        app.world_mut().resource_mut::<MeshEditState>().request = Some(MeshEditAction::Confirm);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut handed_off = false;
        loop {
            fixture::step(&mut app, node, cursor);
            let state = app.world().resource::<MeshEditState>();
            let status = &app.world().resource::<SceneEditorState>().status;
            if switch && handed_off {
                assert!(state.display_mesh().is_none(), "待确认的网格不属于新场景");
                break;
            }
            let mesh = state.display_mesh().unwrap_or_else(|| panic!("第二笔交接时丢失画面，{status}"));
            assert!(state.display_origin(mesh).is_some_and(|p| p.abs_diff_eq(landing, 0.001)), "{status}");
            if state.input_ready() {
                assert!(handed_off && state.confirmed_overlay.is_none());
                assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 2);
                break;
            }
            assert!(Instant::now() < deadline, "{status}");
            if state.confirmed_overlay.is_some() {
                handed_off = true;
                if switch {
                    app.world_mut().resource_mut::<SceneEditorState>().selected_scene_id =
                        Some(feathrise_scene_content::SceneId::parse("OTHER").unwrap());
                }
            }
            std::thread::yield_now();
        }
    }
}

#[test]
fn failed_scene_projection_keeps_the_cause_and_allows_exit() {
    let (mut app, _, node, _) = waiting_app();
    app.world_mut().resource_mut::<ProjectionStep>().pause = Some(Projection::Failed("显示网格与源文件不一致".into()));
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(app.world().resource::<SceneEditorState>().status.contains("显示网格与源文件不一致"));
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::Tab);
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Tab);
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(!app.world().resource::<MeshEditState>().active());
    assert_no_extra_history(&app);
}

#[test]
fn native_edge_loop_requests_bridge_two_skin_boundaries_and_reopen_as_quads() {
    use super::super::native_source::NativeSource;
    use crate::authoring::source_glbs::read_editable_geometry;
    use feathrise_editor_animation_model::data::{
        GlbStructure, PrimitiveTopologyEdit, VertexSource, tests::skin_partition_fixture,
    };

    // 在真实蒙皮 GLB 上准备两个方向相反的三角端盖，每个端盖只选一条边。
    let mut glb = GlbStructure::from_bytes(&skin_partition_fixture::original()).unwrap();
    let (positions, indices) = glb.primitive_geometry(0, 0).unwrap();
    let source = [0, 1, 3, 0, 1, 3].map(VertexSource::Original);
    let points = [Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z, Vec3::X + Vec3::Z, Vec3::Y + Vec3::Z];
    glb.replace_mesh_topology(0, 0, &[PrimitiveTopologyEdit {
        primitive: 0, expected_positions: &positions, expected_indices: &indices,
        vertices: &source, positions: &points, indices: &[0, 2, 1, 3, 4, 5],
    }]).unwrap();
    let before = glb.encode().unwrap();
    let (mut app, _, node, _) = waiting_app();
    ready(&mut app);
    let state = app.world().resource::<MeshEditState>();
    let Some(EditTarget::Native(target)) = &state.target else { unreachable!() };
    let origin = target.origin.clone();
    // 蒙皮夹具的节点号属于自己的 GLB，主场景里的摆放节点只提供本次输入的世界变换。
    let actor_node = 0;
    let world = target.world;
    let load = |doc: &GlbStructure| {
        let data = read_editable_geometry(doc, actor_node, &AtomicBool::new(false)).unwrap();
        NativeSource::from_parts(origin.clone(), actor_node, world, data, &Default::default()).unwrap()
    };
    let (native, mesh) = load(&GlbStructure::from_bytes(&before).unwrap());
    assert_eq!((mesh.faces().len(), mesh.edges().len()), (2, 6));
    {
        // 夹具只提供已读回的来源。扩选、桥接及候选生成走真实输入与有界任务。
        let mut state = app.world_mut().resource_mut::<MeshEditState>();
        let Some(EditTarget::Native(target)) = state.target.as_mut() else { unreachable!() };
        target.source = Some(Arc::new(native));
        state.kind = MeshElementKind::Edge;
        state.selected = (0..2).map(|face| (0..6).find(|&e| mesh.edge_faces(e).next() == Some(face)).unwrap()).collect();
        state.world_mesh = Some(mesh);
    }
    tests::run_mesh_action(&mut app, node, MeshEditAction::SelectLoop { ring: false });
    assert_eq!(app.world().resource::<MeshEditState>().selected, MeshSelection::all(6));
    tests::preview_shape(&mut app, node, ShapeEdit::Bridge);
    let state = app.world().resource::<MeshEditState>();
    let movement = state.movement.as_ref().unwrap();
    let MeshDraft { source, change: Some(super::super::types::NativeChange::Topology(result)), .. } = &movement.preview
        else { panic!("桥接必须产生完整原生拓扑预览") };
    // 无窗口夹具不伪造显示回执。用与文件提交相同的 GLB 写入器验证候选，重新解码检查连通性。
    assert!(crate::authoring::source_glbs::apply_topology(&mut glb, source.node, source.mesh, result, &AtomicBool::new(false)).unwrap());
    let saved = glb.encode().unwrap();
    GlbStructure::verify_mesh_geometry_transition(&before, &saved, actor_node).unwrap();
    let (source, closed) = load(&GlbStructure::from_bytes(&saved).unwrap());
    assert!(!source.editing.stale);
    assert_eq!((closed.vertices.len(), closed.edges().len(), closed.faces().len()), (6, 9, 5));
    assert_eq!(closed.faces().iter().filter(|f| f.indices().len() == 4).count(), 3);
    assert_eq!(closed.source_faces().len(), 8);
    assert!((0..9).all(|e| closed.edge_faces(e).count() == 2));
    let parsed = bevy::gltf::gltf::Gltf::from_slice(&saved).unwrap();
    let actor = parsed.nodes().nth(actor_node).unwrap();
    assert_eq!(actor.skin().unwrap().joints().count(), 2);
    let primitive = actor.mesh().unwrap().primitives().next().unwrap();
    let reader = primitive.reader(|_| parsed.blob.as_deref());
    let count = reader.read_positions().unwrap().count();
    assert!(reader.read_joints(0).unwrap().into_u16().eq((0..count).map(|_| [0; 4])));
    assert!(reader.read_weights(0).unwrap().into_f32().eq((0..count).map(|_| [1., 0., 0., 0.])));

    tests::run_mesh_action(&mut app, node, MeshEditAction::Cancel);
    assert_eq!(app.world().resource::<MeshEditState>().selected, MeshSelection::all(6));
    assert_no_extra_history(&app);
}

#[test]
fn pending_entry_rechecks_the_same_instance_after_its_pose_is_restored() {
    use crate::ui::asset_preview::morph_author::install_base_mesh_sync;
    use feathrise_editor_animation_model::{host::AnimationHost, resources::AnimationEditorState};

    let (mut app, _, node, _) = waiting_app();
    app.init_resource::<AnimationHost>().init_resource::<AnimationEditorState>();
    install_base_mesh_sync(&mut app);
    let mut entry = app.world().resource::<MeshEditState>().native_scene_base().unwrap();
    let restored = entry.world;
    tests::run_mesh_action(&mut app, node, MeshEditAction::Toggle);
    entry.world = Mat4::from_translation(Vec3::X);
    app.world_mut().resource_mut::<MeshEditState>().pending_entry = Some((EntrySource::Scene(entry), ViewportMode::Select));
    app.world_mut().resource_mut::<AnimationEditorState>().playing = true;

    // 退出后会撤回原投影，实例可能隔几帧才重新解析。等待的每一帧都必须留住原请求。
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        fixture::step(&mut app, node, Vec2::ZERO);
        let pending = app.world().resource::<MeshEditState>().pending_scene_entry().unwrap();
        if pending.world == restored { break; }
        assert!(Instant::now() < deadline, "未取回同一实例的实际姿态，{:?}，{}",
            app.world().resource::<ProjectionStep>().last, app.world().resource::<SceneEditorState>().status);
    }
    assert!(!app.world().resource::<MeshEditState>().active(), "投影尚未准备好时不能进入");
    assert!(app.world().resource::<AnimationHost>().geometry_owns_viewport);
    assert!(!app.world().resource::<AnimationEditorState>().playing);

    app.world_mut().resource_mut::<ProjectionStep>().replaced_root = true;
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(app.world().resource::<MeshEditState>().pending_scene_entry().is_none(),
        "换了实例不能沿用先前的进入意图");
    assert!(!app.world().resource::<AnimationHost>().geometry_owns_viewport);
    assert!(!app.world().resource::<AnimationEditorState>().playing);
}

#[test]
fn native_modeling_keeps_default_morph_and_does_not_modify_playback_bank() {
    use bevy::mesh::morph::MorphWeights;
    use crate::ui::asset_preview::morph_author::install_base_mesh_sync;
    use feathrise_editor_animation_model::{host::AnimationHost, resources::AnimationEditorState};

    let (mut app, root, node, _) = waiting_app();
    app.init_resource::<AnimationHost>().init_resource::<AnimationEditorState>();
    install_base_mesh_sync(&mut app);
    app.world_mut().entity_mut(root).insert(MorphWeights::new(vec![0.5], None).unwrap());
    let bank = app.world_mut().spawn(MorphWeights::new(vec![0.9], None).unwrap()).id();
    app.world_mut().resource_mut::<AnimationEditorState>().playing = true;

    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(app.world().resource::<AnimationHost>().geometry_owns_viewport);
    assert!(!app.world().resource::<AnimationEditorState>().playing);
    assert_eq!(app.world().get::<MorphWeights>(root).unwrap().weights(), &[0.5]);
    assert_eq!(app.world().get::<MorphWeights>(bank).unwrap().weights(), &[0.9]);

    // 进入夹具的 Tab 仍处于按住状态；先经过真实释放帧，下一次按下才能退出。
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::Tab);
    fixture::step(&mut app, node, Vec2::ZERO);
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Tab);
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(!app.world().resource::<MeshEditState>().active());
    assert!(!app.world().resource::<AnimationHost>().geometry_owns_viewport);
    assert!(!app.world().resource::<AnimationEditorState>().playing);
    assert_eq!(app.world().get::<MorphWeights>(root).unwrap().weights(), &[0.5]);
    assert_eq!(app.world().get::<MorphWeights>(bank).unwrap().weights(), &[0.9]);
}

#[test]
fn real_mesh_gesture_keeps_mouse_guard_until_its_release_edge() {
    use crate::resources::SceneEditorNumericScrubMouseGuard;

    let (mut app, _, node, _) = waiting_app();
    // 真实输入夹具已按正式顺序安装公共鼠标门，不能重复推进它。
    start(&mut app, node, Vec2::new(-0.1, -0.1));
    assert!(app.world().resource::<SceneEditorNumericScrubMouseGuard>().blocked());
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
    fixture::step(&mut app, node, Vec2::ZERO);
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape);
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(!app.world().resource::<MeshEditState>().moving());
    assert!(app.world().resource::<SceneEditorNumericScrubMouseGuard>().blocked(),
        "取消后仍持有的鼠标不能穿透到标签按钮");
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(app.world().resource::<SceneEditorNumericScrubMouseGuard>().blocked(), "松键边沿仍须被捕获");
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(!app.world().resource::<SceneEditorNumericScrubMouseGuard>().blocked(), "静默帧后应归还鼠标");
}

#[test]
fn changing_source_cancels_the_pending_entry_without_publishing_it() {
    let (mut app, _, node, _) = waiting_app();
    let before = tests::current(&app).clone();
    let ticket = app.world_mut().resource_scope(|world, mut state: Mut<MeshEditState>| {
        state.load_document(world.resource::<EditorAuthoringSession>(),
            Some(world.resource::<crate::ui::asset_preview::DocumentState>()), None).unwrap();
        state.jobs.ticket()
    });
    app.world_mut().resource_mut::<crate::ui::gltf_browser::EditorGltfBrowserState>()
        .select_indexed_test_placement("another-source", 0, 4);
    fixture::step(&mut app, node, Vec2::ZERO);
    let state = app.world().resource::<MeshEditState>();
    assert!(!state.active());
    assert!(state.jobs.waiting().is_none(), "换源必须取消旧的后台准备");
    assert_ne!(state.jobs.ticket(), ticket, "迟到结果不能采用旧票据");
    assert!(state.releasing_mouse(), "退出仍须保留释放边沿");
    assert_eq!(tests::current(&app), &before);
    assert_no_extra_history(&app);
}

fn pickable_edges(app: &App) -> Vec<(usize, Vec2)> {
    let camera = fixture::camera(app);
    let state = app.world().resource::<MeshEditState>();
    let mesh = state.world_mesh.as_ref().unwrap();
    (0..mesh.count(MeshElementKind::Edge)).filter_map(|index| {
        let cursor = camera.project(mesh.visible_representative(MeshElementKind::Edge, index, *camera)?)?;
        ((OPERATIONS.input.pick)(&mesh, MeshElementKind::Edge, *camera, cursor, None) == Some(index)).then_some((index, cursor))
    }).collect()
}

fn prepare_edge_pick(app: &mut App, node: Entity, selected: MeshSelection) -> Vec<(usize, Vec2)> {
    let edges = pickable_edges(app);
    assert!(!edges.is_empty(), "夹具需要可由真实视口拾取的边");
    {
        let mut state = app.world_mut().resource_mut::<MeshEditState>();
        state.kind = MeshElementKind::Edge;
        state.tool = ViewportMode::Select;
        state.selected = selected;
    }
    fixture::step(app, node, Vec2::ZERO); // 归还进入编辑时的鼠标释放。
    edges
}

#[test]
fn waiting_start_keeps_origin_constraint_and_confirmed_cursor() {
    let (mut app, _, node, _) = waiting_app();
    let initial = Vec2::new(-0.1, -0.1);
    let confirmed = Vec2::new(0.05, 0.02);
    start(&mut app, node, initial);
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::KeyX);
    fixture::step(&mut app, node, Vec2::ZERO);
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Enter);
    fixture::step(&mut app, node, confirmed);
    fixture::step(&mut app, node, Vec2::new(0.2, 0.2));
    let movement = app.world().resource::<MeshEditState>().movement.as_ref().unwrap();
    let queued = movement.gesture.confirmation.unwrap();
    assert_eq!(queued.cursor, Some(confirmed));
    assert_eq!(movement.gesture.constraint, MoveConstraint::X);
    assert_no_extra_history(&app);

    ready(&mut app);
    fixture::step(&mut app, node, Vec2::new(0.3, 0.3));
    let movement = app.world().resource::<MeshEditState>().movement.as_ref().unwrap();
    assert!(movement.waiting_source.is_none());
    assert_eq!(movement.gesture.start_cursor, Some(initial));
    assert_eq!(movement.gesture.last_input.map(|input| input.0), Some(confirmed));
    assert!(movement.gesture.confirm_pending, "确认应等待对应的真实候选，不能直接提交旧网格");
    assert_no_extra_history(&app);
}

#[test]
fn waiting_start_cancels_on_escape_focus_source_selection_or_camera_change() {
    for cause in 0..8 {
        let (mut app, _, node, window) = waiting_app();
        let before = tests::current(&app).clone();
        start(&mut app, node, Vec2::ZERO);
        match cause {
            0 => app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape),
            1 => app.world_mut().get_mut::<Window>(window).unwrap().focused = false,
            2 => app.world_mut().resource_mut::<ProjectionStep>().changed_source = true,
            3 => app.world_mut().resource_mut::<MeshEditState>().selected = MeshSelection::single(0),
            4 => app.world_mut().resource_mut::<ProjectionStep>().pause = Some(Projection::Canvas),
            5 => app.world_mut().get_mut::<ComputedNode>(node).unwrap().size += Vec2::X * 100.0,
            6 => app.world_mut().resource_mut::<MeshEditState>().request = Some(MeshEditAction::Tool(ViewportMode::Rotate)),
            _ => app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Digit2),
        }
        fixture::step(&mut app, node, Vec2::new(0.1, 0.1));
        let state = app.world().resource::<MeshEditState>();
        assert!(state.movement.is_none(), "取消原因 {cause} 未撤销意图");
        if cause == 6 { assert_eq!(state.tool, ViewportMode::Rotate, "不能吞掉新工具请求"); }
        if cause == 7 { assert_eq!(state.kind, MeshElementKind::Edge, "不能吞掉新选择模式"); }
        assert_eq!(tests::current(&app), &before);
        assert_no_extra_history(&app);
    }
}

#[derive(Resource)]
struct RealWrite { mesh: Handle<Mesh>, enabled: bool }

fn write_mesh_before_input(mut meshes: ResMut<Assets<Mesh>>, mut write: ResMut<RealWrite>) {
    if write.enabled {
        meshes.get_mut(&write.mesh).unwrap().insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[2.0, 0.0, 0.0]; 3]);
        write.enabled = false;
    }
}

#[test]
fn real_preupdate_asset_write_keeps_g_until_postupdate_flush() {
    let (mut app, _, node, _) = waiting_app();
    ready(&mut app);
    let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(Mesh::from(Cuboid::default()));
    app.insert_resource(RealWrite { mesh, enabled: false })
        .add_systems(PreUpdate, write_mesh_before_input);
    // 模拟另一同源实例加载导致的全局资源写入，不把这份无关 Mesh 认成当前来源。
    fixture::step(&mut app, node, Vec2::ZERO); // 真实 AssetEventSystems 先收口初始 Added。
    assert_eq!(app.world().resource::<ProjectionStep>().last, Some(Projection::Assets));
    app.world_mut().resource_mut::<RealWrite>().enabled = true;
    start(&mut app, node, Vec2::new(-0.05, 0.0));
    assert!(app.world().resource::<MeshEditState>().movement.as_ref().unwrap().waiting_source.is_some());
    fixture::step(&mut app, node, Vec2::new(0.04, 0.0));
    let movement = app.world().resource::<MeshEditState>().movement.as_ref().unwrap();
    assert!(movement.waiting_source.is_none(), "PostUpdate 实际冲刷后必须恢复原手势");
    assert_eq!(movement.gesture.start_cursor, Some(Vec2::new(-0.05, 0.0)));
    assert_eq!(movement.gesture.last_input.map(|input| input.0), Some(Vec2::new(0.04, 0.0)));
}

#[test]
fn real_preupdate_asset_write_must_not_swallow_an_edge_click() {
    let (mut app, _, node, _) = waiting_app();
    ready(&mut app);
    let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(Mesh::from(Cuboid::default()));
    app.insert_resource(RealWrite { mesh, enabled: false })
        .add_systems(PreUpdate, write_mesh_before_input);
    for _ in 0..3 { fixture::step(&mut app, node, Vec2::ZERO); }
    assert_eq!(app.world().resource::<ProjectionStep>().last, Some(Projection::Ready));
    let (edge, cursor) = prepare_edge_pick(&mut app, node, MeshSelection::default())[0];
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
    fixture::step(&mut app, node, cursor);
    assert!(app.world().resource::<MeshEditState>().selected.contains(edge), "先确认同一坐标在就绪时确实命中边");
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
    fixture::step(&mut app, node, cursor);
    app.world_mut().resource_mut::<MeshEditState>().selected = MeshSelection::default();

    // 另一实例在 PreUpdate 写入 Mesh；真实按下发生在收口之前，下一帧才执行鼠标释放。
    app.world_mut().resource_mut::<RealWrite>().enabled = true;
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
    fixture::step(&mut app, node, cursor);
    assert_eq!(app.world().resource::<ProjectionStep>().last, Some(Projection::Assets));
    assert_eq!(app.world().resource::<MeshEditState>().selected_count(), 0, "未核对来源前不能提前改变选区");
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
    fixture::step(&mut app, node, cursor);
    assert_eq!(app.world().resource::<ProjectionStep>().last, Some(Projection::Ready));
    assert!(app.world().resource::<MeshEditState>().selected.contains(edge), "同版来源收口后不能吞掉实际边选择");
}

#[test]
fn scene_mesh_receipt_survives_focus_loss_without_unlocking_another_commit() {
    use crate::ui::scene_source_glb::SourceGlbReceipt;
    let (mut app, _, node, window) = waiting_app();
    ready(&mut app);
    let id = SourceGlbReceipt::next_id();
    if let Some(EditTarget::Native(target)) = app.world_mut().resource_mut::<MeshEditState>().target.as_mut() {
        target.pending_commit = Some(PendingCommit {
            receipt: CommitReceipt::Scene { request: Some(id), expected: Default::default() },
            selection: SelectionTransfer::Elements(MeshElementKind::Edge, MeshSelection::single(1)),
        });
    }
    app.world_mut().get_mut::<Window>(window).unwrap().focused = false;
    app.world_mut().write_message(SourceGlbReceipt { id: SourceGlbReceipt::next_id(), result: Ok(true) });
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(app.world().resource::<MeshEditState>().committing(), "其他操作的回执不能结束本笔确认");
    assert!(!app.world().resource::<MeshEditState>().input_ready(), "在途事务仍持有旧网格，不能提前接收下一笔输入");
    app.world_mut().write_message(SourceGlbReceipt { id, result: Err("来源已替换".into()) });
    // 跨过 Bevy 消息的保留期，再恢复焦点。不能把拒绝的选区带到下一笔操作。
    for _ in 0..4 {
        fixture::step(&mut app, node, Vec2::ZERO);
        assert!(!app.world().get::<Window>(window).unwrap().focused);
        app.world_mut().resource_mut::<Messages<SourceGlbReceipt>>().update();
    }
    assert!(app.world().resource::<Messages<SourceGlbReceipt>>().is_empty());
    app.world_mut().get_mut::<Window>(window).unwrap().focused = true;
    fixture::step(&mut app, node, Vec2::ZERO);
    let state = app.world().resource::<MeshEditState>();
    assert!(!state.committing());
    assert!(matches!(&state.target, Some(EditTarget::Native(t)) if t.pending_commit.is_none()));
    assert!(app.world().resource::<SceneEditorState>().status.contains("来源已替换"));
}

#[test]
fn scene_noop_and_stale_success_discard_the_entire_transfer() {
    use crate::ui::scene_source_glb::SourceGlbReceipt;
    let (mut app, _, node, _) = waiting_app();
    ready(&mut app);
    let kind = app.world().resource::<MeshEditState>().kind;
    let selected = app.world().resource::<MeshEditState>().selected.clone();
    for changed in [false, true] {
        let id = SourceGlbReceipt::next_id();
        let mut state = app.world_mut().resource_mut::<MeshEditState>();
        let Some(EditTarget::Native(target)) = state.target.as_mut() else { unreachable!() };
        let NativeOrigin::Scene { edits, .. } = &target.origin else { unreachable!() };
        // 成功回执抵达时已不是这笔提交的草稿；空操作即使仍在同一版也不能迁移选区。
        let expected = if changed { Default::default() } else { edits.clone() };
        target.pending_commit = Some(PendingCommit {
            receipt: CommitReceipt::Scene { request: Some(id), expected },
            selection: SelectionTransfer::Elements(MeshElementKind::Edge, MeshSelection::single(1)),
        });
        app.world_mut().write_message(SourceGlbReceipt { id, result: Ok(changed) });
        fixture::step(&mut app, node, Vec2::ZERO);
        let state = app.world().resource::<MeshEditState>();
        assert!(matches!(&state.target, Some(EditTarget::Native(t)) if t.pending_commit.is_none()));
        assert_eq!(state.kind, kind);
        assert_eq!(state.selected, selected);
        assert!(state.jobs.waiting().is_none());
    }
}

fn click(app: &mut App, node: Entity, cursor: Vec2) {
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
    fixture::step(app, node, cursor);
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
    fixture::step(app, node, cursor);
}

#[test]
fn queued_edge_click_then_transform_uses_the_clicked_edge() {
    for (key, ready_before_key) in [(KeyCode::KeyG, true), (KeyCode::KeyG, false),
        (KeyCode::KeyR, false), (KeyCode::KeyS, false)] {
        let (mut app, _, node, _) = waiting_app();
        let edges = prepare_edge_pick(&mut app, node, MeshSelection::default());
        let (edge, cursor) = edges[0];
        let old = edges[1].0;
        app.world_mut().resource_mut::<MeshEditState>().selected = MeshSelection::single(old);
        click(&mut app, node, cursor);
        assert!(app.world().resource::<MeshEditState>().waiting_pick.is_some());
        if ready_before_key { ready(&mut app); }
        // R 从轴心启动会等到第一次离开轴心才确定方向，这里用偏离轴心的实际按键位置。
        let start = cursor + Vec2::Y * 0.08;
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(key);
        fixture::step(&mut app, node, start);
        if !ready_before_key {
            assert!(app.world().resource::<MeshEditState>().selected.contains(old));
            ready(&mut app);
        }
        fixture::step(&mut app, node, start + Vec2::X * 0.04);
        let state = app.world().resource::<MeshEditState>();
        let movement = state.movement.as_ref().unwrap();
        assert_eq!(movement.gesture.selected_elements, MeshSelection::single(edge));
        let mesh = state.world_mesh.as_ref().unwrap();
        assert_eq!(movement.gesture.selected_vertices, mesh.selected_vertices(state.kind, &movement.gesture.selected_elements));
        assert_eq!(state.selected, movement.gesture.selected_elements);
        assert_eq!(movement.gesture.start_cursor, Some(start));
        assert!(state.waiting_pick.is_none());
    }
}

#[test]
fn same_frame_click_and_g_do_not_treat_the_click_as_confirmation() {
    let (mut app, _, node, _) = waiting_app();
    let (edge, cursor) = prepare_edge_pick(&mut app, node, MeshSelection::default())[0];
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::KeyG);
    click(&mut app, node, cursor);
    let state = app.world().resource::<MeshEditState>();
    assert!(state.selected.is_empty());
    assert!(state.movement.as_ref().unwrap().gesture.confirmation.is_none());
    ready(&mut app);
    fixture::step(&mut app, node, cursor + Vec2::X * 0.03);
    let state = app.world().resource::<MeshEditState>();
    assert_eq!(state.selected, MeshSelection::single(edge));
    assert!(!state.movement.as_ref().unwrap().gesture.confirm_pending);
}

#[test]
fn quick_shift_clicks_then_g_keep_both_edges_and_the_confirmed_cursor() {
    let (mut app, _, node, _) = waiting_app();
    let edges = prepare_edge_pick(&mut app, node, MeshSelection::default());
    let [(a, start), (b, end)] = [edges[0], edges[1]];
    click(&mut app, node, start);
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ShiftLeft);
    click(&mut app, node, end);
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::ShiftLeft);
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::KeyG);
    fixture::step(&mut app, node, end);
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::KeyX);
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Enter);
    let stop = end + Vec2::X * 0.05;
    fixture::step(&mut app, node, stop);
    assert!(app.world().resource::<MeshEditState>().selected.is_empty());
    ready(&mut app);
    fixture::step(&mut app, node, Vec2::ZERO);
    let state = app.world().resource::<MeshEditState>();
    let movement = state.movement.as_ref().unwrap();
    assert_eq!(state.selected, [a, b].into_iter().collect::<MeshSelection>());
    assert_eq!(movement.gesture.selected_elements, state.selected);
    assert_eq!(movement.gesture.constraint, MoveConstraint::X);
    assert_eq!(movement.gesture.last_input.unwrap().0, stop);
    assert!(movement.gesture.confirm_pending);
}

#[test]
fn pending_pick_and_move_never_fall_back_to_the_old_selection() {
    for cause in ["空白", "取消", "相机变化", "失焦"] {
        let (mut app, _, node, window) = waiting_app();
        let edges = prepare_edge_pick(&mut app, node, MeshSelection::default());
        let old = MeshSelection::single(edges[1].0);
        app.world_mut().resource_mut::<MeshEditState>().selected = old.clone();
        let cursor = if cause == "空白" { Vec2::splat(0.48) } else { edges[0].1 };
        click(&mut app, node, cursor);
        if cause == "相机变化" { app.world_mut().get_mut::<ComputedNode>(node).unwrap().size.x += 100.0; }
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::KeyG);
        fixture::step(&mut app, node, cursor);
        if cause == "取消" { app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape); }
        if cause == "失焦" { app.world_mut().get_mut::<Window>(window).unwrap().focused = false; }
        ready(&mut app);
        fixture::step(&mut app, node, cursor);
        app.world_mut().get_mut::<Window>(window).unwrap().focused = true;
        fixture::step(&mut app, node, cursor + Vec2::X * 0.01);
        let state = app.world().resource::<MeshEditState>();
        assert!(state.waiting_pick.is_none() && !state.moving(), "{cause}");
        assert_eq!(state.selected, if cause == "空白" { MeshSelection::default() } else { old }, "{cause}");
        assert_no_extra_history(&app);
    }
}

#[test]
fn waiting_edge_pick_keeps_shift_and_rejects_obsolete_input() {
    for cause in 0..6 {
        let (mut app, _, node, window) = waiting_app();
        let edges = prepare_edge_pick(&mut app, node, MeshSelection::default());
        let (edge, cursor) = edges[0];
        if cause == 0 { app.world_mut().resource_mut::<MeshEditState>().selected = MeshSelection::single(edge); }
        if cause == 0 { app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ShiftLeft); }
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
        fixture::step(&mut app, node, cursor);
        assert!(app.world().resource::<MeshEditState>().waiting_pick.is_some());
        assert_eq!(app.world().resource::<MeshEditState>().selected_count(), usize::from(cause == 0));
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
        if cause == 0 { app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::ShiftLeft); }
        fixture::step(&mut app, node, cursor);
        match cause {
            0 => ready(&mut app),
            1 => app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape),
            2 => app.world_mut().get_mut::<Window>(window).unwrap().focused = false,
            3 => app.world_mut().resource_mut::<ProjectionStep>().changed_source = true,
            4 => app.world_mut().get_mut::<ComputedNode>(node).unwrap().size += Vec2::X * 100.0,
            _ => app.world_mut().resource_mut::<MeshEditState>().request = Some(MeshEditAction::Tool(ViewportMode::Rotate)),
        }
        fixture::step(&mut app, node, cursor);
        let state = app.world().resource::<MeshEditState>();
        assert!(state.waiting_pick.is_none(), "原因 {cause} 未撤销或完成拾取");
        assert_eq!(state.selected_count(), 0, "原因 {cause} 不得采用过期选择");
        if cause == 5 { assert_eq!(state.tool, ViewportMode::Rotate); }
    }
}

fn prepare_handle(app: &mut App, node: Entity) -> Vec2 {
    let edge = pickable_edges(app)[0].0;
    let camera = fixture::camera(app);
    let cursor = {
        let mut state = app.world_mut().resource_mut::<MeshEditState>();
        state.kind = MeshElementKind::Edge;
        state.tool = ViewportMode::Move;
        state.selected = MeshSelection::single(edge);
        let mesh = state.world_mesh.as_ref().unwrap().clone();
        let origin = state.selection_origin(&mesh).unwrap();
        let length = camera.handle_length(origin).unwrap();
        [Vec3::X, Vec3::Y, Vec3::Z].into_iter().find_map(|axis| {
            let cursor = camera.project(origin + axis * length * 0.7)?;
            pick_placement_handle(state.transform_handles(), camera, origin, Mat3::IDENTITY,
                cursor, false, false, true).map(|_| cursor)
        }).expect("夹具需要可拾取的真实变换手柄")
    };
    fixture::step(app, node, cursor);
    cursor
}

#[test]
fn waiting_handle_release_and_escape_do_not_publish_a_transform() {
    let (mut app, _, node, _) = waiting_app();
    let cursor = prepare_handle(&mut app, node);
    let before = tests::current(&app).clone();
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
    fixture::step(&mut app, node, cursor);
    let movement = app.world().resource::<MeshEditState>().movement.as_ref().unwrap();
    assert!(movement.gesture.dragging && movement.waiting_source.is_some());
    assert!(movement.gesture.confirmation.is_none());
    let released = cursor + Vec2::splat(0.01);
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
    fixture::step(&mut app, node, released);
    let movement = app.world().resource::<MeshEditState>().movement.as_ref().unwrap();
    assert_eq!(movement.gesture.confirmation.unwrap().cursor, Some(released));
    fixture::step(&mut app, node, released); // 释放后的安静帧不能丢失已排队的确认。
    assert!(app.world().resource::<MeshEditState>().movement.is_some());
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape);
    fixture::step(&mut app, node, released);
    assert!(app.world().resource::<MeshEditState>().movement.is_none());
    assert_eq!(tests::current(&app), &before);
    assert_no_extra_history(&app);
}

#[test]
fn waiting_handle_release_resumes_with_its_original_cursor() {
    let (mut app, _, node, _) = waiting_app();
    let cursor = prepare_handle(&mut app, node);
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
    fixture::step(&mut app, node, cursor);
    let released = cursor + Vec2::splat(0.01);
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
    fixture::step(&mut app, node, released);
    ready(&mut app);
    fixture::step(&mut app, node, released + Vec2::splat(0.02));
    let movement = app.world().resource::<MeshEditState>().movement.as_ref().unwrap();
    assert!(movement.waiting_source.is_none());
    assert_eq!(movement.gesture.start_cursor, Some(cursor));
    assert_eq!(movement.gesture.last_input.map(|input| input.0), Some(released));
    assert!(movement.gesture.confirm_pending, "释放应等待对应预览，不能采用更晚鼠标位置");
}

#[test]
fn released_handle_defers_exit_close_and_save_until_its_exact_edit_arrives() {
    for (same_frame, key) in [true, false].into_iter().flat_map(|same| [KeyCode::Tab, KeyCode::F12, KeyCode::KeyS].map(|key| (same, key))) {
        let (mut app, _, node, _) = waiting_app();
        let cursor = prepare_handle(&mut app, node);
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
        fixture::step(&mut app, node, cursor);
        let released = cursor + Vec2::splat(0.017);
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
        if !same_frame { fixture::step(&mut app, node, released); }
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.release(KeyCode::Tab); // 进入夹具时按下的 Tab 仍处于按住状态，退出需要新的按下边沿。
        if key == KeyCode::KeyS { keys.press(KeyCode::ControlLeft); }
        keys.press(key);
        fixture::step(&mut app, node, released);
        let state = app.world().resource::<MeshEditState>();
        assert!(state.confirming() && !state.committing(), "{key:?}");
        let editor = app.world().resource::<SceneEditorState>();
        assert!(!editor.save_requested && !editor.close_requested);
        assert_no_extra_history(&app);

        // 真正收口后等历史采用。保存请求发出后测试环境没有落盘系统，不能再等重新载入。
        ready(&mut app);
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.world().resource::<MeshEditState>().confirming() {
            assert!(Instant::now() < deadline, "{key:?} {}", app.world().resource::<SceneEditorState>().status);
            fixture::step(&mut app, node, cursor);
            std::thread::yield_now();
        }
        let editor = app.world().resource::<SceneEditorState>();
        assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 2, "{key:?} {}", editor.status);
        assert_eq!(editor.save_requested, key == KeyCode::KeyS);
        assert_eq!(editor.close_requested, key == KeyCode::F12);
        assert_eq!(app.world().resource::<MeshEditState>().active(), key == KeyCode::KeyS, "{key:?} 同帧={same_frame} {}", editor.status);
    }
}

#[test]
fn escape_during_delayed_confirmation_drops_the_deferred_save() {
    let (mut app, _, node, _) = waiting_app();
    start(&mut app, node, Vec2::ZERO);
    for key in [KeyCode::Enter, KeyCode::KeyS, KeyCode::Escape] {
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        if key == KeyCode::KeyS { keys.press(KeyCode::ControlLeft); }
        keys.press(key);
        fixture::step(&mut app, node, Vec2::splat(0.02));
    }
    ready(&mut app);
    fixture::step(&mut app, node, Vec2::ZERO);
    assert_no_extra_history(&app);
    assert!(app.world().resource::<MeshEditState>().after_confirmation.is_none());
    assert!(!app.world().resource::<SceneEditorState>().save_requested);
}

#[test]
fn losing_the_original_primitive_releases_only_the_owned_preview() {
    use crate::ui::scene_source_glb::SceneProjection;
    for change in 0..3 {
        let (mut app, _, node, _) = waiting_app();
        ready(&mut app);
        app.world_mut().resource_mut::<MeshEditState>().request = Some(MeshEditAction::Move);
        fixture::step(&mut app, node, Vec2::ZERO);
        let cursor = Vec2::new(0.025, 0.);
        let deadline = Instant::now() + Duration::from_secs(5);
        let (owner, group, original, candidate) = loop {
            fixture::step(&mut app, node, cursor);
            if let Some(found) = app.world().resource::<SceneProjection>().projected_entities() { break found; }
            assert!(Instant::now() < deadline, "{}", app.world().resource::<SceneEditorState>().status);
            std::thread::yield_now();
        };
        let other = app.world_mut().spawn_empty().id();
        match change {
            1 => assert!(app.world_mut().despawn(original)),
            2 => { app.world_mut().entity_mut(original).insert(ChildOf(other)); }
            _ => {}
        }
        assert!(app.world().get_entity(owner).is_ok());
        app.world_mut().resource_mut::<MeshEditState>().request = Some(MeshEditAction::Toggle);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            fixture::step(&mut app, node, cursor);
            if !app.world().resource::<MeshEditState>().active()
                && !app.world().resource::<SceneProjection>().projection_retiring()
                && app.world().get_entity(candidate).is_err() && app.world().get_entity(group).is_err() { break; }
            assert!(Instant::now() < deadline, "退出后未回收，变化 {change}，{}", app.world().resource::<SceneEditorState>().status);
            std::thread::yield_now();
        }
        if change != 1 {
            assert_eq!(app.world().get::<ChildOf>(original).unwrap().parent(), if change == 2 { other } else { owner });
        }
        assert_no_extra_history(&app);
    }
}
