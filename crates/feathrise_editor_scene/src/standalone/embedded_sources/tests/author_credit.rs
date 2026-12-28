//! 高度/水沿同一完整快照ID信用，不能在首个地形建立前占用唯一实时正文槽。
use super::*;
use crate::authoring::terrain_documents::TerrainDocumentIdentity;
use feathrise_scene::TerrainObjectAuthoringTarget;

#[test]
fn embedded_preview_new_terrain_credit_gates_height_and_water_until_matching_snapshot_ack() {
    let (mut app, map) = setup();
    let object = {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        let draft = session.draft.as_mut().unwrap();
        let object = draft.manifest.terrain_objects_for_edit()[0].clone();
        draft.manifest.terrains = Some(Arc::from([object.clone()]));
        draft.terrain_documents.active = Some(TerrainDocumentIdentity { manifest: object.source_manifest(&draft.manifest),
            folder: object.private_folder(&map), definition: Arc::new(object.clone()) });
        object
    };
    feathrise_scene::runtime_test_support::install_active_terrain_instances(app.world_mut(), &map, &[]);
    app.init_resource::<TerrainObjectAuthoringTarget>();
    {
        let mut target = app.world_mut().resource_mut::<TerrainObjectAuthoringTarget>();
        target.scene_id = Some(map.clone()); target.terrain = Some(object.id.clone());
    }
    feathrise_scene::runtime_test_support::apply_authoring_target(app.world_mut());
    app.world_mut().resource_mut::<SparseHeightLiveOverride>().retarget(Some(map.clone()), 1);
    app.world_mut().resource_mut::<DynamicClipmapWaterDraft>().publish(DynamicClipmapWaterDraftSnapshot {
        source_revision: 5, definition: feathrise_scene_content::SceneWaterAsset { scene_id: map.clone(), ..default() },
        sources: default(), masks: default(),
    });
    let mut state = app.world_mut().remove_resource::<EmbeddedAuthorPreviewState>().unwrap();
    assert!(state.capture_key(app.world(), &map).is_none());
    app.insert_resource(state);
    snapshot_sent(app.world_mut(), 7, 1, 2, map.clone(), Arc::new(feathrise_editor_embedded_preview::embedded_snapshot::EmbeddedPoseTargets {
        subscenes: default(), terrains: [object.id.clone()].into_iter().collect(),
    }));
    assert!(!snapshot_applied(app.world_mut(), 7, 2, 2));
    assert!(snapshot_applied(app.world_mut(), 7, 1, 2));
    let mut state = app.world_mut().remove_resource::<EmbeddedAuthorPreviewState>().unwrap();
    // 使用真实轮转顺序读取两域，避免跳过已就绪的高度或水面。
    assert!(matches!(state.capture_key(app.world(), &map),
        Some(Key::Height(Some(id))) if id == object.id));
    assert!(matches!(state.capture_key(app.world(), &map),
        Some(Key::Water(Some(id), false)) if id == object.id));
}

#[test]
fn embedded_object_pose_snapshot_credit_rejects_old_ack_and_new_id_waits_without_occupying_body() {
    use feathrise_editor_embedded_preview::{embedded_author_preview as bridge, embedded_snapshot::EmbeddedPoseTargets};
    use feathrise_scene_content::{TerrainId, TerrainObjectTransform};
    use feathrise_scene::TerrainObjectTransformPreview;
    let mut world = World::new();
    world.insert_resource(crate::standalone::embedded_sources::SOURCES);
    world.init_resource::<crate::authoring::AuthoringRetirement>();
    world.init_resource::<EmbeddedAuthorPreviewState>();
    let draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
    let map = draft.scene_id.clone();
    world.insert_resource(EditorAuthoringSession {
        draft: Some(draft),
        ..default()
    });
    let id = TerrainId::parse("new-terrain").unwrap();
    world.insert_resource(TerrainObjectTransformPreview::default());
    world.resource_mut::<TerrainObjectTransformPreview>().pose =
        Some((map.clone(), id.clone(), TerrainObjectTransform::default()));
    {
        let mut state = world.resource_mut::<EmbeddedAuthorPreviewState>();
        state.enabled = true;
        state.session = 9;
        state.generation = 2;
    }
    let targets = Arc::new(EmbeddedPoseTargets {
        terrains: [id].into_iter().collect(),
        ..default()
    });
    bridge::snapshot_sent(&mut world, 9, 2, 20, map.clone(), targets.clone());
    assert!(!bridge::snapshot_applied(&mut world, 8, 2, 20));
    assert!(!bridge::snapshot_applied(&mut world, 9, 1, 20));
    assert!(!bridge::snapshot_applied(&mut world, 9, 2, 19));
    let mut state = world
        .remove_resource::<EmbeddedAuthorPreviewState>()
        .unwrap();
    assert!(
        state.observe_terrain(&world, &map) == 0,
        "新 ID 尚未真实采用，不能挡完整快照正文槽"
    );
    world.insert_resource(state);
    assert!(bridge::snapshot_applied(&mut world, 9, 2, 20));
    let mut state = world
        .remove_resource::<EmbeddedAuthorPreviewState>()
        .unwrap();
    assert_eq!(
        state.observe_terrain(&world, &map),
        1,
        "真实回执后在同一笔手势内恢复实时投影"
    );
    assert!(Arc::ptr_eq(
        state.pose_targets().unwrap(),
        &targets
    ));
    state.session = 10;
    state.retire_stale(&mut world);
    assert!(state.pose_targets().is_none());
    world.insert_resource(state);
    assert!(!bridge::snapshot_applied(&mut world, 9, 2, 20));
}

#[test]
fn embedded_object_pose_same_scene_snapshot_replays_a_cancel_even_if_the_end_was_already_encoded() {
    check_terrain_cancel(7, 1, CancelAt::Snapshot);
    check_terrain_cancel(7, 1, CancelAt::BeforeSnapshot);
}

#[test]
fn embedded_object_pose_new_session_or_scene_never_replays_the_previous_cancel() {
    check_terrain_cancel(8, 1, CancelAt::BeforeSnapshot);
    check_terrain_cancel(7, 2, CancelAt::BeforeSnapshot);
}

#[test]
fn embedded_object_pose_loading_gap_preserves_only_unfinished_gestures() {
    check_terrain_cancel(7, 1, CancelAt::CanvasLoading);
    check_terrain_cancel(7, 1, CancelAt::BeforeReply);
}

enum CancelAt { BeforeSnapshot, Snapshot, CanvasLoading, BeforeReply }

fn set_canvas_loading(app: &mut App, loading: bool) {
    app.world_mut().resource_mut::<EditorAuthoringSession>()
        .draft.as_mut().unwrap().terrain_documents.loading = loading;
}

fn check_terrain_cancel(session: u64, generation: u64, cancel: CancelAt) {
    use feathrise_editor_embedded_preview::embedded_snapshot::EmbeddedPoseTargets;
    use feathrise_scene::TerrainObjectTransformPreview;
    use feathrise_scene_content::TerrainId;

    let (mut app, mut map) = setup();
    let id = TerrainId::parse("starter-ground").unwrap();
    let original = {
        let mut author = app.world_mut().resource_mut::<EditorAuthoringSession>();
        let draft = author.draft.as_mut().unwrap();
        let mut object = draft.manifest.terrain_objects_for_edit()[0].clone();
        object.id = id.clone();
        object.transform.translation = [3., 0., -1.];
        let pose = object.transform;
        draft.manifest.terrains = Some(Arc::from([object]));
        pose
    };
    let targets = Arc::new(EmbeddedPoseTargets {
        terrains: [id.clone()].into_iter().collect(),
        ..default()
    });
    app.init_resource::<TerrainObjectTransformPreview>();
    snapshot_sent(app.world_mut(), 7, 1, 36, map.clone(), targets.clone());
    invalidate(app.world_mut());
    assert!(snapshot_applied(app.world_mut(), 7, 1, 36));

    // 原场景已经显示拖动中的位置，完整快照不能替代这笔手势的结束消息。
    let mut moved = original;
    moved.translation[0] += 2.;
    app.world_mut().resource_mut::<TerrainObjectTransformPreview>().pose =
        Some((map.clone(), id.clone(), moved));
    let first = ready(&mut app, 0);
    assert!(matches!(decode(&first.bytes).unwrap(),
        AuthorPreview::TerrainPose { active: true, pose: Some(pose), .. } if pose == moved));
    preview_sent(app.world_mut(), first.sequence);
    if matches!(cancel, CancelAt::BeforeReply) {
        set_canvas_loading(&mut app, true);
        app.world_mut().resource_mut::<TerrainObjectTransformPreview>().pose = None;
        app.update();
        set_canvas_loading(&mut app, false);
        app.update();
        // 原正文已撤下，在途姿态尚未确认，不能提前宣称取消。
        assert!(!app.world().resource::<EmbeddedAuthorPreviewState>().pending);
    }
    app.world_mut().resource_mut::<EmbeddedAuthorPreviewState>().acknowledged_sequence = first.sequence;

    // 一条路径在收到回执的同帧发送快照，另一条先编码取消但尚未发出。
    let mut after = first.sequence;
    let mut expected = original;
    if matches!(cancel, CancelAt::CanvasLoading) {
        app.update();
        set_canvas_loading(&mut app, true);
        app.world_mut().resource_mut::<TerrainObjectTransformPreview>().pose = None;
        app.update();
        set_canvas_loading(&mut app, false);
    }
    if matches!(cancel, CancelAt::BeforeSnapshot) {
        app.update();
        app.world_mut().resource_mut::<TerrainObjectTransformPreview>().pose = None;
        let queued = ready(&mut app, after);
        assert!(matches!(decode(&queued.bytes).unwrap(),
            AuthorPreview::TerrainPose { active: false, pose: Some(pose), .. } if pose == original));
        after = queued.sequence;
        // 新快照的正式位置已变。不能直接重发旧位置，也不能把新位置误当成一次拖动。
        expected.translation[2] += 3.;
        let mut author = app.world_mut().resource_mut::<EditorAuthoringSession>();
        let terrains = author.draft.as_mut().unwrap().manifest.terrains.as_mut().unwrap();
        Arc::make_mut(terrains)[0].transform = expected;
    }
    if generation != 1 {
        map = SceneId::parse("NEXT-MAP").unwrap();
        let mut author = app.world_mut().resource_mut::<EditorAuthoringSession>();
        let draft = author.draft.as_mut().unwrap();
        draft.scene_id = map.clone();
        draft.manifest.id = map.clone();
    }
    snapshot_sent(app.world_mut(), session, generation, 38, map.clone(), targets);
    invalidate(app.world_mut());
    assert!(app.world().resource::<EmbeddedAuthorPreviewState>().ready.is_none());
    app.world_mut().resource_mut::<TerrainObjectTransformPreview>().pose = None;
    app.update();
    assert!(!snapshot_applied(app.world_mut(), 7, 1, 36));
    assert!(snapshot_applied(app.world_mut(), session, generation, 38));

    // 换会话或切图后复用同一地形 ID，第一包必须属于新手势，不能是旧手势的回滚。
    let changed = (session, generation) != (7, 1);
    if changed {
        app.update();
        assert!(!app.world().resource::<EmbeddedAuthorPreviewState>().pending);
        expected.translation[0] += 4.;
        app.world_mut().resource_mut::<TerrainObjectTransformPreview>().pose =
            Some((map.clone(), id.clone(), expected));
    }
    let next = ready(&mut app, after);
    assert_eq!((next.session, next.generation), (session, generation));
    assert!(matches!(decode(&next.bytes).unwrap(),
        AuthorPreview::TerrainPose { scene_id, id: target, active, pose: Some(pose), .. }
        if scene_id == map && target == id && active == changed && pose == expected));
    preview_sent(app.world_mut(), next.sequence);
    if matches!(cancel, CancelAt::BeforeReply) {
        // 结束消息也可能在换画布后才被确认。等待期间不能再次发布同一笔取消。
        set_canvas_loading(&mut app, true);
        app.update();
        set_canvas_loading(&mut app, false);
        app.update();
        assert!(!app.world().resource::<EmbeddedAuthorPreviewState>().pending);
    }
    app.world_mut().resource_mut::<EmbeddedAuthorPreviewState>().acknowledged_sequence = next.sequence;
    app.update();
    assert!(!app.world().resource::<EmbeddedAuthorPreviewState>().pending);
    if !changed {
        // 同图换画布时正文有一帧不可读。已经确认过的结束消息不能因此再发一次。
        set_canvas_loading(&mut app, true);
        app.update();
        set_canvas_loading(&mut app, false);
        app.update();
        assert!(!app.world().resource::<EmbeddedAuthorPreviewState>().pending);
    }
    assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
}
