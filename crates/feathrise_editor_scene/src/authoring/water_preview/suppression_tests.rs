//! GLB预览替代权限的显隐回归：同图独立根、兄弟/子实例、空水网和切源均保留各自所有权。

use feathrise_scene_content::{ActiveDynamicScene, SceneId, SceneTerrainDescriptor, SceneTerrainKind, TerrainId};
use feathrise_scene::{
    DynamicWaterMaterial, DynamicWaterStatus, PaintedWaterPurpose, PaintedWaterSurface,
    PaintedWaterSurfaceSpawn, WaterGpuUploadQueue, WaterGpuUploadReceipts, WaterSurfaceKind,
};
use feathrise_scene_core::residency::SceneInstanceOwner;
use std::sync::Arc;

use super::super::resources::{
    EditorAuthoringSession, PendingWaterPreviewBatch, WaterPreviewRuntimeTarget,
    WaterPreviewSource, WaterPreviewState,
};
use super::*;

fn surface(map: &SceneId, purpose: PaintedWaterPurpose) -> PaintedWaterSurface {
    PaintedWaterSurface { scene_id: map.clone(), layer_id: "lake".into(), kind: WaterSurfaceKind::Still, purpose }
}

#[derive(Resource)]
struct ResolvedScope(WaterPreviewSource, WaterPreviewRuntimeTarget);

/// 真实初次采用与Added系统都调用此助手；测试只注入已解析owner，不扩张场景私有状态接口。
fn apply_resolved_scope(
    mut commands: Commands,
    scope: Res<ResolvedScope>,
    mut preview: ResMut<WaterPreviewState>,
    surfaces: Query<(Entity, &PaintedWaterSurface, &Visibility, Option<&SceneInstanceOwner>)>,
) {
    for surface in &surfaces {
        hide_replaced_surface(&mut commands, &mut preview, &scope.0, scope.1, surface);
    }
}

#[test]
fn glb_replacement_hides_only_exact_owner_and_preserves_same_scene_root_siblings_and_submaps() {
    let mut app = App::new();
    let map = SceneId::parse("preview-owned-water").unwrap();
    let selected = app.world_mut().spawn_empty().id();
    let sibling = app.world_mut().spawn_empty().id();
    let same_source_child = app.world_mut().spawn_empty().id();
    app.insert_resource(ResolvedScope(WaterPreviewSource { scene_id: map.clone(),
        terrain_id: Some(TerrainId::parse("glb-canvas").unwrap()) }, WaterPreviewRuntimeTarget::Instance(selected)))
        .init_resource::<WaterPreviewState>().add_systems(Update, apply_resolved_scope);
    let own = app.world_mut().spawn((surface(&map, PaintedWaterPurpose::Runtime), Visibility::Visible, SceneInstanceOwner(selected))).id();
    let root = app.world_mut().spawn((surface(&map, PaintedWaterPurpose::Runtime), Visibility::Inherited)).id();
    let sibling_water = app.world_mut().spawn((surface(&map, PaintedWaterPurpose::Runtime), Visibility::Inherited, SceneInstanceOwner(sibling))).id();
    let child_water = app.world_mut().spawn((surface(&map, PaintedWaterPurpose::Runtime), Visibility::Inherited, SceneInstanceOwner(same_source_child))).id();
    let foreign_scene = SceneId::parse("preview-other-map").unwrap();
    let foreign = app.world_mut().spawn((surface(&foreign_scene, PaintedWaterPurpose::Runtime), Visibility::Inherited, SceneInstanceOwner(selected))).id();
    let author = app.world_mut().spawn((surface(&map, PaintedWaterPurpose::EditorPreview), Visibility::Inherited, SceneInstanceOwner(selected))).id();
    app.update();
    app.update(); // 同一正式实体不能把已隐藏状态再次登记为“原始可见性”。
    assert_eq!(app.world().get::<Visibility>(own), Some(&Visibility::Hidden));
    for entity in [root, sibling_water, child_water, foreign, author] {
        assert_eq!(app.world().get::<Visibility>(entity), Some(&Visibility::Inherited));
    }
    assert_eq!(app.world().resource::<WaterPreviewState>().hidden_runtime_entities, vec![(own, Visibility::Visible)]);
}

fn glb_fixture() -> (App, SceneId) {
    let draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
    let map = draft.scene_id.clone();
    let source = WaterPreviewSource { scene_id: map.clone(), terrain_id: None };
    let mut preview = WaterPreviewState::default();
    preview.retarget(Some(map.clone()), 8, 0);
    preview.pending = Some(PendingWaterPreviewBatch {
        source, water_revision: 8, terrain_revision: 0, preset_revision: 0,
        remaining: default(), staged: Vec::new(), warmup_entities: Vec::new(), triangle_count: 0, ticket: None,
    }); // 空完整批次代表删除全部水，仍须真正替代这一GLB来源的旧正式水。
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .insert_resource(State::new(ScenePhase::Active))
        .insert_resource(SceneEditorState { open: true, selected_scene_id: Some(map.clone()), ..default() })
        .insert_resource(EditorAuthoringSession { draft: Some(draft), water_revision: 8, ..default() })
        .insert_resource(ActiveDynamicScene { scene_id: Some(map.clone()) })
        .insert_resource(preview)
        .init_resource::<DynamicWaterStatus>()
        .init_resource::<Assets<Mesh>>().init_resource::<Assets<DynamicWaterMaterial>>()
        .init_resource::<WaterGpuUploadQueue>().init_resource::<WaterGpuUploadReceipts>()
        .add_systems(Update, (poll_water_preview_rebuild, suppress_new_runtime_water_surfaces).chain());
    (app, map)
}

#[test]
fn empty_water_preview_adoption_and_cleanup_do_not_dirty_assets() {
    use bevy::ecs::{change_detection::DetectChanges, system::RunSystemOnce};

    for stale in [false, true] {
        let (mut app, map) = glb_fixture();
        app.init_resource::<DynamicClipmapWaterDraft>();
        if stale {
            app.world_mut().resource_mut::<EditorAuthoringSession>().water_revision += 1;
        }
        let versions = |app: &App| (
            app.world().get_resource_ref::<Assets<Mesh>>().unwrap().last_changed(),
            app.world().get_resource_ref::<Assets<DynamicWaterMaterial>>().unwrap().last_changed(),
            app.world().get_resource_ref::<WaterGpuUploadQueue>().unwrap().last_changed(),
        );
        let before = versions(&app);
        app.world_mut().increment_change_tick();
        app.update();
        let preview = app.world().resource::<WaterPreviewState>();
        assert!(preview.pending.is_none());
        assert_eq!(preview.ready_for(&map, 8, 0), !stale);
        assert_eq!(versions(&app), before, "空水面采用或淘汰不应触发资产重验");
        app.world_mut().run_system_once(clear_water_previews).unwrap();
        assert_eq!(versions(&app), before, "无候选的离图清理也不能标记全局写入");
    }
}

#[test]
fn empty_glb_preview_replaces_legacy_root_and_its_later_formal_hot_reload() {
    let (mut app, map) = glb_fixture();
    let root = app.world_mut().spawn((surface(&map, PaintedWaterPurpose::Runtime), Visibility::Inherited)).id();
    let owner = app.world_mut().spawn_empty().id();
    let child = app.world_mut().spawn((surface(&map, PaintedWaterPurpose::Runtime), Visibility::Inherited, SceneInstanceOwner(owner))).id();
    app.update();
    let preview = app.world().resource::<WaterPreviewState>();
    assert!(preview.ready_for(&map, 8, 0));
    assert!(preview.spawns.is_empty());
    assert!(preview.replacement_source.is_some(), "零三角形的合法删除预览也要拥有明确替代来源");
    assert_eq!(app.world().get::<Visibility>(root), Some(&Visibility::Hidden));
    assert_eq!(app.world().get::<Visibility>(child), Some(&Visibility::Inherited));
    let reloaded = app.world_mut().spawn((surface(&map, PaintedWaterPurpose::Runtime), Visibility::Visible)).id();
    app.update();
    assert_eq!(app.world().get::<Visibility>(reloaded), Some(&Visibility::Hidden));
    assert_eq!(app.world().resource::<WaterPreviewState>().hidden_runtime_entities.len(), 2);
}

#[test]
fn water_category_hides_and_restores_installed_glb_preview_without_regeneration() {
    use crate::authoring::layer_categories;
    use feathrise_scene_content::{SceneContentHandles, SceneContentRegistry, SceneManifestAsset};

    let (mut app, map) = glb_fixture();
    if !layer_categories::supported(app.world().resource::<EditorAuthoringSession>().draft.as_ref().unwrap()) {
        return; // 公开锁定的旧 SDK 没有分类可写状态。
    }
    let mut saved = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
    app.init_resource::<Assets<SceneManifestAsset>>();
    let handle = app.world_mut().resource_mut::<Assets<SceneManifestAsset>>().add(saved.manifest.clone());
    app.insert_resource(SceneContentRegistry {
        scenes: [(map.clone(), SceneContentHandles {
            manifest: handle.clone(), portals: default(), placements: default(),
            characters_path: None, surface: None, vegetation: None, water: None, boundaries: None,
        })].into(), ..default()
    });
    app.update(); // 先采用现有来源，后续分类显隐不应变更采用身份。
    let author = app.world_mut().spawn((EditorWaterPreview,
        surface(&map, PaintedWaterPurpose::EditorPreview), Visibility::Inherited)).id();
    app.world_mut().resource_mut::<WaterPreviewState>().spawns.push(PaintedWaterSurfaceSpawn {
        entity: author, mesh: default(), material: default(), additional_meshes: Vec::new(), additional_entities: Vec::new(),
    });
    // 游戏读取自己的已加载清单，关闭再打开应当恢复仍在草稿中的关闭状态。
    for (open, enabled, visibility) in [(true, false, Visibility::Hidden), (false, false, Visibility::Inherited),
        (true, false, Visibility::Hidden), (true, true, Visibility::Inherited)] {
        app.world_mut().resource_mut::<SceneEditorState>().open = open;
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        layer_categories::set_state(session.draft.as_mut().unwrap(), false, (enabled, false)).unwrap();
        app.update();
        assert_eq!(app.world().get::<Visibility>(author), Some(&visibility));
        let preview = app.world().resource::<WaterPreviewState>();
        assert!(preview.ready_for(&map, 8, 0));
        assert_eq!(preview.spawns[0].entity, author);
    }
    layer_categories::set_state(&mut saved, false, (false, false)).unwrap();
    app.world_mut().resource_mut::<Assets<SceneManifestAsset>>().insert(handle.id(), saved.manifest).unwrap();
    app.world_mut().resource_mut::<SceneEditorState>().open = false;
    app.update();
    assert_eq!(app.world().get::<Visibility>(author), Some(&Visibility::Hidden), "游戏清单关闭时草稿的启用不能显示水面");
}

#[test]
fn leaving_glb_source_restores_formal_visibility_and_retires_author_preview() {
    for destination in [SceneTerrainKind::Empty, SceneTerrainKind::SparseClipmap, SceneTerrainKind::Gltf] {
        let (mut app, map) = glb_fixture();
        let root = app.world_mut().spawn((surface(&map, PaintedWaterPurpose::Runtime), Visibility::Visible)).id();
        app.update();
        let author = app.world_mut().spawn((EditorWaterPreview,
            surface(&map, PaintedWaterPurpose::EditorPreview), Visibility::Inherited)).id();
        app.world_mut().resource_mut::<WaterPreviewState>().spawns.push(PaintedWaterSurfaceSpawn {
            entity: author, mesh: default(), material: default(), additional_meshes: Vec::new(), additional_entities: Vec::new(),
        });
        {
            let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
            let draft = session.draft.as_mut().unwrap();
            if destination == SceneTerrainKind::Gltf {
                let mut object = draft.manifest.terrain_objects_for_edit()[0].clone();
                object.id = TerrainId::parse("next-glb-canvas").unwrap();
                object.terrain.kind = destination;
                let manifest = object.source_manifest(&draft.manifest);
                draft.terrain_documents.active = Some(super::super::terrain_documents::TerrainDocumentIdentity {
                    definition: Arc::new(object.clone()), manifest, folder: draft.folder.clone(),
                });
                draft.manifest.terrains = Some(Arc::from([object]));
                draft.manifest.terrain = SceneTerrainDescriptor::empty();
            } else {
                draft.manifest.terrain.kind = destination;
            }
        }
        app.update();
        assert_eq!(app.world().get::<Visibility>(root), Some(&Visibility::Visible), "{destination:?}");
        let preview = app.world().resource::<WaterPreviewState>();
        assert!(preview.replacement_source.is_none());
        assert!(preview.replacement_target.is_none());
        assert!(preview.hidden_runtime_entities.is_empty());
        assert!(preview.spawns.is_empty());
        assert_eq!(app.world().get::<Visibility>(author), Some(&Visibility::Hidden));
        assert!(app.world().get::<PaintedWaterSurface>(author).is_none(), "退役预览不能继续参与互动或被再次显示");
    }
}

#[test]
fn late_glb_batch_cannot_adopt_on_another_canvas_with_identical_revision_numbers() {
    let (mut app, map) = glb_fixture();
    {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        let draft = session.draft.as_mut().unwrap();
        let mut object = draft.manifest.terrain_objects_for_edit()[0].clone();
        object.id = TerrainId::parse("other-canvas").unwrap();
        let manifest = object.source_manifest(&draft.manifest);
        draft.terrain_documents.active = Some(super::super::terrain_documents::TerrainDocumentIdentity {
            definition: Arc::new(object.clone()), manifest, folder: draft.folder.clone(),
        });
        draft.manifest.terrains = Some(Arc::from([object]));
    }
    let root = app.world_mut().spawn((surface(&map, PaintedWaterPurpose::Runtime), Visibility::Inherited)).id();
    app.update();
    let preview = app.world().resource::<WaterPreviewState>();
    assert!(!preview.ready_for(&map, 8, 0));
    assert!(preview.pending.is_none());
    assert!(preview.replacement_source.is_none());
    assert_eq!(app.world().get::<Visibility>(root), Some(&Visibility::Inherited));
}

#[test]
fn private_glb_replacement_never_falls_back_to_the_ready_scene_root() {
    let (mut app, map) = glb_fixture();
    {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        let draft = session.draft.as_mut().unwrap();
        let mut object = draft.manifest.terrain_objects_for_edit()[0].clone();
        object.id = TerrainId::parse("private-glb").unwrap();
        let manifest = object.source_manifest(&draft.manifest);
        draft.terrain_documents.active = Some(super::super::terrain_documents::TerrainDocumentIdentity {
            definition: Arc::new(object.clone()), manifest, folder: draft.folder.clone(),
        });
        draft.manifest.terrains = Some(Arc::from([object]));
        draft.manifest.terrain = SceneTerrainDescriptor::empty();
    }
    let source = current_source(app.world().resource::<EditorAuthoringSession>()).unwrap();
    app.world_mut().resource_mut::<WaterPreviewState>().pending.as_mut().unwrap().source = source;
    app.insert_resource(DynamicWaterStatus { scene_id: Some(map.clone()), phase: feathrise_scene::DynamicWaterPhase::Ready,
        desired_generation: 3, applied_generation: 3, ..default() });
    let root = app.world_mut().spawn((surface(&map, PaintedWaterPurpose::Runtime), Visibility::Inherited)).id();
    app.update();
    let preview = app.world().resource::<WaterPreviewState>();
    assert!(preview.replacement_source.is_some());
    assert!(preview.replacement_target.is_none(), "私有实例尚不存在时不能回退到同图根owner");
    assert_eq!(app.world().get::<Visibility>(root), Some(&Visibility::Inherited));
    let added_root = app.world_mut().spawn((surface(&map, PaintedWaterPurpose::Runtime), Visibility::Visible)).id();
    app.update();
    assert_eq!(app.world().get::<Visibility>(added_root), Some(&Visibility::Visible));
    assert!(app.world().resource::<WaterPreviewState>().hidden_runtime_entities.is_empty());
}
