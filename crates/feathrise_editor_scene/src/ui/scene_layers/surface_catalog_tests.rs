//! 用内存资源覆盖冷地表目录身份，以及进入完整作者画布前后的树行来源。

use super::{AuthorLayerCategory, LayerInventory, LayerList, VegetationCatalogAssets, tests::surface_fixture, tree_object};
use crate::{authoring::{EditorAuthoringSession, layer_categories, terrain_documents::{TerrainCanvas, TerrainDocumentIdentity}},
    resources::{SceneEditorNumericScrubMouseGuard, SceneEditorState},
    ui::{gltf_browser::matches_object, scene_context_menu::{SceneContextMenuState, SceneObjectKey, SceneObjectRow, SceneObjectTarget},
        scene_sidebar::TreeRowToggle}};
use bevy::{asset::io::{AssetSourceBuilder, AssetSourceId, memory::{Dir, MemoryAssetReader}}, prelude::*};
use feathrise_editor_ui::EditorButtonClick;
use feathrise_scene_content::{SCENE_SURFACE_FILE_NAME, TerrainId};
use feathrise_scene_content_facade::SceneContentPlugin;
use std::{path::Path, sync::Arc, time::{Duration, Instant}};

#[test]
fn surface_scene_tree_keeps_saved_sources_and_prefers_loaded_canvases() {
    let mut draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
    draft.surface = Some(surface_fixture(&draft.scene_id, &draft.folder, "旧场景主网格"));
    let legacy = EditorAuthoringSession { draft: Some(draft), ..default() };
    let mut inventory = LayerInventory::default();
    inventory.sync(&legacy, legacy.draft.as_ref().unwrap(), None);
    let root = tree_object(&legacy, &inventory, None, LayerList::Surface, 0, None, (&default(), None), default()).unwrap().0;
    assert!(matches!(root.key, SceneObjectKey::Surface { terrain: None, cold: None, .. }));

    let mut draft = legacy.draft.unwrap();
    let memory = Dir::default();
    let primary = draft.manifest.terrain_objects_for_edit()[0].clone();
    let [west, east] = ["west", "east"].map(|id| {
        let mut terrain = primary.clone();
        terrain.id = TerrainId::parse(id).unwrap();
        terrain.display_name = id.into();
        let folder = terrain.private_folder(&draft.scene_id);
        let path = format!("{folder}/{SCENE_SURFACE_FILE_NAME}");
        let asset = surface_fixture(&draft.scene_id, &folder, "同名湿泥");
        memory.insert_asset(Path::new(&path), serde_json::to_vec(&asset).unwrap());
        terrain.surface_path = Some(path);
        TerrainDocumentIdentity { manifest: terrain.source_manifest(&draft.manifest), folder, definition: Arc::new(terrain) }
    });
    draft.manifest.terrains = Some(Arc::from([west.definition.as_ref().clone(), east.definition.as_ref().clone()]));
    let mut app = App::new();
    app.register_asset_source(AssetSourceId::Default, AssetSourceBuilder::new(move || Box::new(MemoryAssetReader { root: memory.clone() })))
        .add_plugins((MinimalPlugins, AssetPlugin::default(), SceneContentPlugin))
        .insert_resource(EditorAuthoringSession { draft: Some(draft), ..default() })
        .insert_resource(inventory);
    let deadline = Instant::now() + Duration::from_secs(5);
    let cold = loop {
        app.update();
        let rows = app.world_mut().run_system_cached(surface_rows).unwrap();
        if rows.len() == 2 { break rows; }
        assert!(Instant::now() < deadline, "两个冷地表定义未完整显示: {rows:?}");
        std::thread::sleep(Duration::from_millis(1));
    };
    for ((target, _), expected) in cold.iter().zip([&west.definition.id, &east.definition.id]) {
        assert!(matches!(&target.key, SceneObjectKey::Surface { id, terrain: Some(owner), cold: Some(_), .. }
            if id == "wet_soil" && owner == expected));
    }
    assert!(!matches_object(&cold[0].0.key, &cold[1].0.key));
    check_cold_toggles(&mut app, &cold[0].0, &west.definition.id, &east.definition.id);

    // 两个网格在画布就绪后改名。西侧的删空结果仍压过旧文件，东侧仍按活动画布列出。
    let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
    let draft = session.draft.as_mut().unwrap();
    let mut empty = surface_fixture(&draft.scene_id, &west.folder, "已删除");
    empty.layers.clear();
    draft.terrain_documents.values.insert(west.definition.id.clone(), Arc::new(TerrainCanvas {
        identity: Some(west), surface: Some(empty), ..default()
    }));
    draft.surface = Some(surface_fixture(&draft.scene_id, &east.folder, "活动湿泥"));
    draft.terrain_documents.active = Some(east);
    for terrain in Arc::make_mut(draft.manifest.terrains.as_mut().unwrap()) {
        terrain.display_name.push_str("-renamed");
    }
    let loaded = app.world_mut().run_system_cached(surface_rows).unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].1, "活动湿泥");
    assert!(matches!(loaded[0].0.key, SceneObjectKey::Surface { cold: Some(_), .. }));
    assert!(matches_object(&cold[1].0.key, &loaded[0].0.key));
}

/// 未打开画布的同名同 ID 层由不同网格拥有，三个按钮均不能串到另一份来源。
fn check_cold_toggles(app: &mut App, target: &SceneObjectTarget, west: &TerrainId, east: &TerrainId) {
    use super::{LayerCategoryVisibility, components::{Row, SurfaceRowToggle}, systems};
    let session = app.world().resource::<EditorAuthoringSession>();
    if !layer_categories::surface_layer_supported(session.draft.as_ref().unwrap()) { return; }
    let scene = target.scene_id.clone();
    let revision = session.revision;
    app.insert_resource(SceneEditorState { open: true, selected_scene_id: Some(scene.clone()), ..default() })
        .init_resource::<SceneContextMenuState>()
        .init_resource::<SceneEditorNumericScrubMouseGuard>()
        .init_resource::<LayerCategoryVisibility>()
        .add_systems(Update, systems::toggle_layer_members);
    app.world_mut().spawn((Window { focused: true, ..default() }, bevy::window::PrimaryWindow));
    let row = app.world_mut().spawn((Row { list: LayerList::Surface, slot: 0 }, SceneObjectRow(Some(target.clone())))).id();
    let click = |app: &mut App, toggle| {
        let button = app.world_mut().spawn((SurfaceRowToggle(toggle), ChildOf(row), EditorButtonClick::triggered())).id();
        app.update();
        app.world_mut().despawn(button);
    };
    let assert_state = |app: &App, west_state, edits| {
        let session = app.world().resource::<EditorAuthoringSession>();
        let draft = session.draft.as_ref().unwrap();
        assert!(draft.terrain_documents.active.is_none());
        assert_eq!(layer_categories::surface_layer_state(draft, Some(west), "wet_soil"), west_state);
        assert_eq!(layer_categories::surface_layer_state(draft, Some(east), "wet_soil"), (true, false));
        assert_eq!(session.revision, revision + edits);
        assert_eq!(session.undo.len(), edits as usize);
    };
    click(app, TreeRowToggle::Visibility);
    let eyes = app.world().resource::<LayerCategoryVisibility>();
    assert!(eyes.surface_hidden(&scene, Some(west), "wet_soil"));
    assert!(!eyes.surface_hidden(&scene, Some(east), "wet_soil"));
    assert_state(app, (true, false), 0);
    click(app, TreeRowToggle::Participation);
    assert_state(app, (false, false), 1);
    click(app, TreeRowToggle::Lock);
    assert_state(app, (false, false), 1); // 作者变更后冻结的树行先失效。
    let fresh = app.world_mut().run_system_cached(surface_rows).unwrap()[0].0.clone();
    app.world_mut().get_mut::<SceneObjectRow>(row).unwrap().0 = Some(fresh);
    click(app, TreeRowToggle::Lock);
    assert_state(app, (false, true), 2);
}

fn surface_rows(session: Res<EditorAuthoringSession>, mut inventory: ResMut<LayerInventory>,
    assets: VegetationCatalogAssets) -> Vec<(SceneObjectTarget, String)> {
    let draft = session.draft.as_ref().unwrap();
    inventory.sync(&session, draft, Some(&assets));
    (0..inventory.count(AuthorLayerCategory::Surface)).filter_map(|index| {
        let (row, _) = tree_object(&session, &inventory, Some(&assets), LayerList::Surface, index, None, (&default(), None), default())?;
        let SceneObjectKey::Surface { index, .. } = &row.key else { unreachable!(); };
        let definition = assets.surface_row_definition(draft, &row.key).unwrap();
        assert_eq!(definition.layers[*index].label, row.name);
        let name = row.name.clone();
        Some((row, name))
    }).collect()
}
