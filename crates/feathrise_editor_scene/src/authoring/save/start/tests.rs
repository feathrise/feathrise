//! 大批摆放快照与多地形保存失败回归。
use crate::components::EditorPlacedAsset;
use crate::authoring::content_bindings::ContentTerrainFollowState;
use bevy::world_serialization::WorldAsset;
use feathrise_scene_content::{
    ScenePlacementRecord,
}; // 构造独立摆放记录。

use super::*; // 直接验证父模块保存门与私有分帧辅助。
fn placement_record(id: impl Into<String>) -> ScenePlacementRecord {
    ScenePlacementRecord {
        collision_layer: Default::default(), mesh_lod: None,
        terrain_binding: None,
        editor: Default::default(),
        terrain_patch: None,
        id: id.into(),                           // 调用方指定稳定placement身份。
        asset_path: "gltf/river.glb".to_owned(), // 当前草稿精确Scene0来源。
        asset_target: Default::default(),        // 使用完整场景。
        building_preset_id: None,                // 保存水证据不依赖建筑目录。
        courtyard: None,                         // 独立摆放记录不属于任何院落副本。
        translation: [0.0, 0.0, 0.0],            // 原始作者平移快照。
        height_mode: feathrise_scene_content::ScenePlacementHeightMode::FixedHeight, // 保存水证据测试不等待R16跟随。
        terrain_offset: 0.0,                   // 固定高度不携带离地偏移。
        yaw_degrees: 0.0,                      // 原始作者Y轴旋转快照。
        scale: [1.0, 1.0, 1.0],                // 原始作者三轴缩放快照。
    }
}

#[test]
fn placement_save_captures_more_than_the_old_limit_with_one_frame_budget() {
    use bevy::ecs::system::SystemState;

    let mut world = World::new();
    let mut session = EditorAuthoringSession {
        draft: Some(crate::authoring::test_heightfield_draft(std::sync::Arc::new(vec![0; 121]))),
        ..Default::default()
    };
    let total = 8193_usize;
    let source = &mut session.draft.as_mut().unwrap().placements;
    source.placements.clear();
    for index in 0..total {
        let id = format!("placement-{index:04}");
        let record = placement_record(id.clone());
        source.placements.push(record);
        let root = world.spawn((EditorPlacedAsset, Transform::from_xyz(index as f32, 0.0, 0.0))).id();
        session.placement_previews.insert(id, root);
    }
    let mut state = SystemState::<placement_snapshot::PlacementPreviewRoots<'_, '_>>::new(&mut world);
    let roots = state.get(&world).expect("验收查询包含真实预览根");
    let mut capture = placement_snapshot::PlacementSaveCapture::default();
    let frames = (2 * total).div_ceil(placement_snapshot::RECORD_BUDGET);
    for frame in 1..=frames {
        assert_eq!(capture.step(&session, &roots), frame == frames);
    }
    let source = &session.draft.as_ref().unwrap().placements;
    let (saved, previews) = capture.take(source);
    assert_eq!(saved.placements, source.placements);
    assert_eq!(previews.len(), total);
    let (last_id, last_root) = session.placement_previews.last_key_value().unwrap();
    let captured_last = previews.last().unwrap();
    assert_eq!((&captured_last.id, captured_last.root), (last_id, *last_root));
    assert!(captured_last.matches_world(&world, &source.scene_id));
}

fn save_preflight_app(draft: crate::authoring::EditorSceneDraft) -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default()))
        .init_asset::<WorldAsset>()
        .insert_resource(SceneEditorState {
            open: true,
            selected_scene_id: Some(draft.scene_id.clone()),
            save_requested: true,
            close_requested: true,
            dirty: true,
            ..default()
        })
        .insert_resource(EditorAuthoringSession {
            draft: Some(draft),
            revision: 7,
            ..default()
        })
        .insert_resource(feathrise_editor_scene_io::SCENE_IO)
        .init_resource::<DraftSaveTask>()
        .init_resource::<GlobalEnvironmentAuthoringState>()
        .init_resource::<GlobalEnvironmentSaveTask>()
        .init_resource::<VegetationCompileState>()
        .init_resource::<SceneDeletionTask>()
        .init_resource::<ActiveDynamicScene>()
        .init_resource::<DynamicWaterStatus>()
        .init_resource::<ScenePlacementRuntimeStatus>()
        .init_resource::<WaterPreviewState>()
        .init_resource::<TerrainPreviewState>()
        .init_resource::<TerrainLiveApplyState>()
        .init_resource::<PlacementTerrainFollowState>()
        .init_resource::<WaterFileHandoff>()
        .init_resource::<WaterBrushStroke>()
        .init_resource::<ContentTerrainFollowState>()
        .init_resource::<super::super::SceneSaveReport>()
        .add_systems(Update, (super::super::start_global_environment_save, start_draft_save).chain());
    app
}

#[test]
fn scene_retry_with_only_global_changes_still_uses_scene_preflight() {
    let draft = crate::authoring::test_heightfield_draft(vec![0; 121].into());
    let map = draft.scene_id.clone();
    let mut app = save_preflight_app(draft);
    app.world_mut().resource_mut::<WaterFileHandoff>().mark_placement_unresolved(map.clone(), "正式摆放未采用".into());
    let mut global = app.world_mut().resource_mut::<GlobalEnvironmentAuthoringState>();
    global.dirty = true;
    global.draft.schema_version = 0; // 即使独立入口误消费，也只能在预检拒绝，不能写实际配置。
    assert!(!app.world().resource::<EditorAuthoringSession>().has_scene_changes());
    app.world_mut().resource_mut::<ContentTerrainFollowState>().failure = Some("场景重试进入原预检".into());
    app.update();
    let editor = app.world().resource::<SceneEditorState>();
    assert!(editor.dirty && !editor.save_requested && editor.status.contains("场景重试进入原预检"));
    assert_eq!(app.world().resource::<GlobalEnvironmentSaveTask>().ticket, 0);
    assert_eq!(app.world().resource::<EditorAuthoringSession>().successful_save_sequence, 0);
    assert!(app.world().resource::<WaterFileHandoff>().placement_retry_required_for(&map));
    let files = super::super::latest_files(app.world()).unwrap();
    assert!(files.iter().any(|file| file.document.kind == feathrise_editor_core::save_report::SaveKind::Scene));
    assert!(files.iter().any(|file| file.document.kind == feathrise_editor_core::save_report::SaveKind::Global));
}

#[test]
fn blocked_glb_deletion_stops_immediately_while_skipped_files_finish_in_later_frames() {
    use crate::ui::scene_documents::{SceneDocumentSnapshot, SceneDocuments};
    use feathrise_editor_core::save_report::{SaveOperation, SaveState};
    use std::time::{Duration, Instant};
    let temp = super::super::tests::SaveTransactionTestDirectory::new();
    let path = "blocked.glb";
    std::fs::write(temp.path.join(path), b"blocked").unwrap();
    let pending = feathrise_editor_scene_files::capture_deletion(&temp.path, "removed".into(), path.into()).unwrap();
    let mut draft = crate::authoring::test_heightfield_draft(vec![0; 121].into());
    std::sync::Arc::make_mut(&mut draft.glb_deletions).insert(pending.placement_id.clone(), pending);
    draft.placements.placements = (0..=placement_snapshot::RECORD_BUDGET).map(|i| placement_record(format!("house-{i}"))).collect();
    draft.placement_glb_hash = Some("未写入模型".into());
    let main = draft.placements_path();
    let mut app = save_preflight_app(draft);
    let mut other = crate::authoring::test_heightfield_draft(vec![0; 121].into());
    other.scene_id = feathrise_scene_content::SceneId::parse("MAP-parked").unwrap();
    let mut record = placement_record("referenced");
    record.asset_path = path.into();
    other.placements.placements = vec![record];
    let mut docs = SceneDocuments::default();
    docs.parked.insert(other.scene_id.clone(), SceneDocumentSnapshot::with_test_session(EditorAuthoringSession {
        draft: Some(other), ..default()
    }));
    app.insert_resource(docs).insert_resource(feathrise_editor_source_glb::deletion_backend());
    let limit = Instant::now() + Duration::from_secs(5);
    loop {
        app.update();
        let editor = app.world().resource::<SceneEditorState>();
        if !editor.save_requested || editor.status.contains("未执行") { break; }
        assert!(Instant::now() < limit, "{}", editor.status);
        std::thread::yield_now();
    }
    let editor = app.world().resource::<SceneEditorState>();
    assert!(!editor.save_requested && !editor.close_requested && editor.status.contains("MAP-parked"));
    let blocked = |app: &App| {
        let files = super::super::latest_files(app.world()).unwrap();
        assert!(files.iter().all(|row| row.document.ticket == 0 && row.state == SaveState::Skipped));
        assert_eq!(files.iter().filter(|row| row.operation == SaveOperation::Delete && row.path.ends_with(path)
            && row.detail.as_deref().is_some_and(|detail| detail.contains("MAP-parked"))).count(), 1);
    };
    blocked(&app);
    // 占用在下一帧已经消失。原请求只可继续补全清单，不得再次尝试保存或删除。
    app.world_mut().remove_resource::<SceneDocuments>();
    app.world_mut().resource_mut::<ContentTerrainFollowState>().failure = Some("拒绝后不应再预检".into());
    loop {
        app.update();
        let mut report = app.world_mut().resource_mut::<super::super::SceneSaveReport>();
        report.settle(&WaterFileHandoff::default());
        assert_eq!(report.request_generation(), 1);
        if report.scene_files().unwrap().1.iter().any(|file| file.path.ends_with(&main)) { break; }
        assert!(Instant::now() < limit, "分帧补齐的场景主文件未到达");
        std::thread::yield_now();
    }
    blocked(&app);
    assert_eq!(app.world().resource::<DraftSaveTask>().ticket, 0);
    assert_eq!(std::fs::read(temp.path.join(path)).unwrap(), b"blocked");
}

#[test]
fn multi_terrain_content_failure_cancels_save_and_close_with_error_receipt() {
    use crate::types::{EditorStatusKind, EditorStatusOperation};
    use feathrise_scene_content::{SceneTerrainDescriptor, TerrainId};

    let mut draft = crate::authoring::test_heightfield_draft(vec![0; 121].into());
    let scene_id = draft.scene_id.clone();
    let mut objects = draft.manifest.terrain_objects_for_edit().to_vec();
    let mut second = objects[0].clone();
    second.id = TerrainId::parse("second-terrain").unwrap();
    objects.push(second);
    draft.manifest.terrain = SceneTerrainDescriptor::empty();
    draft.manifest.terrains = Some(objects.into()); // 使用真实多地形容器，不借用旧单地形保存路径。
    let mut app = save_preflight_app(draft);
    app.world_mut()
        .resource_mut::<ContentTerrainFollowState>()
        .failure = Some("关联地形second-terrain不存在".into());

    app.update(); // 运行正式保存入口；失败必须在冻结快照或启动磁盘任务之前收口。
    let editor = app.world().resource::<SceneEditorState>();
    assert!(editor.open && editor.dirty);
    assert!(!editor.save_requested && !editor.close_requested);
    let receipt = editor.status_results[EditorStatusOperation::SceneSave.slot()]
        .as_ref()
        .expect("关联失败必须形成统一底栏可保留的保存回执");
    assert_eq!(receipt.kind, EditorStatusKind::Error);
    assert_eq!(receipt.scene_id.as_ref(), Some(&scene_id));
    assert!(receipt.detail.contains("second-terrain"));
    let files = super::super::latest_files(app.world()).unwrap();
    assert!(!files.is_empty());
    assert!(files.iter().all(|file| file.document.ticket == 0 && file.document.revision == 7
        && file.state == feathrise_editor_core::save_report::SaveState::Skipped));
    assert!(files.iter().any(|file| file.detail.as_deref().is_some_and(|detail| detail.contains("second-terrain"))));
    let sequence = receipt.sequence;
    let session = app.world().resource::<EditorAuthoringSession>();
    assert!(!session.saving);
    assert_eq!(session.revision, 7);
    assert_eq!(session.successful_save_sequence, 0);
    assert_eq!(session.draft.as_ref().unwrap().manifest.terrain_count(), 2);
    let save = app.world().resource::<DraftSaveTask>();
    assert!(save.task.is_none());
    assert_eq!(save.ticket, 0); // 未启动任何IO事务，也未推进保存票据。
    assert_eq!(app.world().resource::<super::super::SceneSaveReport>().request_generation(), 1);

    app.update();
    let editor = app.world().resource::<SceneEditorState>();
    assert_eq!(
        editor.status_results[EditorStatusOperation::SceneSave.slot()]
            .as_ref()
            .unwrap()
            .sequence,
        sequence,
    ); // 请求已停止，稳定失败帧不能重复发布错误或重新启动保存。
    assert!(app.world().resource::<DraftSaveTask>().task.is_none());
    assert_eq!(app.world().resource::<super::super::SceneSaveReport>().request_generation(), 1);
    app.world_mut().resource_mut::<SceneEditorState>().save_requested = true;
    app.update();
    assert_eq!(app.world().resource::<super::super::SceneSaveReport>().request_generation(), 2);
    assert_eq!(app.world().resource::<DraftSaveTask>().ticket, 0);
}
