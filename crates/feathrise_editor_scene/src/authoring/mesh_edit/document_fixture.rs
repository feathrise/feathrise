//! 网格集成夹具。只创建本次独占的 scene.glb，其后由正式编辑会话读取、投影和确认。

use feathrise_editor_scene_glb::motion::SceneMotionGlb;
use super::*;
use crate::authoring::{save::SaveTransactionTestDirectory, scene_motion::SceneMotionDocument, source_glbs::SourceGlbEdits};
use crate::ui::asset_preview::{AssetPreviewState, DocumentState, surface_projection};
use feathrise_editor_animation_model::data::GlbExternalSnapshot;
use feathrise_scene_content::{SCENE_SCHEMA_VERSION, authoring_io::bytes_hash};
use feathrise_scene_glb::write_scene_placements_glb;
use std::time::{Duration, Instant};

pub(in crate::authoring::mesh_edit) fn app() -> (App, Entity, Entity) { app_with_record(record()) }

pub(in crate::authoring::mesh_edit) fn app_with_record(record: ScenePlacementRecord) -> (App, Entity, Entity) {
    with_input(base_app(record))
}

fn with_input((mut app, root, node): (App, Entity, Entity)) -> (App, Entity, Entity) {
    app.add_systems(Update, super::super::input::sample.pipe(handle_input)
        .in_set(super::super::MeshEditInput).before(crate::viewport::placement_move::handle_placement_move));
    (app, root, node)
}

/// 丢弃未保存的整个世界，只带走夹具目录，再从同一份主场景文件取回正式摆放。
pub(super) fn reopen_builtin(mut app: App) -> (App, Entity, Entity) {
    let project = app.world_mut().remove_non_send::<SaveTransactionTestDirectory>().unwrap();
    drop(app);
    let (mut app, root, node) = with_input(scene_app(project, None));
    app.world_mut().resource_mut::<EditorAuthoringSession>().placement_previews.clear();
    (app, root, node)
}

pub(in crate::authoring::mesh_edit) fn base_app(record: ScenePlacementRecord) -> (App, Entity, Entity) {
    scene_app(SaveTransactionTestDirectory::new(), Some(record))
}

fn scene_app(project: SaveTransactionTestDirectory, initial: Option<ScenePlacementRecord>) -> (App, Entity, Entity) {
    let (mut app, root, node) = fixture::app();
    app.add_plugins((feathrise_editor_mesh::MeshEditorPlugin, feathrise_editor_mesh_session::MeshSessionPlugin));
    fixture::install_gizmo_camera(&mut app);
    let mut documents = DocumentState::default();
    documents.set_asset_root_for_tests(project.path.clone());
    let (map, record) = {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        let draft = session.draft.as_mut().unwrap();
        draft.placement_glb_hash = Some(String::new());
        let relative = draft.placements_path();
        let path = project.path.join(&relative);
        let bytes = if let Some(record) = initial {
            draft.placements.placements[0] = record;
            draft.placements.schema_version = SCENE_SCHEMA_VERSION;
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let bytes = write_scene_placements_glb(&draft.placements, &relative, None).unwrap();
            std::fs::write(&path, &bytes).unwrap();
            bytes
        } else {
            let bytes = std::fs::read(&path).unwrap();
            draft.placements = feathrise_scene_glb::read_scene_placements(&bytes, &relative).unwrap();
            bytes
        };
        let hash = bytes_hash(&bytes);
        let external = bevy::tasks::block_on(GlbExternalSnapshot::capture_async(&path, Arc::new(bytes.clone()))).unwrap();
        draft.source_glb_edits = SourceGlbEdits::for_scene(relative, hash.clone(), external);
        draft.placement_glb_hash = Some(hash);
        draft.motion = SceneMotionDocument::from_glb(&path, bytes, &draft.placements).unwrap();
        (draft.scene_id.clone(), draft.placements.placements[0].clone())
    };
    feathrise_editor_mesh_projection::test_glb::install_model_assets(&mut app, true);
    app.add_observer(crate::ui::placement_instances::register_placement_instance_root)
        .add_observer(crate::ui::placement_instances::unregister_placement_instance_root)
        .insert_non_send(project)
        .insert_resource(documents)
        .insert_resource(State::new(feathrise_scene_core::state::ScenePhase::Active))
        .insert_resource(feathrise_scene_content::ActiveDynamicScene { scene_id: Some(map.clone()) })
        .init_resource::<AssetPreviewState>()
        .init_resource::<feathrise_editor_core::EditorSettings>()
        .init_resource::<MeshEditState>();
    app.world_mut().resource_mut::<ViewportModeState>().mode = ViewportMode::Select;
    app.world_mut().resource_mut::<SceneEditorState>().placement_transform_enabled = false;
    let pose = Transform { translation: Vec3::from_array(record.translation),
        rotation: record.rotation(), scale: Vec3::from_array(record.scale) };
    app.world_mut().entity_mut(root).remove::<feathrise_scene::ScenePlacementInstance>();
    app.world_mut().entity_mut(root).insert((feathrise_scene::ScenePlacementInstance::new(&map, &record),
        pose, GlobalTransform::from(pose)));
    attach_visual(&mut app, root, &record);
    surface_projection::install(&mut app);
    // 场景初次采用会主动清除上一份选择。等真实目录建立索引后，再模拟视口选择。
    use bevy::ecs::system::RunSystemOnce;
    use crate::ui::gltf_browser::{EditorGltfBrowserState, refresh_gltf_browser_cache};
    let revision = app.world().resource::<EditorAuthoringSession>().placement_structure_revision;
    let id = current(&app).id.clone();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        app.world_mut().run_system_once(refresh_gltf_browser_cache).unwrap();
        let mut browser = app.world_mut().resource_mut::<EditorGltfBrowserState>();
        if browser.placement_index_ready(revision) {
            assert_eq!(browser.placement_record_index(&id, revision), Some(0));
            assert!(browser.select_primitive_placement_from_viewport(id));
            break;
        }
        assert!(Instant::now() < deadline, "场景树未完成索引");
    }
    crate::authoring::install_direct_mesh_previews(&mut app);
    crate::ui::scene_source_glb::install_mesh_edit(&mut app);
    app.insert_resource(feathrise_editor_placement::LOOKUP)
        .insert_resource(feathrise_editor_placement::BUILTIN_PROJECTION)
        .init_resource::<crate::SelectedPlacementViewportState>()
        .init_resource::<feathrise_scene::ScenePlacementGateEpoch>()
        .add_systems(Update, (crate::ui::gltf_browser::refresh_gltf_browser_cache,
            crate::viewport::resolve_selected_placement_mesh).chain().before(super::super::MeshEditInput));
    (app, root, node)
}

pub(super) fn attach_visual(app: &mut App, root: Entity, record: &ScenePlacementRecord) {
    if matches!(record.asset_target, ScenePlacementAssetTarget::Cuboid { .. }) {
        // 交接时 SDK 会核对原配方、包围盒和碰撞，只挂一个 Mesh3d 不能充当已就绪的立方体。
        let mut commands = app.world_mut().commands();
        assert!(feathrise_scene_facade::spawn_builtin_placement_visual(&mut commands, root, record.asset_target.clone()));
        app.world_mut().flush();
        assert!(feathrise_scene::builtin_placement_visual_ready(app.world(), root));
        return;
    }
    let geometry = record.asset_target.editable_geometry().unwrap();
    let handle = app.world_mut().resource_mut::<Assets<Mesh>>().add(feathrise_scene_facade::editable_mesh_mesh(geometry));
    let material = app.world_mut().resource_mut::<Assets<StandardMaterial>>().add(StandardMaterial::default());
    app.world_mut().spawn((ChildOf(root), feathrise_scene::ScenePlacementPrimitiveVisual,
        Mesh3d(handle), MeshMaterial3d(material), Transform::IDENTITY, Visibility::Inherited));
}

pub(in crate::authoring::mesh_edit) fn mesh(app: &App) -> Arc<WorldMesh> {
    app.world().resource::<MeshEditState>().world_mesh.clone().expect("当前工作网格已加载")
}

pub(in crate::authoring::mesh_edit) fn preview_mesh(app: &App) -> Arc<WorldMesh> {
    let movement = app.world().resource::<MeshEditState>().movement.as_ref().expect("实际输入应进入预览");
    movement.visual_mesh.clone().expect("实际预览网格已准备")
}

/// 真实文档的节点与工作网格都必须匹配。属性只允许由创建参数变成主场景图元引用。
pub(in crate::authoring::mesh_edit) fn assert_committed(app: &App, before: &ScenePlacementRecord, expected: &WorldMesh) {
    let session = app.world().resource::<EditorAuthoringSession>();
    let draft = session.draft.as_ref().unwrap();
    assert_eq!(session.undo.len(), 1, "{}", app.world().resource::<SceneEditorState>().status);
    let EditorCommand::SourceGlbsChanged { before: old, after, .. } = &session.undo[0] else { panic!("需要场景文档历史") };
    let change = after.surface_change_since(old).unwrap();
    assert_eq!(&change.before, before);
    assert_eq!(&change.after, current(app));
    assert!(after.same_working_copy(&draft.source_glb_edits));
    let mut restored = change.after.clone();
    assert_eq!(restored.asset_path, draft.placements_path());
    assert!(!restored.asset_target.is_builtin_mesh());
    restored.asset_target = before.asset_target.clone();
    restored.asset_path = before.asset_path.clone();
    assert_eq!(&restored, before);
    let actual = mesh(app);
    assert_eq!(actual.vertices, expected.vertices);
    assert_eq!(actual.faces(), expected.faces());
    assert!(!app.world().resource::<MeshEditState>().moving());
}

/// 只驱动应用帧，不直接设置回执或历史。普通未确认的手势可停在预览，确认中必须等完整采用。
pub(in crate::authoring::mesh_edit) fn step_until_ready(app: &mut App, node: Entity, cursor: Vec2) {
    if matches!(app.plugins_state(), bevy::app::PluginsState::Ready) {
        app.finish();
        app.cleanup();
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        fixture::step(app, node, cursor);
        let state = app.world().resource::<MeshEditState>();
        if state.jobs.waiting().is_none() && !state.committing()
            && !state.movement.as_ref().is_some_and(|m| m.gesture.confirm_pending)
            // 收到历史回执后旧画面可能还在，必须等新文档接管选区和工作网格。
            && (!state.active() || state.input_ready() || state.moving() && state.world_mesh.is_some()) { return; }
        if Instant::now() >= deadline {
            let world = app.world();
            let session = world.resource::<EditorAuthoringSession>();
            let selected = world.resource::<crate::ui::gltf_browser::EditorGltfBrowserState>();
            let root = session.placement_previews.get(&current(app).id);
            panic!("网格任务未完成，{}，历史 {}，选中 {:?}，根 {:?}，待加载 {}，任务 {:?}，确认 {}",
                world.resource::<SceneEditorState>().status, session.undo.len(), selected.transform_placement_id(), root,
                root.is_some_and(|&e| world.get::<crate::authoring::DirectMeshPreviewPending>(e).is_some()),
                state.jobs.waiting().is_some(), state.committing());
        }
        std::thread::yield_now();
    }
}
