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
