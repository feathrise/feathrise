//! 资源事件尚未收口时，公共网格输入保留真实手势起点和确认，不放宽来源校验。

use super::*;
use crate::{
    authoring::source_glbs::SourceGlbTarget,
    ui::scene_context_menu::{SceneObjectKey, SceneObjectTarget},
    viewport::placement_move::interaction_tests as fixture,
};
use super::super::tests;

fn waiting_app() -> (App, Entity, Entity, Entity) {
    let (mut app, root, node) = tests::app();
    app.add_message::<crate::ui::scene_source_glb::SourceGlbReceipt>();
    let window = app.world_mut().spawn((Window { focused: true, ..default() },
        bevy::window::PrimaryWindow)).id();
    tests::enter(&mut app, node);
    let record = tests::current(&app).clone();
    let session = app.world().resource::<EditorAuthoringSession>();
    let draft = session.draft.as_ref().unwrap();
    let origin = NativeOrigin::Scene {
        object: SceneObjectTarget { scene_id: draft.scene_id.clone(), revision: session.revision,
            key: SceneObjectKey::Placement { index: 0, id: record.id.clone(), mesh: None },
            name: "来源".into(), hidden: false, locked: false, copyable: true },
        source: SourceGlbTarget { path: "gltf/source.glb".into(), node: None, world: Mat4::IDENTITY },
        edits: draft.source_glb_edits.clone(), hash: "frozen".into(),
    };
    let frame = NativeFrame { origin: origin.clone(), root, node: 0, entity: root, world: Mat4::IDENTITY,
        busy: false, ready: false, base_ready: false, waiting_for_assets: true, base_error: None };
    // 场景引用 GLB 的等待测试也要有真实源角映射。小网格同帧就能产出位置，
    // 必须证明后续等待的是显示回执，而非仅因后台任务还没算完。
    let mut state = app.world_mut().resource_mut::<MeshEditState>();
    let cube = state.world_mesh.as_ref().unwrap();
    let indices = (0..cube.faces().len()).flat_map(|face| cube.face_triangles(face).unwrap())
        .flatten().map(|&index| index as u32).collect();
    let (native, mesh) = super::super::native_source::NativeSource::from_parts(origin.clone(), 0, Mat4::IDENTITY,
        (0, vec![(cube.vertices.clone(), indices)], vec![None], Default::default())).unwrap();
    state.world_mesh = Some(mesh);
    state.target = Some(EditTarget::Native(NativeTarget {
        origin, root, node: 0, entity: root, world: Mat4::IDENTITY, source: Some(Arc::new(native)),
        pending_commit: None,
    }));
    app.insert_resource(TestSceneFrame(frame));
    (app, root, node, window)
}

fn start(app: &mut App, node: Entity, point: Vec2) {
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::KeyG);
    fixture::step(app, node, point);
    let state = app.world().resource::<MeshEditState>();
    let movement = state.movement.as_ref().expect("等待资产时必须保留 G 手势");
    assert!(movement.waiting_source.is_some());
    assert_eq!(movement.start_cursor, Some(point));
    assert!(state.jobs.waiting().is_none(), "未收口前不能计算或发布候选");
}

fn ready(app: &mut App) {
    let mut frame = app.world_mut().resource_mut::<TestSceneFrame>();
    frame.0.ready = true;
    frame.0.base_ready = true;
    frame.0.waiting_for_assets = false;
}

#[test]
fn scene_revision_refreshes_the_requested_projection_even_when_the_glb_is_unchanged() {
    let (mut app, _, node, _) = waiting_app();
    let expected = {
        let mut frame = app.world_mut().resource_mut::<TestSceneFrame>();
        let NativeOrigin::Scene { object, .. } = &mut frame.0.origin else { unreachable!() };
        object.revision += 1;
        frame.0.waiting_for_assets = false;
        frame.0.clone()
    };
    let previous = app.world().resource::<MeshEditState>().native_scene_base().unwrap();
    assert!(!expected.matches_scene_entry(&previous));
    fixture::step(&mut app, node, Vec2::ZERO);
    let state = app.world().resource::<MeshEditState>();
    let requested = state.native_scene_base().unwrap();
    assert!(expected.matches_scene_entry(&requested), "输入等待的版本必须和投影准备的版本一致");
    assert!(matches!(state.jobs.waiting(), Some(JobKind::Enter)));
    assert!(state.movement.is_none());
}

#[test]
fn failed_scene_projection_keeps_the_cause_and_allows_exit() {
    let (mut app, _, node, _) = waiting_app();
    let mut frame = app.world_mut().resource_mut::<TestSceneFrame>();
    frame.0.waiting_for_assets = false;
    frame.0.base_error = Some("显示网格与源文件不一致".into());
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(app.world().resource::<SceneEditorState>().status.contains("显示网格与源文件不一致"));
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::Tab);
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Tab);
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(!app.world().resource::<MeshEditState>().active());
    assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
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
    let frame = app.world().resource::<TestSceneFrame>().0.clone();
    let load = |doc: &GlbStructure| {
        let data = read_editable_geometry(doc, frame.node, &AtomicBool::new(false)).unwrap();
        NativeSource::from_parts(frame.origin.clone(), frame.node, frame.world, data).unwrap()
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
    assert!(crate::authoring::source_glbs::apply_topology(&mut glb, source.node, source.mesh, result).unwrap());
    let saved = glb.encode().unwrap();
    GlbStructure::verify_mesh_geometry_transition(&before, &saved, frame.node).unwrap();
    let (source, closed) = load(&GlbStructure::from_bytes(&saved).unwrap());
    assert!(!source.editing.stale);
    assert_eq!((closed.vertices.len(), closed.edges().len(), closed.faces().len()), (6, 9, 5));
    assert_eq!(closed.faces().iter().filter(|f| f.indices().len() == 4).count(), 3);
    assert_eq!(closed.source_faces().len(), 8);
    assert!((0..9).all(|e| closed.edge_faces(e).count() == 2));
    let parsed = bevy::gltf::gltf::Gltf::from_slice(&saved).unwrap();
    let actor = parsed.nodes().nth(frame.node).unwrap();
    assert_eq!(actor.skin().unwrap().joints().count(), 2);
    let primitive = actor.mesh().unwrap().primitives().next().unwrap();
    let reader = primitive.reader(|_| parsed.blob.as_deref());
    let count = reader.read_positions().unwrap().count();
    assert!(reader.read_joints(0).unwrap().into_u16().eq((0..count).map(|_| [0; 4])));
    assert!(reader.read_weights(0).unwrap().into_f32().eq((0..count).map(|_| [1., 0., 0., 0.])));

    tests::run_mesh_action(&mut app, node, MeshEditAction::Cancel);
    assert_eq!(app.world().resource::<MeshEditState>().selected, MeshSelection::all(6));
    assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
}

#[test]
fn pending_entry_rechecks_the_same_instance_after_its_pose_is_restored() {
    use crate::ui::asset_preview::{AssetPreviewState, morph_author::{Tool, install_base_mesh_sync_for_test}};
    use feathrise_editor_animation_model::{host::AnimationHost, resources::AnimationEditorState};

    let (mut app, root, node) = tests::app();
    app.init_resource::<AssetPreviewState>().init_resource::<Tool>()
        .init_resource::<AnimationHost>().init_resource::<AnimationEditorState>();
    install_base_mesh_sync_for_test(&mut app);
    let record = tests::current(&app).clone();
    let session = app.world().resource::<EditorAuthoringSession>();
    let draft = session.draft.as_ref().unwrap();
    let origin = NativeOrigin::Scene {
        object: SceneObjectTarget { scene_id: draft.scene_id.clone(), revision: session.revision,
            key: SceneObjectKey::Placement { index: 0, id: record.id, mesh: None },
            name: "来源".into(), hidden: false, locked: false, copyable: true },
        source: SourceGlbTarget { path: "gltf/source.glb".into(), node: None, world: Mat4::IDENTITY },
        edits: draft.source_glb_edits.clone(), hash: "frozen".into(),
    };
    let frame = NativeFrame { origin, root, node: 0, entity: root, world: Mat4::IDENTITY,
        busy: false, ready: false, base_ready: false, waiting_for_assets: true, base_error: None };
    let mut entry = frame.scene_entry().unwrap();
    entry.world = Mat4::from_translation(Vec3::X);
    app.world_mut().resource_mut::<MeshEditState>().scene_entry = Some((entry, ViewportMode::Select));
    app.world_mut().resource_mut::<AnimationEditorState>().playing = true;
    app.insert_resource(TestSceneFrame(frame));

    fixture::step(&mut app, node, Vec2::ZERO);
    let pending = app.world().resource::<MeshEditState>().pending_scene_entry().unwrap();
    assert_eq!(pending.world, Mat4::IDENTITY, "仅重取该实例已归还的姿态");
    assert!(!app.world().resource::<MeshEditState>().active(), "投影尚未准备好时不能进入");
    assert!(app.world().resource::<AnimationHost>().geometry_owns_viewport);
    assert!(!app.world().resource::<AnimationEditorState>().playing);

    app.world_mut().resource_mut::<TestSceneFrame>().0.root = Entity::PLACEHOLDER;
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(app.world().resource::<MeshEditState>().pending_scene_entry().is_none(),
        "换了实例不能沿用先前的进入意图");
    assert!(!app.world().resource::<AnimationHost>().geometry_owns_viewport);
    assert!(!app.world().resource::<AnimationEditorState>().playing);
}

#[test]
fn native_modeling_keeps_default_morph_and_does_not_modify_playback_bank() {
    use bevy::mesh::morph::MorphWeights;
    use crate::ui::asset_preview::{AssetPreviewState, morph_author::{Tool, install_base_mesh_sync_for_test}};
    use feathrise_editor_animation_model::{host::AnimationHost, resources::AnimationEditorState};

    let (mut app, root, node, _) = waiting_app();
    app.init_resource::<AssetPreviewState>().init_resource::<Tool>()
        .init_resource::<AnimationHost>().init_resource::<AnimationEditorState>();
    install_base_mesh_sync_for_test(&mut app);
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
    let ticket = {
        let mut state = app.world_mut().resource_mut::<MeshEditState>();
        state.start_entry_job_for_test();
        state.jobs.ticket()
    };
    app.world_mut().remove_resource::<TestSceneFrame>();
    app.world_mut().resource_mut::<crate::ui::gltf_browser::EditorGltfBrowserState>()
        .select_indexed_test_placement("another-source", 0, 4);
    fixture::step(&mut app, node, Vec2::ZERO);
    let state = app.world().resource::<MeshEditState>();
    assert!(!state.active());
    assert!(state.jobs.waiting().is_none(), "换源必须取消旧的后台准备");
    assert_ne!(state.jobs.ticket(), ticket, "迟到结果不能采用旧票据");
    assert!(state.releasing_mouse(), "退出仍须保留释放边沿");
    assert_eq!(tests::current(&app), &before);
    assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
}

fn pickable_edges(app: &App) -> Vec<(usize, Vec2)> {
    let camera = fixture::camera(app);
    let state = app.world().resource::<MeshEditState>();
    let mesh = state.world_mesh.as_ref().unwrap();
    (0..mesh.count(MeshElementKind::Edge)).filter_map(|index| {
        let cursor = camera.project(mesh.visible_representative(MeshElementKind::Edge, index, camera)?)?;
        (mesh.pick(MeshElementKind::Edge, camera, cursor) == Some(index)).then_some((index, cursor))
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
    let queued = movement.confirmation.unwrap();
    assert_eq!(queued.cursor, Some(confirmed));
    assert_eq!(movement.constraint, MoveConstraint::X);
    assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());

    ready(&mut app);
    fixture::step(&mut app, node, Vec2::new(0.3, 0.3));
    let movement = app.world().resource::<MeshEditState>().movement.as_ref().unwrap();
    assert!(movement.waiting_source.is_none());
    assert_eq!(movement.start_cursor, Some(initial));
    assert_eq!(movement.last_input.map(|input| input.0), Some(confirmed));
    assert!(movement.confirm_pending, "确认应等待对应的真实候选，不能直接提交旧网格");
    assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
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
            2 => if let NativeOrigin::Scene { hash, .. } = &mut app.world_mut().resource_mut::<TestSceneFrame>().0.origin {
                *hash = "changed".into();
            },
            3 => app.world_mut().resource_mut::<MeshEditState>().selected = MeshSelection::single(0),
            4 => app.world_mut().resource_mut::<TestSceneFrame>().0.waiting_for_assets = false,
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
        assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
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

fn sample_real_asset_barrier(
    meshes: Res<Assets<Mesh>>,
    versions: Res<crate::ui::asset_preview::surface_projection::mesh_asset_versions::MeshAssetVersions>,
    mut frame: ResMut<TestSceneFrame>,
) {
    use bevy::ecs::change_detection::DetectChanges;
    let settled = versions.caught_up(meshes.last_changed());
    frame.0.ready = settled;
    frame.0.base_ready = settled;
    frame.0.waiting_for_assets = !settled;
}

#[test]
fn real_preupdate_asset_write_keeps_g_until_postupdate_flush() {
    use bevy::asset::AssetEventSystems;
    use crate::ui::asset_preview::surface_projection::mesh_asset_versions::{self, MeshAssetVersions};

    let (mut app, _, node, _) = waiting_app();
    let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(Mesh::from(Cuboid::default()));
    app.init_resource::<MeshAssetVersions>()
        .insert_resource(RealWrite { mesh: mesh.clone(), enabled: false })
        .add_systems(PreUpdate, write_mesh_before_input)
        .add_systems(Update, sample_real_asset_barrier.before(super::super::MeshEditInput))
        .add_systems(PostUpdate, mesh_asset_versions::before_flush.before(AssetEventSystems))
        .add_systems(PostUpdate, mesh_asset_versions::collect.after(AssetEventSystems));
    // 模拟另一同源实例加载导致的全局资源写入，不把这份无关 Mesh 认成当前来源。
    fixture::step(&mut app, node, Vec2::ZERO); // 真实 AssetEventSystems 先收口初始 Added。
    assert!(app.world().resource::<TestSceneFrame>().0.ready == false);
    app.world_mut().resource_mut::<RealWrite>().enabled = true;
    start(&mut app, node, Vec2::new(-0.05, 0.0));
    assert!(app.world().resource::<MeshEditState>().movement.as_ref().unwrap().waiting_source.is_some());
    fixture::step(&mut app, node, Vec2::new(0.04, 0.0));
    let movement = app.world().resource::<MeshEditState>().movement.as_ref().unwrap();
    assert!(movement.waiting_source.is_none(), "PostUpdate 实际冲刷后必须恢复原手势");
    assert_eq!(movement.start_cursor, Some(Vec2::new(-0.05, 0.0)));
    assert_eq!(movement.last_input.map(|input| input.0), Some(Vec2::new(0.04, 0.0)));
}

#[test]
fn real_preupdate_asset_write_must_not_swallow_an_edge_click() {
    use bevy::asset::AssetEventSystems;
    use crate::ui::asset_preview::surface_projection::mesh_asset_versions::{self, MeshAssetVersions};

    let (mut app, _, node, _) = waiting_app();
    let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(Mesh::from(Cuboid::default()));
    app.init_resource::<MeshAssetVersions>()
        .insert_resource(RealWrite { mesh, enabled: false })
        .add_systems(PreUpdate, write_mesh_before_input)
        .add_systems(Update, sample_real_asset_barrier.before(super::super::MeshEditInput))
        .add_systems(PostUpdate, mesh_asset_versions::before_flush.before(AssetEventSystems))
        .add_systems(PostUpdate, mesh_asset_versions::collect.after(AssetEventSystems));
    for _ in 0..3 { fixture::step(&mut app, node, Vec2::ZERO); }
    assert!(app.world().resource::<TestSceneFrame>().0.ready, "初始真实资源事件应已收口");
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
    assert!(app.world().resource::<TestSceneFrame>().0.waiting_for_assets);
    assert_eq!(app.world().resource::<MeshEditState>().selected_count(), 0, "未核对来源前不能提前改变选区");
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
    fixture::step(&mut app, node, cursor);
    assert!(app.world().resource::<TestSceneFrame>().0.ready, "真实 PostUpdate 冲刷后应恢复就绪");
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
    assert_eq!(app.world().resource::<MeshEditState>().pending_scene_commit(), Some(id));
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
    assert_eq!(state.pending_scene_commit(), None);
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
        assert_eq!(movement.selected_elements, MeshSelection::single(edge));
        let mesh = state.world_mesh.as_ref().unwrap();
        assert_eq!(movement.selected_vertices, mesh.selected_vertices(state.kind, &movement.selected_elements));
        assert_eq!(state.selected, movement.selected_elements);
        assert_eq!(movement.start_cursor, Some(start));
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
    assert!(state.movement.as_ref().unwrap().confirmation.is_none());
    ready(&mut app);
    fixture::step(&mut app, node, cursor + Vec2::X * 0.03);
    let state = app.world().resource::<MeshEditState>();
    assert_eq!(state.selected, MeshSelection::single(edge));
    assert!(!state.movement.as_ref().unwrap().confirm_pending);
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
    assert_eq!(movement.selected_elements, state.selected);
    assert_eq!(movement.constraint, MoveConstraint::X);
    assert_eq!(movement.last_input.unwrap().0, stop);
    assert!(movement.confirm_pending);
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
        assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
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
            3 => if let NativeOrigin::Scene { hash, .. } = &mut app.world_mut().resource_mut::<TestSceneFrame>().0.origin {
                *hash = "changed".into();
            },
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
    assert!(movement.dragging && movement.waiting_source.is_some());
    assert!(movement.confirmation.is_none());
    let released = cursor + Vec2::splat(0.01);
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
    fixture::step(&mut app, node, released);
    let movement = app.world().resource::<MeshEditState>().movement.as_ref().unwrap();
    assert_eq!(movement.confirmation.unwrap().cursor, Some(released));
    fixture::step(&mut app, node, released); // 释放后的安静帧不能丢失已排队的确认。
    assert!(app.world().resource::<MeshEditState>().movement.is_some());
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape);
    fixture::step(&mut app, node, released);
    assert!(app.world().resource::<MeshEditState>().movement.is_none());
    assert_eq!(tests::current(&app), &before);
    assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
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
    assert_eq!(movement.start_cursor, Some(cursor));
    assert_eq!(movement.last_input.map(|input| input.0), Some(released));
    assert!(movement.confirm_pending, "释放应等待对应预览，不能采用更晚鼠标位置");
}
