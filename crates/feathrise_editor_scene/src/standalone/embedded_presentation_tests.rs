//! 执行原F12、壳体与相机系统，验证原生预览期间工作台、输入现场和作者历史保持。

use super::{EmbeddedAuthorInput, StandaloneEditorMode};
use bevy::prelude::*;
use feathrise_editor_embedded_preview::{install_play, set_embedded_playing};
use crate::{
    authoring::{EditorAuthoringSession, EditorCommand, WaterNetworkEditState},
    components::{SceneEditorCamera, SceneEditorRoot},
    resources::{
        EditorAssetCatalog, SceneEditorLayoutState, SceneEditorNumericScrubMouseGuard,
        SceneEditorViewportState, SceneEditorState,
    },
    standalone::{RunSavedProject, systems::publish_saved_play},
    ui::{
        gltf_browser::EditorGltfBrowserState,
        systems::{sync_editor_shell, sync_scene_editor_blocker, toggle_scene_editor},
    },
};
use bevy::{
    ecs::message::MessageCursor,
    input::{
        ButtonState,
        keyboard::{Key, KeyboardInput},
    },
    input_focus::{FocusCause, InputFocus},
    window::PrimaryWindow,
};
use feathrise_scene_content::{
    ActiveDynamicScene, SceneCatalogAsset, SceneId, SceneManifestAsset, ScenePlacementRecord,
};
use feathrise_scene_core::state::{EditorStartup, ScenePhase};

fn fixture() -> (App, Entity, Entity, Entity) {
    let mut app = App::new();
    app.add_plugins(bevy::input::InputPlugin)
        .init_resource::<feathrise_editor_ui::ActiveNumericInput>()
        .init_resource::<SceneEditorNumericScrubMouseGuard>()
        .init_resource::<WaterNetworkEditState>()
        .init_resource::<feathrise_scene_core::input::InputGateState>()
        .init_resource::<feathrise_scene_core::input::EditorInputState>()
        .init_resource::<EditorAssetCatalog>()
        .init_resource::<Assets<SceneCatalogAsset>>()
        .init_resource::<Assets<SceneManifestAsset>>()
        .init_resource::<SceneEditorLayoutState>()
        .init_resource::<InputFocus>()
        .insert_resource(EditorStartup)
        .insert_resource(State::new(ScenePhase::Idle))
        .insert_resource(ActiveDynamicScene {
            scene_id: Some(SceneId::parse("MAP-local-game").unwrap()),
        })
        .add_systems(
            Update,
            (
                toggle_scene_editor,
                publish_saved_play,
                sync_scene_editor_blocker,
                sync_editor_shell,
                crate::viewport::sync_editor_camera_activity,
            )
                .chain(),
        );
    let draft = crate::authoring::test_heightfield_draft(vec![0; 121].into());
    let map = draft.scene_id.clone();
    let record: ScenePlacementRecord = serde_json::from_value(serde_json::json!({
        "id": "selection-kept", "asset_path": "fixture.glb", "translation": [1.0, 2.0, 3.0],
        "yaw_degrees": 0.0, "scale": [1.0, 1.0, 1.0]
    }))
    .unwrap();
    app.insert_resource(EditorAuthoringSession {
        draft: Some(draft),
        revision: 17,
        undo: vec![EditorCommand::PlacementAdded(record.clone())].into(),
        redo: vec![EditorCommand::PlacementAdded(record)].into(),
        ..default()
    })
    .insert_resource(SceneEditorState {
        open: true,
        dirty: true,
        selected_scene_id: Some(map.clone()),
        scene_list_selection_id: Some(map.clone()),
        ..default()
    })
    .init_resource::<EditorGltfBrowserState>();
    app.world_mut()
        .resource_mut::<EditorGltfBrowserState>()
        .selected_placement_id = Some("selection-kept".into());
    let root = app
        .world_mut()
        .spawn((SceneEditorRoot, Node::default(), Visibility::Visible))
        .id();
    let pose = Transform::from_xyz(3.0, 7.0, 11.0).looking_at(Vec3::ZERO, Vec3::Y);
    let camera = app
        .world_mut()
        .spawn((SceneEditorCamera, Camera::default(), pose))
        .id();
    let focus = app.world_mut().spawn(Node::default()).id();
    app.world_mut()
        .resource_mut::<InputFocus>()
        .set(focus, FocusCause::Navigated);
    app.world_mut().spawn((
        PrimaryWindow,
        Window {
            ime_enabled: true,
            ..default()
        },
    ));
    app.insert_resource(SceneEditorViewportState {
        _image: Handle::default(),
        camera,
        center: Vec3::new(4.0, 1.0, 2.0),
        scene_center: Vec3::ZERO,
        scene_half_extents: Vec3::ONE,
        extent: 91.0,
        yaw: 0.37,
        pitch: 0.42,
        framed_scene_id: Some(map),
        render_size: UVec2::new(900, 600),
    });
    install_play(&mut app);
    (app, root, camera, focus)
}

fn f12(app: &mut App) {
    app.world_mut().write_message(KeyboardInput {
        key_code: KeyCode::F12,
        logical_key: Key::F12,
        state: ButtonState::Pressed,
        text: None,
        repeat: false,
        window: Entity::PLACEHOLDER,
    });
    app.world_mut().write_message(KeyboardInput {
        key_code: KeyCode::F12,
        logical_key: Key::F12,
        state: ButtonState::Released,
        text: None,
        repeat: false,
        window: Entity::PLACEHOLDER,
    });
    app.update();
}

fn assert_shell(app: &App, root: Entity, camera: Entity, visible: bool) {
    assert_eq!(
        app.world().get::<Node>(root).unwrap().display,
        if visible {
            Display::Flex
        } else {
            Display::None
        }
    );
    assert_eq!(
        *app.world().get::<Visibility>(root).unwrap(),
        if visible {
            Visibility::Visible
        } else {
            Visibility::Hidden
        }
    );
    assert_eq!(
        app.world().get::<Camera>(camera).unwrap().is_active,
        visible
    );
}

#[test]
fn project_preview_f12_cannot_enter_or_return_through_the_original_editor_input_system() {
    let (mut app, root, camera, _) = fixture();
    app.insert_resource(feathrise_editor_core::ProjectLaunchSettings { preview: true, ..default() });
    app.update();
    f12(&mut app);
    assert!(app.world().resource::<Messages<RunSavedProject>>().is_empty());
    assert_shell(&app, root, camera, true);
    set_embedded_playing(app.world_mut(), true);
    app.world_mut().resource_mut::<StandaloneEditorMode>().set_external_play_active(true);
    app.update();
    f12(&mut app);
    assert!(app.world().resource::<Messages<RunSavedProject>>().is_empty());
    assert_shell(&app, root, camera, true);
    assert!(app.world().resource::<SceneEditorState>().dirty);
}

#[test]
fn native_preview_keeps_original_shell_camera_focus_and_f12_return_without_resetting_author() {
    let (mut app, root, camera, focus) = fixture();
    app.update();
    let map = app
        .world()
        .resource::<SceneEditorState>()
        .selected_scene_id
        .clone();
    let pose = *app.world().get::<Transform>(camera).unwrap();
    let layout = app.world().resource::<SceneEditorLayoutState>().preferences();
    let mut requests = MessageCursor::<RunSavedProject>::default();
    f12(&mut app);
    assert_eq!(
        requests
            .read(app.world().resource::<Messages<RunSavedProject>>())
            .filter(|event| !event.stop_only)
            .count(),
        1
    );
    assert_shell(&app, root, camera, true); // 发送请求不等于游戏确认进入试玩。

    app.world_mut()
        .resource_mut::<StandaloneEditorMode>()
        .set_external_play_active(true);
    set_embedded_playing(app.world_mut(), true);
    for _ in 0..4 {
        set_embedded_playing(app.world_mut(), true); // 逐帧模式事实不能修改作者现场。
        app.update();
        assert_shell(&app, root, camera, true);
        assert!(app.world().contains_resource::<EditorStartup>());
        assert!(
            app.world()
                .resource::<feathrise_scene_core::input::EditorInputState>()
                .scene_editor_open
        );
    }
    assert_eq!(app.world().resource::<InputFocus>().get(), Some(focus));
    assert!(
        app.world_mut()
            .query_filtered::<&Window, With<PrimaryWindow>>()
            .single(app.world())
            .unwrap()
            .ime_enabled
    );
    f12(&mut app);
    assert_eq!(
        requests
            .read(app.world().resource::<Messages<RunSavedProject>>())
            .filter(|event| event.stop_only)
            .count(),
        1
    );
    assert_shell(&app, root, camera, true); // 返回请求不改变界面，模式仍等待实际回执。
    assert_eq!(
        app.world().resource::<SceneEditorState>().selected_scene_id,
        map
    );

    set_embedded_playing(app.world_mut(), false);
    app.world_mut()
        .resource_mut::<StandaloneEditorMode>()
        .set_external_play_active(false);
    app.update();
    assert_shell(&app, root, camera, true);
    assert_eq!(app.world().resource::<InputFocus>().get(), Some(focus));
    let editor = app.world().resource::<SceneEditorState>();
    assert_eq!(editor.selected_scene_id, map);
    assert_eq!(editor.scene_list_selection_id, map);
    assert!(editor.dirty && !editor.save_requested && !editor.close_requested);
    assert_eq!(
        app.world().resource::<SceneEditorLayoutState>().preferences(),
        layout
    );
    assert_eq!(*app.world().get::<Transform>(camera).unwrap(), pose);
    let viewport = app.world().resource::<SceneEditorViewportState>();
    assert_eq!(
        (
            viewport.center,
            viewport.extent,
            viewport.yaw,
            viewport.pitch
        ),
        (Vec3::new(4.0, 1.0, 2.0), 91.0, 0.37, 0.42)
    );
    assert_eq!(
        app.world()
            .resource::<EditorGltfBrowserState>()
            .selected_placement_id
            .as_deref(),
        Some("selection-kept")
    );
    let session = app.world().resource::<EditorAuthoringSession>();
    assert_eq!(
        (session.revision, session.undo.len(), session.redo.len()),
        (17, 1, 1)
    );
    assert_eq!(
        session.draft.as_ref().map(|draft| draft.scene_id.clone()),
        map
    );
    assert!(!session.saving);
}

#[test]
fn saved_world_f12_keeps_author_shell_and_embedded_failure_restores_it() {
    let (mut app, root, camera, _) = fixture();
    f12(&mut app);
    app.world_mut()
        .resource_mut::<StandaloneEditorMode>()
        .set_external_play_active(true);
    set_embedded_playing(app.world_mut(), false); // SavedWorld普通逐帧更新没有界面副作用。
    f12(&mut app);
    assert_shell(&app, root, camera, true);
    assert!(
        !app.world()
            .resource::<StandaloneEditorMode>()
            .embedded_playing()
    );
    set_embedded_playing(app.world_mut(), true);
    app.update();
    assert_shell(&app, root, camera, true);
    set_embedded_playing(app.world_mut(), false); // 进程失败仍归还现有作者现场，不要求另一份游戏回执。
    app.update();
    assert_shell(&app, root, camera, true);
}

#[test]
fn returning_from_native_preview_keeps_the_latest_editor_focus_and_view_instead_of_old_snapshot() {
    let (mut app, root, camera, _) = fixture();
    app.update();
    set_embedded_playing(app.world_mut(), true);
    let next_focus = app.world_mut().spawn(Node::default()).id();
    app.world_mut().resource_mut::<InputFocus>().set(next_focus, FocusCause::Navigated);
    let next_pose = Transform::from_xyz(12., 8., 4.);
    *app.world_mut().get_mut::<Transform>(camera).unwrap() = next_pose;
    app.world_mut().resource_mut::<SceneEditorViewportState>().yaw = 1.2;
    set_embedded_playing(app.world_mut(), true);
    app.update();
    assert_shell(&app, root, camera, true);
    set_embedded_playing(app.world_mut(), false);
    app.update();
    assert_eq!(app.world().resource::<InputFocus>().get(), Some(next_focus));
    assert_eq!(*app.world().get::<Transform>(camera).unwrap(), next_pose);
    assert_eq!(app.world().resource::<SceneEditorViewportState>().yaw, 1.2);
    assert_shell(&app, root, camera, true);
}

#[test]
fn embedded_play_real_multi_selection_survives_f12_until_actual_close() {
    use crate::viewport::{
        modes::{ViewportMode, ViewportModeState, sync_mode},
        multi_select::{PlacementSelectionSet, advance_multi_selection},
        placement_move::{handle_placement_move, interaction_tests::batch_preview_fixture},
    };
    use std::sync::Arc;

    let (mut app, _, _, _) = batch_preview_fixture();
    let map = app.world().resource::<SceneEditorState>().selected_scene_id.clone();
    app.add_plugins(bevy::input::InputPlugin)
        .init_resource::<WaterNetworkEditState>()
        .init_resource::<feathrise_scene_core::input::InputGateState>()
        .init_resource::<crate::SceneEditorSidebarState>()
        .insert_resource(State::new(ScenePhase::Idle))
        .insert_resource(ActiveDynamicScene { scene_id: map.clone() })
        .add_systems(Update, (toggle_scene_editor, publish_saved_play).chain().before(handle_placement_move))
        .add_systems(Update, (sync_mode, advance_multi_selection).chain().after(handle_placement_move));
    install_play(&mut app);
    app.update();
    app.world_mut().resource_mut::<ViewportModeState>().mode = ViewportMode::Move;
    app.update();
    assert_eq!(app.world().resource::<ViewportModeState>().mode, ViewportMode::Move);
    let original = app.world().resource::<PlacementSelectionSet>();
    assert_eq!(original.members.len(), 2);
    let members = original.members.clone();
    let identity = (original.scene_id.clone(), original.revision, original.center);
    let assert_group = |world: &World| {
        let selection = world.resource::<PlacementSelectionSet>();
        assert!(Arc::ptr_eq(&selection.members, &members), "呈现往返不能清空或重建原完整组选择");
        assert_eq!((selection.scene_id.clone(), selection.revision, selection.center), identity);
        assert!(selection.ready_for(world.resource::<EditorAuthoringSession>()));
        assert_eq!(world.resource::<SceneEditorState>().selected_scene_id, map);
        assert!(world.resource::<EditorAuthoringSession>().undo.is_empty());
    };
    assert_group(app.world());

    let mut requests = MessageCursor::<RunSavedProject>::default();
    f12(&mut app); // 真实原入口只发请求；没有游戏回执前仍保留原作者呈现。
    assert_eq!(requests.read(app.world().resource::<Messages<RunSavedProject>>())
        .filter(|event| !event.stop_only).count(), 1);
    app.world_mut().resource_mut::<StandaloneEditorMode>().set_external_play_active(true);
    set_embedded_playing(app.world_mut(), true);
    for _ in 0..4 {
        app.update(); // 原多选系统实际运行，不能用停调度掩盖错误的关闭清理。
        assert!(app.world().resource::<SceneEditorState>().open);
        assert_group(app.world());
    }
    f12(&mut app);
    assert_eq!(requests.read(app.world().resource::<Messages<RunSavedProject>>())
        .filter(|event| event.stop_only).count(), 1);
    assert_group(app.world());
    set_embedded_playing(app.world_mut(), false);
    app.world_mut().resource_mut::<StandaloneEditorMode>().set_external_play_active(false);
    app.update();
    assert!(app.world().resource::<SceneEditorState>().open);
    assert_group(app.world());
    // 没有关闭/重开作者会话，返回不能擅自切换作者原来选择的变换工具。
    assert_eq!(app.world().resource::<ViewportModeState>().mode, ViewportMode::Move);
    assert!(app.world().resource::<SceneEditorState>().placement_transform_enabled);

    app.world_mut().resource_mut::<SceneEditorState>().open = false;
    app.update();
    let selection = app.world().resource::<PlacementSelectionSet>();
    assert!(selection.members.is_empty() && selection.scene_id.is_none() && !selection.ready);
}

#[test]
fn embedded_play_real_browser_cache_preserves_selection_expansion_and_index_until_actual_close() {
    use crate::ui::gltf_browser::{
        EditorGltfBrowserEntryKind, EditorGltfMeshSelection, refresh_gltf_browser_cache,
    };
    use bevy::{asset::{AssetApp, AssetLoader, AssetPlugin, LoadContext, io::Reader}, world_serialization::WorldAsset};
    use crate::ui::asset_preview::DocumentState;
    use std::time::{Duration, Instant};

    #[derive(TypePath)]
    struct BrowserSceneFixtureLoader;
    impl AssetLoader for BrowserSceneFixtureLoader {
        type Asset = WorldAsset;
        type Settings = ();
        type Error = std::io::Error;
        async fn load(&self, _: &mut dyn Reader, _: &(), context: &mut LoadContext<'_>) -> Result<WorldAsset, Self::Error> {
            // Scene0 仅用于后台热更身份，浏览必须解码同一文件的 glTF 原始目录。
            context.add_labeled_asset("Scene0", WorldAsset::new(World::new()));
            Ok(WorldAsset::new(World::new()))
        }
        fn extensions(&self) -> &[&str] { &["gltf"] }
    }

    let (mut app, root, camera, _) = fixture();
    let directory = std::env::temp_dir().join(format!("feathrise-tree-play-{}", bevy::asset::uuid::Uuid::new_v4()));
    std::fs::create_dir(&directory).unwrap();
    let file = directory.join("fixture.gltf");
    std::fs::write(&file, br#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[0]}],"nodes":[{"name":"original-node","mesh":0}],"meshes":[{"name":"original-mesh","primitives":[]}]}"#).unwrap();
    let mut documents = DocumentState::default();
    documents.set_asset_root_for_tests(directory.clone());
    app.insert_resource(documents)
        .add_plugins((MinimalPlugins, AssetPlugin { file_path: directory.to_str().unwrap().into(), ..default() }))
        .init_asset::<WorldAsset>()
        .register_asset_loader(BrowserSceneFixtureLoader)
        .add_systems(Update, refresh_gltf_browser_cache.after(sync_editor_shell));
    let mut record = match &app.world().resource::<EditorAuthoringSession>().undo[0] {
        EditorCommand::PlacementAdded(record) => record.clone(),
        _ => unreachable!(),
    };
    record.asset_path = "fixture.gltf".into();
    app.world_mut()
        .resource_mut::<EditorAuthoringSession>()
        .draft
        .as_mut()
        .unwrap()
        .placements
        .placements
        .push(record);
    for _ in 0..4 {
        app.update();
    }
    let mesh = EditorGltfMeshSelection {
        placement_id: "selection-kept".into(),
        node_path: vec!["original-node".into()],
        mesh_name: "original-mesh".into(),
        mesh_index: Some(0),
        node_index: Some(0),
        valid: true,
        empty_source_folder: false,
    };
    {
        let mut browser = app.world_mut().resource_mut::<EditorGltfBrowserState>();
        assert!(browser.select_mesh_from_viewport(mesh.clone()));
        let root = browser.entries.iter().position(|entry| matches!(&entry.kind,
            EditorGltfBrowserEntryKind::Placement { placement_id, collapsed: true, .. }
                if placement_id == "selection-kept")).expect("视口选中网格保持根收起");
        browser.toggle_tree_branch(root); // 模拟箭头已确认的显式展开，便于检查试玩前后保留状态。
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        app.update();
        let browser = app.world().resource::<EditorGltfBrowserState>();
        if browser.entries.iter().any(|entry| {
            matches!(entry.kind, EditorGltfBrowserEntryKind::FileContent(_))
                && entry.selection.as_ref() == Some(&mesh)
        }) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "原缓存未发布真实Scene0网格：{}",
            browser.status
        );
        std::thread::sleep(Duration::from_millis(1));
    }

    let assert_browser = |world: &World| {
        let browser = world.resource::<EditorGltfBrowserState>();
        let revision = world
            .resource::<EditorAuthoringSession>()
            .placement_structure_revision;
        assert_eq!(
            browser.selected_placement_id.as_deref(),
            Some("selection-kept")
        );
        assert_eq!(browser.selection.as_ref(), Some(&mesh));
        assert_eq!(
            browser.placement_record_index("selection-kept", revision),
            Some(0)
        );
        assert!(
            browser.entries.iter().any(|entry| matches!(&entry.kind,
            EditorGltfBrowserEntryKind::Placement { placement_id, collapsed: false, .. }
                if placement_id == "selection-kept")),
            "原展开根不得因呈现隐藏重建为折叠态"
        );
    };
    assert_browser(app.world());
    f12(&mut app); // 真实原F12入口先发出试玩请求，显隐等待宿主实际回执。
    app.world_mut()
        .resource_mut::<StandaloneEditorMode>()
        .set_external_play_active(true);
    set_embedded_playing(app.world_mut(), true);
    for _ in 0..4 {
        app.update();
        assert_shell(&app, root, camera, true);
        assert_browser(app.world());
    }
    f12(&mut app);
    set_embedded_playing(app.world_mut(), false);
    app.world_mut()
        .resource_mut::<StandaloneEditorMode>()
        .set_external_play_active(false);
    app.update();
    assert_shell(&app, root, camera, true);
    assert_browser(app.world());

    // 真正退出作者会话仍立即撤下公开选择/索引；保留内存只适用于已确认的嵌入试玩。
    app.world_mut().remove_resource::<EditorStartup>();
    app.world_mut().resource_mut::<SceneEditorState>().open = false;
    app.update();
    let browser = app.world().resource::<EditorGltfBrowserState>();
    assert!(browser.selected_placement_id.is_none() && browser.selection.is_none());
    assert!(browser.entries.is_empty());
    assert_eq!(browser.placement_record_index("selection-kept", 0), None);
    std::fs::remove_file(file).unwrap();
    std::fs::remove_dir(directory).unwrap();
}

#[test]
fn real_f12_edges_survive_handoff_but_os_repeats_never_request_play_or_stop() {
    let mut app = App::new();
    app.add_plugins(bevy::input::InputPlugin)
        .init_resource::<feathrise_editor_ui::ActiveNumericInput>()
        .init_resource::<SceneEditorNumericScrubMouseGuard>()
        .init_resource::<WaterNetworkEditState>()
        .init_resource::<feathrise_scene_core::input::InputGateState>()
        .init_resource::<feathrise_scene_content::ActiveDynamicScene>()
        .init_resource::<EditorAuthoringSession>()
        .insert_resource(State::new(feathrise_scene_core::state::ScenePhase::Idle))
        .insert_resource(SceneEditorState {
            open: true,
            dirty: true,
            ..default()
        })
        .add_systems(
            Update,
            (
                toggle_scene_editor,
                publish_saved_play,
            )
                .chain(),
        );
    install_play(&mut app);
    let mut requests = bevy::ecs::message::MessageCursor::<RunSavedProject>::default();
    let key = |state, repeat| KeyboardInput {
        key_code: KeyCode::F12,
        logical_key: Key::F12,
        state,
        text: None,
        repeat,
        window: Entity::PLACEHOLDER,
    };
    app.world_mut()
        .write_message(key(ButtonState::Pressed, false));
    app.update();
    let first: Vec<_> = requests
        .read(app.world().resource::<Messages<RunSavedProject>>())
        .collect();
    assert_eq!(first.len(), 1);
    assert!(!first[0].stop_only, "旧模式真实F12仍请求运行磁盘工程");

    app.world_mut()
        .resource_mut::<StandaloneEditorMode>()
        .set_external_play_active(true);
    for blocked in [true, false] {
        // 模拟交接与归还焦点均已清空按键；重复消息不能重新形成播放/停止意图。
        app.world_mut()
            .resource_mut::<EmbeddedAuthorInput>()
            .set_blocked(blocked);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .reset_all();
        app.world_mut()
            .write_message(key(ButtonState::Pressed, true));
        app.update();
        assert_eq!(
            requests
                .read(app.world().resource::<Messages<RunSavedProject>>())
                .count(),
            0
        );
        assert!(
            !app.world()
                .resource::<ButtonInput<KeyCode>>()
                .just_pressed(KeyCode::F12)
        );
    }
    app.world_mut()
        .resource_mut::<EmbeddedAuthorInput>()
        .set_blocked(true);
    app.world_mut()
        .write_message(key(ButtonState::Released, false));
    app.update();
    app.world_mut()
        .write_message(key(ButtonState::Pressed, false));
    app.world_mut()
        .write_message(key(ButtonState::Released, false));
    app.update();
    let returned: Vec<_> = requests
        .read(app.world().resource::<Messages<RunSavedProject>>())
        .collect();
    assert_eq!(returned.len(), 1);
    assert!(
        returned[0].stop_only,
        "占用作者输入时真实新F12仍经原入口请求返回"
    );
    assert!(app.world().resource::<SceneEditorState>().dirty);
}
