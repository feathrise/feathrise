//! 批量换预设使用真实冷画布读取，覆盖单个成员失败与迟到结果的原子边界。

use super::*;
use crate::ui::{
    scene_layers::tests::load_author_layers_fixture, sidebars::EditorRightSidebarTab,
    vegetation_layers::VegetationPresetChange,
};
use bevy::ecs::system::RunSystemOnce;
use feathrise_scene_content::{
    ModelSurfaceAnchor, ModelSurfaceVegetation, ModelSurfaceVegetationSample,
    ResolvedVegetationPresetCatalog, SCENE_VEGETATION_FILE_NAME, SceneVegetationAsset,
    VegetationPresetCatalogAsset,
};
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

const LAYER: &str = "fixture-author-0";

#[test]
fn vegetation_batch_preset_change_rejects_partial_edits_and_restores_all_canvases() {
    const CHILD: &str = "FEATHRISE_BATCH_PRESET_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        // 复用冷画布夹具的进程隔离。后台的资产根不能改动其他并行测试的取值。
        let name = format!(
            "{}::vegetation_batch_preset_change_rejects_partial_edits_and_restores_all_canvases",
            module_path!().split_once("::").unwrap().1
        );
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &name, "--nocapture"])
            .env(CHILD, "1")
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
    let root = std::env::temp_dir().join(format!("feathrise-batch-preset-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    feathrise_editor_core::set_runtime_test_asset_root(Some(root.clone()));
    let catalog: VegetationPresetCatalogAsset = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/vegetation_presets.vegetation_presets.json"
    )))
    .unwrap();
    let mut sidebar = SceneEditorSidebarState::default();
    sidebar.left = EditorLeftSidebarTab::Vegetation;
    sidebar.right = EditorRightSidebarTab::Tools;
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .insert_resource(SceneEditorState {
            open: true,
            ..default()
        })
        .insert_resource(sidebar)
        .insert_resource(VegetationPresetRegistry {
            catalog: default(),
            revision: 1,
            resolved: ResolvedVegetationPresetCatalog::build(&catalog).unwrap(),
            last_error: None,
        })
        .init_resource::<EditorAuthoringSession>()
        .init_resource::<VegetationPresetEditorState>()
        .init_resource::<VegetationUsageState>()
        .init_resource::<VegetationPaintState>()
        .init_resource::<VegetationBrushStroke>()
        .init_resource::<VegetationBlankLayerAllocation>()
        .init_resource::<AuthoringRetirement>()
        .init_resource::<PresetChangeWork>()
        .add_systems(Update, poll_batch_change);
    load_author_layers_fixture(&mut app);
    let (active, cold, path, mut disk) = seed(&root, app.world_mut());
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .terrain_canvas_target = Some(active.clone());
    let (source, destination) = (
        disk.layers[0].runtime_profile.clone().unwrap(),
        disk.layers[1].runtime_profile.clone().unwrap(),
    );
    let layers =
        [None, Some(active), Some(cold.clone())].map(|id| (id, BTreeSet::from([LAYER.into()])));
    for (locked, stale, status) in [
        (true, false, "已锁定"),
        (false, true, "已变化"),
        (false, false, "已将 3 个"),
    ] {
        disk.authoring.as_mut().unwrap().layers[0].locked = locked;
        let bytes = serde_json::to_vec(&disk).unwrap();
        fs::write(&path, &bytes).unwrap();
        let (layers, source, destination) = (layers.clone(), source.clone(), destination.clone());
        app.world_mut()
            .run_system_once(
                move |mut work: ResMut<PresetChangeWork>,
                      mut editor: ResMut<SceneEditorState>,
                      mut session: ResMut<EditorAuthoringSession>,
                      registry: Res<VegetationPresetRegistry>| {
                    let scene = editor.selected_scene_id.clone().unwrap();
                    let mut request = VegetationPresetChange::begin_batch(
                        &editor,
                        &session,
                        PresetChangeSelection {
                            scene,
                            source: source.clone(),
                            disk_revision: 0,
                            layers: layers.clone().into(),
                        },
                    )
                    .unwrap();
                    request.choose(registry.resolve(&destination).unwrap(), registry.revision);
                    editor.vegetation_preset_change = Some(request);
                    work.start(&mut editor, &session, Some(&registry)).unwrap();
                    if stale {
                        session.revision += 1;
                    }
                },
            )
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.world().resource::<PresetChangeWork>().0.is_some() {
            app.update();
            assert!(Instant::now() < deadline, "批量后台任务未完成");
            std::thread::sleep(Duration::from_millis(1));
        }
        let editor = app.world().resource::<SceneEditorState>();
        let session = app.world().resource::<EditorAuthoringSession>();
        assert!(editor.status.contains(status), "{}", editor.status);
        assert_eq!(fs::read(&path).unwrap(), bytes, "作者画布只由公共保存写盘");
        if locked || stale {
            let draft = session.draft.as_ref().unwrap();
            assert!(session.undo.is_empty() && !editor.dirty);
            assert!(!draft.terrain_documents.values.contains_key(&cold));
            assert_eq!(
                draft
                    .vegetation
                    .as_ref()
                    .unwrap()
                    .authoring
                    .as_ref()
                    .unwrap()
                    .layers[0]
                    .output_layer_id,
                disk.layers[0].id
            );
        }
    }
    let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
    assert_eq!(session.undo.len(), 1);
    let command = session.undo.pop().unwrap();
    let EditorCommand::VegetationPaintChanged(change) = command.as_ref() else {
        panic!("应使用共同的跨画布历史");
    };
    let draft = session.draft.as_mut().unwrap();
    let anchors = draft
        .terrain_documents
        .root_vegetation
        .as_ref()
        .unwrap()
        .vegetation
        .as_ref()
        .unwrap()
        .model_surfaces
        .clone();
    let active_pixels = draft.vegetation_author_densities[LAYER].clone();
    let cold_pixels =
        draft.terrain_documents.values[&cold].vegetation_author_densities[LAYER].clone();
    assert!(draft.terrain_documents.dirty_stored.contains(&cold));
    for undo in [None, Some(true), Some(false)] {
        if let Some(undo) = undo {
            vegetation_paint_scope::apply_history(draft, &change, undo).unwrap();
        }
        let parked = &draft.terrain_documents.values[&cold];
        let root = draft
            .terrain_documents
            .root_vegetation
            .as_ref()
            .unwrap()
            .vegetation
            .as_ref()
            .unwrap();
        assert!(Arc::ptr_eq(&anchors, &root.model_surfaces));
        assert!(Arc::ptr_eq(
            &active_pixels,
            &draft.vegetation_author_densities[LAYER]
        ));
        assert!(Arc::ptr_eq(
            &cold_pixels,
            &parked.vegetation_author_densities[LAYER]
        ));
        assert_eq!(cold_pixels.as_slice(), &[173; 4]);
        for vegetation in [
            root,
            draft.vegetation.as_ref().unwrap(),
            parked.vegetation.as_ref().unwrap(),
        ] {
            let authoring = vegetation.authoring.as_ref().unwrap();
            let expected = if undo == Some(true) {
                &disk.layers[0].id
            } else {
                &disk.layers[1].id
            };
            assert_eq!(&authoring.layers[0].output_layer_id, expected);
            assert_eq!(authoring.layers[1].output_layer_id, disk.layers[1].id);
            assert_eq!(authoring.groups, disk.authoring.as_ref().unwrap().groups);
        }
    }
    fs::remove_dir_all(root).unwrap();
}

fn seed(
    root: &Path,
    world: &mut World,
) -> (
    TerrainId,
    TerrainId,
    std::path::PathBuf,
    SceneVegetationAsset,
) {
    let mut session = world.resource_mut::<EditorAuthoringSession>();
    let draft = session.draft.as_mut().unwrap();
    let mut objects = draft.manifest.terrains.as_ref().unwrap().to_vec();
    let mut private = objects[0].clone();
    let active = private.id.clone();
    private.id = TerrainId::parse("cold-hillside").unwrap();
    let folder = private.private_folder(&draft.scene_id);
    let path = format!("{folder}/{SCENE_VEGETATION_FILE_NAME}");
    private.vegetation_path = Some(path.clone());
    let cold = private.id.clone();
    objects.push(private);
    draft.manifest.terrains = Some(objects.into());
    let mut disk = draft.vegetation.clone().unwrap();
    let mut model_root = disk.clone();
    let mut surface = ModelSurfaceVegetation::empty("bridge", [1; 32], 0.25);
    surface.samples.push(ModelSurfaceVegetationSample {
        anchor: ModelSurfaceAnchor {
            primitive: 0,
            triangle: 1,
            barycentric: [0.2, 0.3],
        },
        layers: vec![(LAYER.into(), 64)],
    });
    model_root.model_surfaces = vec![Arc::new(surface)].into();
    draft.terrain_documents.root_vegetation = Some(Arc::new(TerrainCanvas {
        vegetation: Some(model_root),
        ..default()
    }));
    fs::create_dir_all(root.join(&folder).join("vegetation")).unwrap();
    for output in &mut disk.layers {
        output.density_source_path = format!("{folder}/vegetation/{}.r8", output.id);
        output.density_texture_path = format!("{folder}/vegetation/{}.ktx2", output.id);
        fs::write(root.join(&output.density_source_path), [173; 4]).unwrap();
        draft
            .vegetation_densities
            .insert(output.id.clone(), Arc::new(vec![91; 4]));
    }
    for layer in &mut disk.authoring.as_mut().unwrap().layers {
        layer.density_source_path = format!("{folder}/vegetation/{}.r8", layer.id);
        fs::write(root.join(&layer.density_source_path), [173; 4]).unwrap();
        draft
            .vegetation_author_densities
            .insert(layer.id.clone(), Arc::new(vec![91; 4]));
    }
    (active, cold, root.join(path), disk)
}
