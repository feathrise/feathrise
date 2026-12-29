//! 经真实删除按钮和目录事务验证地表内存引用、取消及热采用。

use super::{
    systems::poll_catalog_write,
    types::*,
    workbench_tests::{interaction_app, press},
};
use crate::{
    authoring::{
        EditorAuthoringSession, EditorCommand, EditorSceneDraft, SurfaceLayerEditTask,
        create_surface_layer, poll_surface_layer_edit, start_surface_layer_delete,
        terrain_documents::TerrainCanvas, volume_sculpt::VolumeAuthoringState, WaterFileHandoff,
    },
    resources::SceneEditorState,
    ui::scene_documents::{SceneDocumentSnapshot, SceneDocuments},
};
use bevy::{ecs::system::RunSystemOnce, prelude::*};
use feathrise_scene_content::{
    SCENE_CATALOG_ASSET_PATH, SCENE_SCHEMA_VERSION, SCENE_SURFACE_SCHEMA_VERSION, SceneTerrainKind,
    SURFACE_PRESET_CATALOG_ASSET_PATH, SceneId, SceneSurfaceAsset,
    SceneSurfaceLayer, SurfacePresetCatalogAsset, SurfacePresetRegistry, TerrainId,
};
use feathrise_scene_content_facade::SceneContentPlugin;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

const TARGET: &str = "fixture-surface";
const ALIAS: &str = "legacy-surface";
const OTHER: &str = "remaining-surface";

#[test]
fn delete_protects_parked_surface_documents_and_history_then_allows_unused_preset() {
    const ISOLATED: &str = "FEATHRISE_SURFACE_DELETE_FIXTURE";
    if std::env::var_os(ISOLATED).is_none() {
        // 作者资产根按进程共享，回归失败时启动的真实写任务也只能接触自建目录。
        let name = format!(
            "{}::delete_protects_parked_surface_documents_and_history_then_allows_unused_preset",
            module_path!().split_once("::").unwrap().1
        );
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &name, "--nocapture"])
            .env(ISOLATED, "1")
            .output()
            .unwrap();
        assert!(
            result.status.success() && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    }
    let temp = std::env::temp_dir().canonicalize().unwrap();
    let root = temp.join(format!("feathrise-surface-delete-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    struct FixtureRoot(PathBuf, PathBuf);
    impl Drop for FixtureRoot {
        fn drop(&mut self) {
            if self
                .0
                .canonicalize()
                .ok()
                .and_then(|path| path.parent().map(Path::to_path_buf))
                .as_ref()
                == Some(&self.1)
            {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
    }
    let root = FixtureRoot(root, temp);
    feathrise_editor_core::set_runtime_test_asset_root(Some(root.0.clone()));
    let mut catalog: SurfacePresetCatalogAsset = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/surface_presets.surface_presets.json"
    )))
    .unwrap();
    catalog.presets[0].aliases = vec![ALIAS.into()];
    let mut remaining = catalog.presets[0].clone();
    remaining.id = OTHER.into();
    remaining.aliases.clear();
    catalog.presets.push(remaining);
    let path = root.0.join(SURFACE_PRESET_CATALOG_ASSET_PATH);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let before = serde_json::to_vec(&catalog).unwrap();
    fs::write(&path, &before).unwrap();
    let scene_catalog = root.0.join(SCENE_CATALOG_ASSET_PATH);
    fs::create_dir_all(scene_catalog.parent().unwrap()).unwrap();
    fs::write(
        &scene_catalog,
        serde_json::to_vec(&serde_json::json!({
            "schema_version": SCENE_SCHEMA_VERSION, "scenes": [],
        }))
        .unwrap(),
    )
    .unwrap();

    let mut app = interaction_app(SurfacePresetEditorState::default());
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin {
            file_path: root.0.to_string_lossy().into_owned(),
            watch_for_changes_override: Some(false),
            ..default()
        },
        SceneContentPlugin,
    ))
    .init_asset::<Image>()
    .init_resource::<SceneDocuments>();
    settle(&mut app, |world| {
        world
            .resource::<SurfacePresetRegistry>()
            .resolve(ALIAS)
            .is_some()
    });

    let mut active = draft(TARGET);
    let active_id = active.scene_id.clone();
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .selected_scene_id = Some(active_id.clone());
    app.world_mut()
        .resource_mut::<EditorAuthoringSession>()
        .draft = Some(active.clone());
    expect_reference(&mut app, "当前或停放画布");

    let canvas_id = TerrainId::parse("parked-terrain").unwrap();
    active.terrain_documents.values.insert(
        canvas_id,
        Arc::new(TerrainCanvas {
            surface: draft(ALIAS).surface,
            ..default()
        }),
    );
    active.surface.as_mut().unwrap().layers.clear();
    app.world_mut()
        .resource_mut::<EditorAuthoringSession>()
        .draft = Some(active);
    expect_reference(&mut app, "当前或停放画布");
    app.world_mut()
        .resource_mut::<EditorAuthoringSession>()
        .draft
        .as_mut()
        .unwrap()
        .terrain_documents
        .values
        .clear();

    let parked_id = SceneId::parse("PARKED-MAP").unwrap();
    let mut parked = draft(TARGET);
    parked.scene_id = parked_id.clone();
    parked.surface.as_mut().unwrap().scene_id = parked_id.clone();
    parked.manifest.display_name = "停放场景".into();
    app.world_mut()
        .resource_mut::<SceneDocuments>()
        .parked
        .insert(
            parked_id.clone(),
            SceneDocumentSnapshot::with_test_session(EditorAuthoringSession {
                draft: Some(parked),
                ..default()
            }),
        );
    expect_reference(&mut app, "停放场景");
    app.world_mut()
        .resource_mut::<SceneDocuments>()
        .parked
        .remove(&parked_id)
        .unwrap();

    app.world_mut()
        .resource_mut::<EditorAuthoringSession>()
        .redo
        .push(EditorCommand::TerrainCanvas {
            id: TerrainId::parse("parked-terrain").unwrap(),
            command: std::sync::Arc::new(EditorCommand::SurfaceLayerAdded {
                index: 0,
                layer: layer(ALIAS),
            }),
        });
    expect_reference(&mut app, "撤销/重做历史");
    assert_eq!(
        app.world().resource::<EditorAuthoringSession>().redo.len(),
        1
    );
    app.world_mut()
        .resource_mut::<EditorAuthoringSession>()
        .redo
        .clear();

    // 通过真实局部删层产生快照。活动定义已无该引用，只有撤销能恢复它。
    app.world_mut()
        .resource_mut::<EditorAuthoringSession>()
        .draft = Some(draft(ALIAS));
    app.world_mut()
        .run_system_once(
            |mut editor: ResMut<SceneEditorState>,
             session: Res<EditorAuthoringSession>,
             mut task: ResMut<SurfaceLayerEditTask>,
             writes: Res<feathrise_editor_surface_model::SurfaceLayerWrites>| {
                start_surface_layer_delete(&mut editor, &session, &mut task, Some(&writes), 0, "author-layer")
                    .unwrap();
            },
        )
        .unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while app.world().resource::<SurfaceLayerEditTask>().is_pending() {
        app.world_mut()
            .run_system_once(poll_surface_layer_edit)
            .unwrap();
        assert!(Instant::now() < until, "局部地表作者删除未完成");
        std::thread::yield_now();
    }
    let session = app.world().resource::<EditorAuthoringSession>();
    assert!(
        session
            .draft
            .as_ref()
            .unwrap()
            .surface
            .as_ref()
            .unwrap()
            .layers
            .is_empty()
    );
    assert!(matches!(
        session.undo.last(),
        Some(EditorCommand::SurfaceAuthoringChanged(_))
    ));
    expect_reference(&mut app, "撤销/重做历史");
    assert_eq!(
        app.world().resource::<EditorAuthoringSession>().undo.len(),
        1
    );
    assert_eq!(
        fs::read(&path).unwrap(),
        before,
        "任何未保存引用都禁止后台发布"
    );
    app.world_mut()
        .resource_mut::<EditorAuthoringSession>()
        .undo
        .clear();

    confirm_delete(&mut app);
    // 预检至目录采用期间禁止用仍在旧目录里的别名重新创建本次目标。
    assert!(
        app.world_mut()
            .run_system_once(
                |mut editor: ResMut<SceneEditorState>,
                 mut session: ResMut<EditorAuthoringSession>,
                 registry: Res<SurfacePresetRegistry>| {
                    editor.surface_selected_preset_id = Some(ALIAS.into());
                    create_surface_layer(&mut editor, &mut session, Some(&registry), None)
                }
            )
            .unwrap()
            .unwrap_err()
            .contains("暂不能新增引用")
    );
    assert_clipmap_delete_gate(&mut app);
    assert!(!app.world().resource::<SurfacePresetEditorState>().busy());
    assert!(
        !app.world()
            .resource::<EditorAuthoringSession>()
            .preset_delete_pending()
    );
    assert_eq!(
        fs::read(&path).unwrap(),
        before,
        "再次点击仅取消尚未进入磁盘的检查"
    );

    app.add_systems(
        Update,
        poll_catalog_write.after(super::interaction::handle_buttons),
    );
    // 内存没有引用，但磁盘无法证明安全时必须报错并释放作者门，允许修复后重试。
    let scene_bytes = fs::read(&scene_catalog).unwrap();
    fs::remove_file(&scene_catalog).unwrap();
    confirm_delete(&mut app);
    settle(&mut app, |world| {
        !world.resource::<SurfacePresetEditorState>().busy()
    });
    let state = app.world().resource::<SurfacePresetEditorState>();
    assert!(
        state.status.contains("catalog.scene_catalog.json"),
        "{}",
        state.status
    );
    assert!(
        !app.world()
            .resource::<EditorAuthoringSession>()
            .preset_delete_pending()
    );
    assert_eq!(fs::read(&path).unwrap(), before);
    fs::write(&scene_catalog, scene_bytes).unwrap();

    // 通过原按钮验证跨作者回执可再次操作，释放后仍走正常的热采用。
    let held = feathrise_scene_content::ContentAuthorLock::acquire(&root.0).unwrap();
    confirm_delete(&mut app);
    settle(&mut app, |world| {
        !world.resource::<SurfacePresetEditorState>().busy()
    });
    let state = app.world().resource::<SurfacePresetEditorState>();
    assert!(state.status.contains("另一作者正在修改"), "{}", state.status);
    assert!(!app.world().resource::<EditorAuthoringSession>().preset_delete_pending());
    assert_eq!(fs::read(&path).unwrap(), before);
    assert!(!root.0.join("config/surface_presets").exists());
    assert!(app.world().resource::<SurfacePresetRegistry>().resolve(ALIAS).is_some());
    drop(held);

    confirm_delete(&mut app);
    settle(&mut app, |world| {
        !world.resource::<SurfacePresetEditorState>().busy()
    });
    let registry = app.world().resource::<SurfacePresetRegistry>();
    assert!(registry.resolve(TARGET).is_none() && registry.resolve(ALIAS).is_none());
    assert!(registry.resolve(OTHER).is_some());
    assert!(
        !app.world()
            .resource::<EditorAuthoringSession>()
            .preset_delete_pending()
    );
    let published: SurfacePresetCatalogAsset =
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(published.presets, catalog.presets[1..]);
    assert!(root.0.join(&published.base_color_array_path).is_file());
    assert!(root.0.join(&published.normal_array_path).is_file());
    assert!(root.0.join(&published.arm_height_array_path).is_file());
}

fn assert_clipmap_delete_gate(app: &mut App) {
    use crate::{
        authoring::volume_sculpt::run_brush_for_test,
        types::EditorTool,
        viewport::{
            modes::{ViewportMode, ViewportModeState},
            vegetation_ground::{GroundCursorTarget, test_support::seeded_volume_paint},
        },
    };
    let mut clipmap = draft(OTHER);
    clipmap.manifest.terrain.kind = SceneTerrainKind::SparseClipmap;
    app.init_resource::<VolumeAuthoringState>()
        .init_resource::<crate::resources::SceneCursorHit>()
        .init_resource::<WaterFileHandoff>()
        .init_resource::<feathrise_scene::TerrainVolumeStreamControl>()
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<ButtonInput<MouseButton>>()
        .init_resource::<ViewportModeState>()
        .insert_resource(seeded_volume_paint(
            clipmap.scene_id.clone(),
            GroundCursorTarget::Surface {
                layer_id: "author-layer".into(),
                preset_id: Some(ALIAS.into()),
            },
        ));
    let world = app.world_mut();
    let previous = world.resource_mut::<EditorAuthoringSession>().draft.replace(clipmap);
    world.resource_mut::<ViewportModeState>().mode = ViewportMode::Edit;
    world.resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
    world.resource_mut::<SceneEditorState>().tool = EditorTool::Surface;
    assert_eq!(world.resource::<SceneEditorState>().surface_selected_preset_id.as_deref(), Some(ALIAS));
    run_brush_for_test(world);
    assert!(!world.resource::<VolumeAuthoringState>().busy(), "删除预检期间，旧 Clipmap 不能以别名开始写入目标预设");

    world.resource_mut::<SceneEditorState>().surface_selected_preset_id = Some(OTHER.into());
    run_brush_for_test(world);
    assert!(world.resource::<VolumeAuthoringState>().busy(), "独立预设仍允许开始绘制");
    world.insert_resource(VolumeAuthoringState::default());

    press(app, SurfacePresetAction::DeleteSelected);
    assert!(!app.world().resource::<EditorAuthoringSession>().preset_delete_pending());
    let world = app.world_mut();
    world.resource_mut::<SceneEditorState>().surface_selected_preset_id = Some(ALIAS.into());
    run_brush_for_test(world);
    assert!(world.resource::<VolumeAuthoringState>().busy(), "取消删除后可恢复目标预设的正常绘制");
    confirm_delete(app);
    let world = app.world_mut();
    let state = world.resource::<SurfacePresetEditorState>();
    assert!(state.status.contains("地表操作尚未完成"), "{}", state.status);
    assert!(!world.resource::<EditorAuthoringSession>().preset_delete_pending());

    world.insert_resource(VolumeAuthoringState::default());
    world.resource_mut::<EditorAuthoringSession>().draft = previous;
    world.resource_mut::<SceneEditorState>().tool = EditorTool::Inspect;
    world.resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
}

fn confirm_delete(app: &mut App) {
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .surface_selected_preset_id = Some(TARGET.into());
    press(app, SurfacePresetAction::DeleteSelected);
    press(app, SurfacePresetAction::DeleteSelected);
}

fn expect_reference(app: &mut App, detail: &str) {
    confirm_delete(app);
    app.world_mut().run_system_once(poll_catalog_write).unwrap();
    let state = app.world().resource::<SurfacePresetEditorState>();
    assert!(
        state.status.contains("仍引用该地表预设") && state.status.contains(detail),
        "{}",
        state.status
    );
    assert!(!state.busy());
    assert!(
        !app.world()
            .resource::<EditorAuthoringSession>()
            .preset_delete_pending()
    );
}

fn settle(app: &mut App, complete: impl Fn(&World) -> bool) {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        app.update();
        if complete(app.world()) {
            return;
        }
        assert!(
            Instant::now() < until,
            "{}",
            app.world().resource::<SurfacePresetEditorState>().status
        );
        std::thread::yield_now();
    }
}

fn layer(preset: &str) -> SceneSurfaceLayer {
    SceneSurfaceLayer {
        id: "author-layer".into(),
        label: "作者层".into(),
        preset_id: preset.into(),
    }
}

fn draft(preset: &str) -> EditorSceneDraft {
    let mut draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
    let base = &draft.folder;
    draft.surface = Some(SceneSurfaceAsset {
        schema_version: SCENE_SURFACE_SCHEMA_VERSION,
        scene_id: draft.scene_id.clone(),
        weight_source_path: format!("{base}/weight.rgba8"),
        weight_texture_path: format!("{base}/weight.ktx2"),
        index_source_path: format!("{base}/index.rgba32"),
        index_texture_path: format!("{base}/index.ktx2"),
        resolution: [1, 1],
        layers: vec![layer(preset)],
    });
    draft.surface_weights = Some(Arc::new(vec![255, 0, 0, 0]));
    draft.surface_indices = Some(Arc::new(vec![0; 16]));
    draft
}
