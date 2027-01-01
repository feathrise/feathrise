//! 场景恢复只采用同源、未编辑的作者会话，旧 JSON 和主 GLB 复用相同的往返与保存责任。

use super::*;
use crate::authoring::{CourtyardBatchChange, EditorCommand, EditorSceneDraft, recovery::adapter, test_heightfield_draft};
use feathrise_scene_content::{MeshLodMode, ScenePlacementRecord};
use serde_json::json;

fn record(id: &str) -> ScenePlacementRecord {
    serde_json::from_value(json!({
        "id":id, "asset_path":"gltf/chest.glb", "translation":[1,0,1], "yaw_degrees":0, "scale":[1,1,1]
    })).unwrap()
}

fn source() -> EditorSceneDraft {
    let mut draft = test_heightfield_draft(Arc::new(vec![0; 121]));
    draft.placement_json_hash = Some("1".repeat(64));
    draft.manifest_hash = Some("2".repeat(64));
    draft
}

#[test]
fn absent_json_placement_requires_the_first_manual_save_before_recovery() {
    let mut draft = source();
    for absent in [Some("missing".into()), None] {
        draft.placement_json_hash = absent;
        assert!(Sources::current(&draft).files().unwrap_err().contains("手动保存"));
    }
}

fn opened(draft: EditorSceneDraft, dirty: bool) -> World {
    let mut world = World::new();
    world.insert_resource(SceneEditorState { open: true, selected_scene_id: Some(draft.scene_id.clone()), dirty, ..default() });
    world.insert_resource(EditorAuthoringSession { draft: Some(draft), ..default() });
    world.init_resource::<CourtyardAuthoringState>();
    world.init_resource::<AuthoringRetirement>();
    world
}

fn snapshot(world: &mut World) -> Result<DraftPayload, String> {
    let mut docs = Vec::new();
    let checks = world.resource::<EditorAuthoringSession>().undo.len()
        .div_ceil(crate::authoring::placement_append::CAPTURE_BUDGET).max(1);
    for _ in 0..checks {
        (adapter().collect)(world, &mut docs);
        if !docs.is_empty() { break; }
    }
    assert_eq!(docs.len(), 1);
    docs.pop().unwrap().encode.unwrap()()
}

fn roundtrip(world: &mut World, first: &EditorSceneDraft) -> Prepared {
    let payload = snapshot(world).unwrap();
    assert_eq!(payload.sources, Sources::current(first).files().unwrap());
    decode(first.scene_id.as_str(), serde_json::from_slice(&payload.bytes).unwrap(), Sources::current(first),
        first.manifest.clone(), first.placements.clone()).unwrap()
}

#[test]
fn recovery_added_placement_and_environment_on_loaded_migration_need_save_without_history() {
    let mut draft = source();
    draft.water_catalog_registration_required = true;
    draft.water_dirty_layers.insert("migration".into());
    let mut changed = draft.clone();
    changed.placements.placements.push(record("added"));
    changed.manifest.environment.skybox_yaw_degrees = 47.;
    changed.environment_dirty = true;
    let mut before = opened(changed, true);
    before.resource_mut::<EditorAuthoringSession>().undo.push(EditorCommand::PlacementAdded(record("added")));
    let prepared = roundtrip(&mut before, &draft);
    let mut world = opened(draft, true);
    world.resource_mut::<EditorAuthoringSession>().loaded_migration_revision = Some(0);
    assert!(prepared.ready(&mut world).unwrap());
    prepared.adopt(&mut world);
    let session = world.resource::<EditorAuthoringSession>();
    let loaded = session.draft.as_ref().unwrap();
    assert_eq!(loaded.placements.placements, [record("added")]);
    assert_eq!(loaded.manifest.environment.skybox_yaw_degrees, 47.);
    assert!(loaded.environment_dirty && !session.current_draft_is_unedited_load_migration());
    assert!(session.undo.is_empty() && session.redo.is_empty() && !session.undo.saved_start());
    assert!(world.resource::<CourtyardAuthoringState>().visual_sync_pending());
    // 画面尚在换代时仍沿用正常编辑门，不能抢先生成半份副本。
    let mut docs = Vec::new();
    (adapter().collect)(&mut world, &mut docs);
    assert!(docs.is_empty());
}

#[test]
fn restored_environment_can_be_captured_again_without_history() {
    let original = source();
    let mut edited = original.clone();
    edited.manifest.environment.skybox_yaw_degrees = 47.;
    edited.environment_dirty = true;
    let prepared = roundtrip(&mut opened(edited, true), &original);
    let mut reopened = opened(original.clone(), false);
    assert!(prepared.ready(&mut reopened).unwrap());
    prepared.adopt(&mut reopened);
    assert!(!reopened.resource::<CourtyardAuthoringState>().visual_sync_pending());
    assert!(reopened.resource::<EditorAuthoringSession>().undo.is_empty());
    let next = roundtrip(&mut reopened, &original);
    assert_eq!(next.environment.unwrap().skybox_yaw_degrees, 47.);
}

#[test]
fn recovery_batch_lod_keeps_per_member_components_and_lock_then_save_clears_protection() {
    let mut draft = source();
    draft.placement_glb_hash = draft.placement_json_hash.take();
    for coins in [10, 50, 90] {
        let mut chest = record(&format!("chest-{coins}"));
        let editor = Arc::make_mut(&mut chest.editor);
        editor.locked = coins == 90;
        editor.components.insert("example.chest".into(), json!({"coins":coins}));
        draft.placements.placements.push(chest);
    }
    let mut changed = draft.clone();
    let mut updates = Vec::new();
    for (index, item) in changed.placements.placements[..2].iter_mut().enumerate() {
        let previous = item.clone();
        item.mesh_lod.get_or_insert_default().display = MeshLodMode::Disabled;
        updates.push((index, previous, item.clone()));
    }
    let expected = changed.placements.placements.clone();
    let mut before = opened(changed, true);
    let batch = CourtyardBatchChange::for_placements(Vec::new(), updates).unwrap();
    before.resource_mut::<EditorAuthoringSession>().undo.push(EditorCommand::CourtyardBatch(Arc::new(batch)));
    let prepared = roundtrip(&mut before, &draft);
    let mut world = opened(draft, false);
    assert!(prepared.ready(&mut world).unwrap());
    prepared.adopt(&mut world);
    let mut session = world.resource_mut::<EditorAuthoringSession>();
    assert_eq!(session.draft.as_ref().unwrap().placements.placements, expected);
    assert!(session.undo.is_empty() && session.has_scene_changes() && session.has_non_sparse_scene_changes());
    session.record_successful_save(&SceneEditorState::default());
    assert!(!session.has_scene_changes() && session.undo.saved_start());
}

#[test]
fn recovery_waits_for_matching_scene_and_rejects_dirty_or_replaced_source() {
    let draft = source();
    let prepared = roundtrip(&mut opened(draft.clone(), true), &draft);
    let mut other = draft.clone();
    other.scene_id.0.push_str("-other");
    let current = opened(draft.clone(), false);
    let key = draft.scene_id.as_str();
    let target = (adapter().bind)(&current, key).unwrap();
    assert_eq!(target(&current, key), Some(true));
    assert_eq!(target(&opened(other.clone(), false), key), None);
    assert_eq!(target(&opened(draft.clone(), false), key), Some(false));
    assert!((adapter().bind)(&current, other.scene_id.as_str()).is_none());
    assert!(!prepared.ready(&mut opened(other, false)).unwrap());
    assert!(prepared.ready(&mut opened(draft.clone(), true)).is_err());
    let mut changed = draft.clone();
    changed.placement_json_hash = Some("3".repeat(64));
    assert!(prepared.ready(&mut opened(changed, false)).is_err());
    let mut mixed = draft;
    mixed.terrain_dirty = true;
    assert!(snapshot(&mut opened(mixed, true)).err().unwrap().contains("手动保存"));
}

#[test]
fn recovery_keeps_unsaved_portal_after_history_pruning_but_accepts_placement_only_prefix() {
    use feathrise_editor_scene_history::MAX_RETAINED_WATER_COMMANDS;
    use feathrise_editor_scene_model::history::PortalChange;
    use feathrise_scene_content::{ScenePortalRecord, ScenePortalTarget};

    for portal in [true, false] {
        let mut draft = source();
        draft.placements.placements.push(record("chest"));
        let mut world = opened(draft, true);
        let mut session = world.resource_mut::<EditorAuthoringSession>();
        if portal {
            let draft = session.draft.as_mut().unwrap();
            let gate = ScenePortalRecord {
                id: "gate".into(), label: "东门".into(), label_customized: true,
                terrain_binding: None, arrival_terrain_binding: None,
                position: [1.; 3], arrival: [2.; 3], color_srgba: [1.; 4], arrow_degrees: 0.,
                target: ScenePortalTarget::portal(draft.scene_id.clone(), "west"),
            };
            draft.portals.portals.push(gate.clone());
            session.undo.push(EditorCommand::Portal(PortalChange::Added(gate)));
        }
        for _ in 0..=MAX_RETAINED_WATER_COMMANDS {
            let item = &mut session.draft.as_mut().unwrap().placements.placements[0];
            let before = item.clone();
            item.translation[0] += 1.;
            let batch = CourtyardBatchChange::for_placements(vec![], vec![(0, before, item.clone())]).unwrap();
            session.push_bounded_water_history(EditorCommand::CourtyardBatch(Arc::new(batch)));
        }
        assert_eq!(session.undo.len(), MAX_RETAINED_WATER_COMMANDS);
        assert!(session.undo.iter().all(|entry| matches!(entry, EditorCommand::CourtyardBatch(_))));
        assert_eq!(snapshot(&mut world).is_err(), portal);
        let mut session = world.resource_mut::<EditorAuthoringSession>();
        session.clear_history(None);
        assert_eq!(snapshot(&mut world).is_err(), portal); // 清栈不等于磁盘确认。
        world.resource_mut::<EditorAuthoringSession>().record_successful_save(&SceneEditorState::default());
        assert!(snapshot(&mut world).is_ok());
    }
}

#[test]
fn recovery_checks_active_dirty_layers_and_gives_new_edits_priority_over_old_save_receipts() {
    let mut draft = source();
    draft.water_dirty_layers.insert("lake".into());
    assert!(snapshot(&mut opened(draft.clone(), true)).is_err());
    draft.water_dirty_layers.clear();
    draft.vegetation_author_dirty_layers.insert("grass".into());
    assert!(snapshot(&mut opened(draft.clone(), true)).is_err());
    draft.vegetation_author_dirty_layers.clear();
    let id = draft.scene_id.clone();
    draft.placements.placements.push(record("new"));
    let mut world = opened(draft, true);
    world.get_resource_or_init::<crate::authoring::recovery::Captures>().saved.insert(id);
    assert!(snapshot(&mut world).is_ok());
}

fn edit_sky(world: &mut World, yaw: f32) {
    world.resource_scope(|world, mut session: Mut<EditorAuthoringSession>| {
        let before = session.draft.as_ref().unwrap().manifest.environment.clone();
        let mut after = before.clone();
        after.skybox_yaw_degrees = yaw;
        crate::authoring::commit_environment_change(&mut session,
            &mut world.resource_mut::<SceneEditorState>(), before, after, "旋转天空");
    });
}

#[test]
fn recovery_adopted_scene_waits_for_the_first_actual_change() {
    let original = source();
    let mut edited = opened(original.clone(), false);
    edit_sky(&mut edited, 47.);
    for immediate in [true, false] {
        let mut apply = apply_document(roundtrip(&mut edited, &original));
        let mut world = opened(original.clone(), false);
        assert_eq!(apply(&mut world, DraftStep::Probe).unwrap(), DraftProgress::Ready);
        let DraftProgress::Adopted(serial) = apply(&mut world, DraftStep::Adopt).unwrap() else { panic!() };
        let mut docs = Vec::new();
        if !immediate {
            for saving in [true, false, false] {
                world.resource_mut::<SceneEditorState>().save_requested = saving;
                (adapter().collect)(&mut world, &mut docs);
                assert!(docs.is_empty(), "同一副本不应再次冻结");
            }
        }
        edit_sky(&mut world, 91.);
        (adapter().collect)(&mut world, &mut docs);
        let capture = docs.pop().unwrap();
        assert_ne!(capture.revision, serial);
        let bytes = capture.encode.unwrap()().unwrap().bytes;
        let payload: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let sky: SceneEnvironmentDescriptor = serde_json::from_value(payload["environment"].clone()).unwrap();
        assert_eq!(sky.skybox_yaw_degrees, 91.);
    }
}

#[test]
fn recovery_parking_an_unedited_adoption_must_not_encode_it_again() {
    use crate::ui::scene_documents::{SceneDocumentSnapshot, SceneDocuments};
    let original = source();
    let mut edited = opened(original.clone(), false);
    edit_sky(&mut edited, 47.);
    let mut apply = apply_document(roundtrip(&mut edited, &original));
    let mut world = opened(original.clone(), false);
    assert!(matches!(apply(&mut world, DraftStep::Adopt).unwrap(), DraftProgress::Adopted(_)));
    let mut session = world.resource_mut::<EditorAuthoringSession>().take_session();
    // 原切签 split_history 将空栈重建为另一份空栈，来源、保存点与草稿内容不变。
    assert!(session.undo.is_empty() && !session.undo.saved_start());
    session.undo = Default::default();
    let mut tabs = SceneDocuments::default();
    let id = original.scene_id;
    tabs.parked.insert(id.clone(), SceneDocumentSnapshot::with_test_session(session));
    world.insert_resource(tabs);
    let mut docs = Vec::new();
    (adapter().collect)(&mut world, &mut docs);
    assert!(docs.is_empty(), "空历史换壳不应重写已接管的同一份场景");
    // 即使别的修订没动，交接时加入命令也必须让原有采集证明失效。
    world.resource_mut::<SceneDocuments>().parked.get_mut(&id).unwrap().session.undo
        .push(EditorCommand::PlacementAdded(record("after-handoff")));
    (adapter().collect)(&mut world, &mut docs);
    assert!(docs.pop().unwrap().encode.is_some());
}

#[test]
fn recovery_busy_frame_preserves_the_completed_scene_revision() {
    #[cfg(feature = "validation")]
    use crate::authoring::recovery::current_capture;

    let mut world = opened(source(), false);
    let mut docs = Vec::new();
    edit_sky(&mut world, 47.);
    #[cfg(feature = "validation")]
    assert_eq!(current_capture(&world), None);
    (adapter().collect)(&mut world, &mut docs);
    let first = docs.pop().unwrap();
    let bytes = first.encode.unwrap()().unwrap().bytes;
    #[cfg(feature = "validation")]
    assert_eq!(current_capture(&world), Some(first.revision));

    // 保存请求暂时占用采集入口，取消后没有任何内容变化，不能让公共层重编整份场景。
    world.resource_mut::<SceneEditorState>().save_requested = true;
    (adapter().collect)(&mut world, &mut docs);
    assert!(docs.is_empty());
    world.resource_mut::<SceneEditorState>().save_requested = false;
    (adapter().collect)(&mut world, &mut docs);
    assert_eq!(docs.pop().unwrap().revision, first.revision);

    edit_sky(&mut world, 91.);
    #[cfg(feature = "validation")]
    assert_eq!(current_capture(&world), None);
    (adapter().collect)(&mut world, &mut docs);
    let changed = docs.pop().unwrap();
    #[cfg(feature = "validation")]
    assert_eq!(current_capture(&world), Some(changed.revision));
    assert_ne!(changed.revision, first.revision);
    assert_ne!(changed.encode.unwrap()().unwrap().bytes, bytes);
}

#[test]
fn recovery_defers_save_receipt_while_active_or_parked_scene_is_busy() {
    use crate::{authoring::recovery::Captures, ui::scene_documents::{SceneDocumentSnapshot, SceneDocuments}};

    let mut draft = source();
    draft.placements.placements.push(record("after-save"));
    let id = draft.scene_id.clone();
    let mut world = opened(draft, true);
    world.get_resource_or_init::<Captures>().saved.insert(id.clone());
    world.resource_mut::<SceneEditorState>().save_requested = true;
    let mut results = Vec::new();
    (adapter().collect)(&mut world, &mut results);
    assert!(results.is_empty() && world.resource::<Captures>().saved.contains(&id));

    let mut session = world.resource_mut::<EditorAuthoringSession>().take_session();
    session.saving = true;
    let mut tabs = SceneDocuments::default();
    tabs.parked.insert(id.clone(), SceneDocumentSnapshot::with_test_session(session));
    world.insert_resource(tabs);
    (adapter().collect)(&mut world, &mut results);
    assert!(results.is_empty() && world.resource::<Captures>().saved.contains(&id));
    world.resource_mut::<SceneDocuments>().parked.get_mut(&id).unwrap().session.saving = false;
    assert!(snapshot(&mut world).is_ok());
    assert!(world.resource::<Captures>().saved.is_empty());
}
