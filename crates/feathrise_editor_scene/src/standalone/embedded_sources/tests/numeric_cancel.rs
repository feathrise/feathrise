//! 实际数值事务与正式完整快照交接；取消后的权威值不得被同一旧修订的迟到编码覆盖。
use crate::standalone::embedded_sources::ScenePreviewSourcesPlugin;
use bevy::prelude::*;
use feathrise_editor_embedded_preview::embedded_snapshot::{*, test_support::{Capture, SnapshotWorker, encode}};
use crate::standalone::embedded_sources::snapshot;
use crate::{authoring::EditorAuthoringSession, resources::SceneEditorState,
    ui::placement_transform::{PlacementTransformField, handle_placement_transform_numeric_input},
    viewport::placement_move::interaction_tests as original};
use bevy::tasks::AsyncComputeTaskPool;
use feathrise_scene_content::embedded_snapshot::SceneSnapshot;
use feathrise_editor_ui::{NumericInputChanged, NumericInputCommitOutcome, NumericInputCommitSource,
    NumericInputCommitted, NumericInputScrubSensitivityChanged, NumericInputScrubSensitivityCommitted,
    NumericInputSetValue, NumericValue};
use std::{sync::Arc, time::{Duration, Instant}};

fn change(app: &mut App, input: Entity, value: f32) {
    app.world_mut().write_message(NumericInputChanged { entity: input, value: NumericValue::F32(value) });
    app.update();
}
fn finish(app: &mut App, input: Entity, value: f32, outcome: NumericInputCommitOutcome) {
    app.world_mut().write_message(NumericInputCommitted { entity: input, value: NumericValue::F32(value),
        outcome, source: NumericInputCommitSource::Scrub, changed: true, edited: true });
    app.update();
}
fn settle(app: &mut App) -> Arc<EmbeddedSnapshot> {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        app.update();
        let state = app.world().resource::<EmbeddedSnapshotState>();
        assert!(state.error.is_none(), "{:?}", state.error);
        if ready_is_current(app.world()) { return state.ready.as_ref().unwrap().clone(); }
        assert!(Instant::now() < until, "取消后的完整来源必须有限时间收口");
        std::thread::sleep(Duration::from_millis(1));
    }
}
fn x(snapshot: &EmbeddedSnapshot) -> f32 {
    let value: SceneSnapshot = serde_json::from_slice(&snapshot.bytes).unwrap();
    value.placements.placements[0].translation[0]
}

#[test]
fn numeric_cancel_invalidates_late_full_snapshot_and_keeps_committed_authority() {
    let (mut app, root, _) = original::app();
    // 移动夹具同时保留算法规格；完整快照须冻结当前合法的独立Clipmap画布，
    // 不能把旧主地形字段和对象列表一起冒充可发布的场景文档。
    {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        let draft = session.draft.as_mut().unwrap();
        let mut object = draft.manifest.terrain_objects_for_edit()[0].clone();
        object.terrain.height_path = Some(feathrise_scene_content::sparse_height_manifest_asset_path(&draft.scene_id));
        object.terrain.collision_lods = feathrise_scene_content::default_collision_lods_for_resolution(object.terrain.resolution);
        draft.manifest.terrains = Some(vec![object.clone()].into());
        draft.terrain_documents.active = Some(crate::authoring::terrain_documents::TerrainDocumentIdentity {
            manifest: object.source_manifest(&draft.manifest), definition: Arc::new(object), folder: draft.folder.clone(),
        });
        draft.manifest.terrain = feathrise_scene_content::SceneTerrainDescriptor::empty();
        feathrise_scene_content::validate_terrain_objects(&draft.manifest).unwrap();
    }
    app.init_resource::<feathrise_editor_core::EditorSettings>()
        .add_message::<NumericInputChanged>().add_message::<NumericInputCommitted>()
        .add_message::<NumericInputScrubSensitivityChanged>().add_message::<NumericInputScrubSensitivityCommitted>()
        .add_message::<NumericInputSetValue>()
        .add_systems(Update, handle_placement_transform_numeric_input.in_set(crate::SceneEditorSystemSet::Tasks))
        .add_plugins((ScenePreviewSourcesPlugin, SnapshotCapturePlugin));
    let input = app.world_mut().spawn(PlacementTransformField::TranslationX).id();
    app.world_mut().resource_mut::<EmbeddedSnapshotState>().enabled = true;
    assert_eq!(x(&settle(&mut app)), 5.0);

    change(&mut app, input, 9.0);
    assert!(snapshot::busy_reason(app.world()).is_some(), "业务scrub独立于实体鼠标guard阻止完整捕获");
    assert!(!ready_is_current(app.world()));
    finish(&mut app, input, 9.0, NumericInputCommitOutcome::Accepted);
    assert_eq!(x(&settle(&mut app)), 9.0);
    assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 1);

    change(&mut app, input, 10.0);
    let old_revision = app.world().resource::<EditorAuthoringSession>().revision;
    let state = app.world().resource::<EmbeddedSnapshotState>();
    assert!(state.pending && app.world().resource::<SnapshotWorker>().capture.is_none() && app.world().resource::<SnapshotWorker>().task.is_none());
    let old_snapshot_revision = state.revision;
    // 故意冻结真实临时10的生产格式，模拟此前已经跨入后台的编码任务；仅控制完成时机。
    let source = snapshot::source_identity(app.world()).unwrap();
    let mut captured = Capture::new(app.world(), source.clone()).unwrap();
    while !captured.step(app.world()).unwrap() {}
    assert_eq!(captured.placements.placements[0].translation[0], 10.0);
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    app.world_mut().resource_mut::<SnapshotWorker>().task = Some(AsyncComputeTaskPool::get().spawn(async move {
        receiver.recv_timeout(Duration::from_secs(5)).unwrap();
        let result = encode(captured).map(|bytes| Arc::new(EmbeddedSnapshot {
            scene_id: source.scene_id.0.clone(), author_revision: old_snapshot_revision, bytes: Arc::new(bytes), pose_targets: Default::default() }));
        (source, old_snapshot_revision, result)
    }));
    finish(&mut app, input, 10.0, NumericInputCommitOutcome::Canceled);
    let session = app.world().resource::<EditorAuthoringSession>();
    assert!(session.revision > old_revision, "回滚是新权威值，不能继续给临时10的快照信用");
    assert_eq!(session.draft.as_ref().unwrap().placements.placements[0].translation[0], 9.0);
    assert_eq!(session.undo.len(), 1, "取消不生成第二条历史");
    assert!(session.redo.is_empty());
    assert_eq!(session.successful_save_sequence, 0);
    assert!(app.world().resource::<SceneEditorState>().dirty, "保留第一笔未保存提交的dirty");
    assert_eq!(app.world().get::<Transform>(root).unwrap().translation.x, 9.0);
    assert!(snapshot::busy_reason(app.world()).is_none(), "取消后业务忙门必须归还");
    assert!(!ready_is_current(app.world()), "旧10的任务完成前不能发起预览");
    sender.send(()).unwrap();
    let ready = settle(&mut app);
    assert!(ready.author_revision > old_snapshot_revision);
    assert_eq!(x(&ready), 9.0);
    for _ in 0..8 { app.update(); }
    assert!(ready_is_current(app.world()));
    assert_eq!(x(app.world().resource::<EmbeddedSnapshotState>().ready.as_ref().unwrap()), 9.0);
    assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 1);
}
