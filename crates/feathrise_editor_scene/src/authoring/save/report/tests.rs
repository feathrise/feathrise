use super::*;
use crate::authoring::{
    EditorAuthoringSession, GlobalEnvironmentAuthoringState,
    source_glbs::{MainPlacementBasis, SourceGlbEdits},
};
use bevy::tasks::block_on;
use feathrise_editor_animation_model::data::GlbExternalSnapshot;
use feathrise_scene_content::authoring_transaction::FailurePhase;
use feathrise_scene_content::{SCENE_MANIFEST_FILE_NAME, SCENE_PORTALS_FILE_NAME, authoring_io::bytes_hash};
use std::time::{Duration, Instant};

fn finish_plans(world: &mut World) {
    let limit = Instant::now() + Duration::from_secs(10);
    while poll_plans(world) {
        assert!(Instant::now() < limit, "场景清单未完成");
        std::thread::yield_now();
    }
}

fn model(count: usize) -> EditorSceneDraft {
    let mut draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
    draft.placements.schema_version = feathrise_scene_content::SCENE_SCHEMA_VERSION;
    draft.placements.placements = (0..count).map(|i| {
        let mut record = crate::viewport::placement_move::interaction_tests::record();
        record.id = format!("house-{i}");
        record
    }).collect();
    draft.placement_glb_hash = Some(String::new());
    let relative = draft.placements_path();
    let bytes = feathrise_scene_glb::write_scene_placements_glb(&draft.placements, &relative, None).unwrap();
    let hash = bytes_hash(&bytes);
    let external = block_on(GlbExternalSnapshot::capture_async(Path::new(&relative), Arc::new(bytes))).unwrap();
    draft.source_glb_edits = SourceGlbEdits::for_scene(relative, hash.clone(), external)
        .with_placement_basis(MainPlacementBasis::capture(&draft.placements, &draft.object_folders).unwrap());
    draft.placement_glb_hash = Some(hash);
    draft
}

#[test]
fn scene_main_glb_receipt_binds_the_original_io_root_and_session() {
    let temp = super::super::tests::SaveTransactionTestDirectory::new();
    let draft = model(1);
    let scene = &draft.scene_id;
    let source = draft.placements_path();
    let path = temp.path.join(&source);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let bytes = feathrise_scene_glb::write_scene_placements_glb(&draft.placements, &source, None).unwrap();
    let batch = SaveBatch {
        root: &temp.path,
        writes: vec![super::super::transaction::PreparedWrite::new(path.clone(), bytes.clone())],
        deletions: &[], access: None, check_source: &|_| Ok(()),
    };
    let mut docs = SceneDocuments::default();
    docs.sessions.adopt(scene);
    let mut report = SceneSaveReport::default();
    let request = report.begin(&draft, Some(&docs), 4, None, 7);
    assert!(report.main_glb(7, scene, Some(&docs)).is_none());
    request.running(&draft, &batch);
    (feathrise_editor_scene_io::SCENE_IO.commit)(batch).unwrap();
    let main = report.main_glb(7, scene, Some(&docs)).unwrap();
    assert_eq!(main.root, temp.path);
    assert_eq!(main.source, source);
    assert_eq!(std::fs::read(main.root.join(&main.source)).unwrap(), bytes);
    assert!(report.main_glb(8, scene, Some(&docs)).is_none());

    // 切院落保留旧场景的会话。即使别人还持有旧 Arc，同名重开也不能认领其回执。
    let other = SceneId::parse("SCENE-west").unwrap();
    docs.sessions.adopt(&other);
    assert!(report.main_glb(7, &other, Some(&docs)).is_none());
    assert!(report.main_glb(7, scene, Some(&docs)).is_some());
    let _retained = docs.sessions.end(scene).unwrap();
    docs.sessions.adopt(scene);
    assert!(report.main_glb(7, scene, Some(&docs)).is_none());
}

#[test]
fn scene_plan_uses_placement_basis_and_rejects_reopened_or_changed_captures() {
    let mut world = World::new();
    let mut draft = model(257);
    draft.environment_dirty = true;
    let map = draft.scene_id.clone();
    let main = workspace_asset_root().join(draft.placements_path());
    let mut documents = SceneDocuments::default();
    documents.sessions.adopt(&map);
    let original = documents.sessions.identity(&map).unwrap().clone();
    world.insert_resource(documents);
    world.insert_resource(EditorAuthoringSession { draft: Some(draft), revision: 12, ..default() });
    world.insert_resource(GlobalEnvironmentAuthoringState { dirty: true, revision: 21, ..default() });
    world.init_resource::<SceneSaveReport>();
    request_plans(&mut world, std::slice::from_ref(&map));
    assert!(poll_plans(&mut world)); // 跨过原每帧预算，新会话不能拼接旧的前 256 条。
    {
        let mut docs = world.resource_mut::<SceneDocuments>();
        docs.sessions.end(&map);
        docs.sessions.adopt(&map);
    }
    finish_plans(&mut world);
    let rows = planned_files(&world, Some(&map));
    assert!(Arc::ptr_eq(&rows, &planned_files(&world, Some(&map))));
    assert!(rows.iter().any(|file| file.path.ends_with(SCENE_MANIFEST_FILE_NAME)));
    assert!(rows.iter().any(|file| file.path.ends_with(SCENE_PORTALS_FILE_NAME)));
    assert!(rows.iter().all(|file| file.path != main && file.document.ticket == 0));
    assert!(rows.iter().filter(|row| row.document.kind == SaveKind::Scene)
        .all(|row| row.document.revision == 12 && row.document.owner != SaveOwner::Session(Arc::downgrade(&original))));
    let global = planned_files(&world, None);
    assert!(Arc::ptr_eq(&global, &planned_files(&world, None)));
    assert_eq!(global.len(), 1);
    assert_eq!(global[0].document.revision, 21);
    assert_eq!(rows[0], global[0]);

    request_plans(&mut world, std::slice::from_ref(&map));
    assert!(poll_plans(&mut world));
    assert!(poll_plans(&mut world)); // 旧修订已送到后台。
    {
        let mut session = world.resource_mut::<EditorAuthoringSession>();
        session.revision += 1;
        session.draft.as_mut().unwrap().placements.placements[0].translation[0] += 1.0;
    }
    finish_plans(&mut world);
    let rows = planned_files(&world, Some(&map));
    let changed: Vec<_> = rows.iter().filter(|row| row.path == main).collect();
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].document.revision, 13);
    assert!(rows.iter().all(|row| row.state == SaveState::Planned));
    assert!(latest_files(&world).is_none());
    request_plans(&mut world, &[]);
    assert!(!poll_plans(&mut world));
}

#[test]
fn closed_plan_rejection_checks_placements_without_source_edits() {
    for moved in [false, true] {
        let mut draft = model(257);
        let map = draft.scene_id.clone();
        let main = workspace_asset_root().join(draft.placements_path());
        assert!(draft.source_glb_edits.is_empty() && draft.glb_deletions.is_empty());
        if moved {
            draft.placements.placements[256].translation[0] += 1.0;
        } else {
            draft.environment_dirty = true;
        }
        let mut world = World::new();
        world.init_resource::<SceneSaveReport>();
        world.insert_resource(EditorAuthoringSession { draft: Some(draft), revision: 7, ..default() });
        request_plans(&mut world, std::slice::from_ref(&map));
        finish_plans(&mut world);
        let plan = planned_files(&world, Some(&map));
        assert_eq!(plan.iter().filter(|row| row.path == main).count(), usize::from(moved));
        request_plans(&mut world, &[]); // 关闭清单，再从场景顶栏尝试保存。

        let mut report = world.remove_resource::<SceneSaveReport>().unwrap();
        let session = world.resource::<EditorAuthoringSession>();
        let global = GlobalEnvironmentAuthoringState::default();
        let mut capture = super::super::PlacementSaveCapture::default();
        report.reject(session, None, &global, false, "建筑预检未通过", None);
        report.complete_rejection(session, None, &global, false, &mut capture, PlanInputs::default());
        assert!(report.rejection_pending(), "第 257 条摆放须在下一帧核对");
        let limit = Instant::now() + Duration::from_secs(5);
        while report.rejection_pending() || report.diagnostic.is_some() {
            report.complete_rejection(session, None, &global, false, &mut capture, PlanInputs::default());
            report.settle(&WaterFileHandoff::default());
            assert!(Instant::now() < limit, "拒绝回执未补齐");
            std::thread::yield_now();
        }
        let (generation, rows) = report.scene_files().unwrap();
        assert_eq!(generation, 1);
        assert_eq!(rows.len(), plan.len());
        for (row, expected) in rows.iter().zip(plan.iter()) {
            assert_eq!(row.document, expected.document);
            assert_eq!(row.path, expected.path);
            assert_eq!(row.state, SaveState::Skipped);
        }
    }
}

#[test]
fn celestial_only_edit_shares_one_global_plan_and_skips_scene_capture() {
    use crate::authoring::EditorCommand;
    let mut world = World::new();
    let draft = model(257);
    let map = draft.scene_id.clone();
    let mut session = EditorAuthoringSession { draft: Some(draft), revision: 5, ..default() };
    let mut global = GlobalEnvironmentAuthoringState { dirty: true, revision: 7, ..default() };
    let before = global.draft.celestial_lighting.clone();
    global.draft.celestial_lighting.day_base_illuminance_lux += 1.0;
    session.undo.push(EditorCommand::GlobalCelestialLightingChanged {
        sequence: global.revision, before, after: global.draft.celestial_lighting.clone(),
    });
    assert!(!session.has_scene_changes());
    world.insert_resource(session);
    world.insert_resource(global);
    world.init_resource::<SceneSaveReport>();
    request_plans(&mut world, std::slice::from_ref(&map));
    let global = planned_files(&world, None);
    assert_eq!(global.len(), 1);
    assert_eq!(global[0].document.kind, SaveKind::Global);
    assert!(Arc::ptr_eq(&global, &planned_files(&world, Some(&map))));
    assert!(!poll_plans(&mut world), "仅全局操作不应启动 257 条摆放的分帧捕获");
    assert!(Arc::ptr_eq(&global, &planned_files(&world, Some(&map))));
    {
        let mut session = world.resource_mut::<EditorAuthoringSession>();
        session.revision += 1;
        session.draft.as_mut().unwrap().environment_dirty = true;
    }
    request_plans(&mut world, std::slice::from_ref(&map));
    finish_plans(&mut world);
    let mixed = planned_files(&world, Some(&map));
    assert_eq!(mixed[0], global[0]);
    assert!(mixed[1..].iter().any(|row| row.path.ends_with(SCENE_MANIFEST_FILE_NAME)));
    assert!(mixed[1..].iter().all(|row| row.document.kind == SaveKind::Scene));
}

#[test]
fn scene_retry_invalidates_global_and_sparse_only_plans_without_a_new_revision() {
    for sparse in [false, true] {
        let mut world = World::new();
        let mut draft = model(1);
        let map = draft.scene_id.clone();
        draft.manifest.terrain.height_path = Some("scenes/test/height.json".into());
        world.insert_resource(EditorAuthoringSession { draft: Some(draft), sparse_terrain_dirty: sparse, ..default() });
        world.insert_resource(GlobalEnvironmentAuthoringState { dirty: !sparse, ..default() });
        world.init_resource::<SceneSaveReport>();
        request_plans(&mut world, std::slice::from_ref(&map));
        finish_plans(&mut world);
        let before = planned_files(&world, Some(&map));
        assert_eq!(before.len(), 1);

        // 前一笔摆放交接在清单冻结后才失败。原场景修订不变，也必须重新列出联合写入项。
        let mut gate = WaterFileHandoff::default();
        gate.mark_placement_unresolved(map.clone(), "摆放采用失败".into());
        world.insert_resource(gate);
        let during = planned_files(&world, Some(&map));
        request_plans(&mut world, std::slice::from_ref(&map));
        finish_plans(&mut world);
        let after = planned_files(&world, Some(&map));
        for files in [&during, &after] {
            assert_eq!(files[0], before[0]);
            assert!(files.iter().any(|file| file.path.ends_with(SCENE_MANIFEST_FILE_NAME)));
        }
        world.remove_resource::<WaterFileHandoff>();
        assert_eq!(planned_files(&world, Some(&map)), before);
    }
}

#[test]
fn global_precedes_sparse_in_both_pending_and_frozen_scene_plans() {
    let mut draft = model(1);
    let map = draft.scene_id.clone();
    draft.manifest.terrain.height_path = Some("scenes/test/height.json".into());
    let mut world = World::new();
    world.insert_resource(EditorAuthoringSession { draft: Some(draft), sparse_terrain_dirty: true, ..default() });
    world.insert_resource(GlobalEnvironmentAuthoringState { dirty: true, revision: 7, ..default() });
    world.init_resource::<SceneSaveReport>();
    request_plans(&mut world, std::slice::from_ref(&map));
    let pending = planned_files(&world, Some(&map));
    finish_plans(&mut world);
    let ready = planned_files(&world, Some(&map));
    assert!(Arc::ptr_eq(&ready, &planned_files(&world, Some(&map))));
    assert_eq!(pending[0], planned_files(&world, None)[0]);
    assert_eq!(pending[1].reason, "稀疏地形高度");
    assert_eq!(pending[..2], ready[..2]);
    world.resource_mut::<GlobalEnvironmentAuthoringState>().revision += 1;
    let changed = planned_files(&world, Some(&map));
    assert!(!Arc::ptr_eq(&ready, &changed));
    assert_eq!(changed[0].document.revision, 8);
}

#[test]
fn binding_repair_alone_appears_in_plan_and_preflight_until_main_is_saved() {
    use super::super::batch::{MainGlbDraft, prepare_main_glb_write};
    use bevy::gltf::gltf::binary::Glb;
    use feathrise_editor_scene_io::SCENE_IO;
    use serde_json::{Value, json};
    let temp = super::super::tests::SaveTransactionTestDirectory::new();
    let mut draft = model(0);
    let relative = draft.placements_path();
    let path = temp.path.join(&relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    // 真实旧版引用：通道和采样器有效，唯独目标节点不在场景内。复用正式打开和保存检查。
    let base = feathrise_scene_glb::write_scene_placements_glb(&draft.placements, &relative, None).unwrap();
    let mut file = Glb::from_slice(&base).unwrap();
    let mut doc: Value = serde_json::from_slice(&file.json).unwrap();
    let nodes = doc["nodes"].as_array_mut().unwrap();
    let node = nodes.len();
    nodes.push(json!({"name":"旧动画目标"}));
    doc["buffers"] = json!([{"byteLength":16}]);
    doc["bufferViews"] = json!([{"buffer":0,"byteLength":4},{"buffer":0,"byteOffset":4,"byteLength":12}]);
    doc["accessors"] = json!([
        {"bufferView":0,"componentType":5126,"count":1,"type":"SCALAR","min":[0],"max":[0]},
        {"bufferView":1,"componentType":5126,"count":1,"type":"VEC3"}
    ]);
    doc["animations"] = json!([{"name":"历史动作","samplers":[{"input":0,"output":1}],
        "channels":[{"sampler":0,"target":{"node":node,"path":"translation"}}]}]);
    let bin = vec![0; 16];
    doc["nodes"][0]["extras"]["feathrise_geometry_hash"] = json!(feathrise_scene_glb::scene_geometry_hash(&doc, [bin.as_slice()]));
    file.json = std::borrow::Cow::Owned(serde_json::to_vec(&doc).unwrap());
    file.bin = Some(std::borrow::Cow::Owned(bin));
    std::fs::write(&path, file.to_vec().unwrap()).unwrap();
    for repair in [true, false] {
        let opened = block_on((SCENE_IO.read_main_scene_glb)(path.clone(), relative.clone())).unwrap();
        assert_eq!(opened.placement_basis.needs_binding_repair, repair);
        draft.placements = opened.placements;
        draft.object_folders = opened.folders;
        draft.motion = opened.motion;
        draft.placement_glb_hash = Some(opened.digest.clone());
        draft.source_glb_edits = SourceGlbEdits::for_scene(relative.clone(), opened.digest.clone(), opened.external)
            .with_placement_basis(opened.placement_basis);
        assert_eq!(plans::main_changed(&temp.path, &draft), repair);
        let mut report = SceneSaveReport::default();
        let request = report.begin(&draft, None, 4, None, 7);
        request.complete(&draft, &Err(DraftSaveError::from("其他预检未通过")));
        report.finish(7, false, None);
        let files = report.latest.unwrap();
        assert_eq!(files.iter().filter(|row| row.path.ends_with(&relative)).count(), usize::from(repair));
        assert!(files.iter().all(|file| file.state == SaveState::Skipped));
        let saved = prepare_main_glb_write(&path, &opened.bytes, MainGlbDraft {
            display_name: &draft.manifest.display_name, relative: &relative, expected: &opened.digest,
            placements: &draft.placements, folders: &draft.object_folders, motion: &draft.motion,
            edits: &draft.source_glb_edits, deleted: &Default::default(),
        }).unwrap().4;
        assert_eq!(saved.is_some(), repair);
        if let Some(bytes) = saved { std::fs::write(&path, bytes).unwrap(); }
    }
}

#[test]
fn removed_source_is_a_conflict_and_the_other_source_is_unstarted() {
    use crate::authoring::source_glbs::SourceGlbSave;
    let temp = super::super::tests::SaveTransactionTestDirectory::new();
    let draft = super::super::tests::linked_sources_fixture(&temp.path);
    let source = temp.path.join("source.glb");
    let target = temp.path.join("target.glb");
    std::fs::remove_file(&target).unwrap();
    let failure = SourceGlbSave::prepare_checked(&temp.path, &draft.source_glb_edits).err().unwrap();
    let mut files = Vec::new();
    let doc = scene_document(&draft.scene_id, None, 8, 2);
    plans::append_models(&mut files, &draft, &doc, &temp.path, false);
    failed(&mut files, &failure);
    assert_eq!(files.len(), 2);
    assert!(files.iter().any(|file| file.path == source && file.state == SaveState::Skipped));
    assert!(files.iter().any(|file| file.path == target && file.state == SaveState::Conflict));
    assert!(!target.exists());
}

#[test]
fn failed_batch_distinguishes_replaced_conflicting_and_unstarted_rows() {
    let temp = super::super::tests::SaveTransactionTestDirectory::new();
    assert!(rejected_second(&temp.path, || {}).rollback_complete());
}

#[cfg(windows)]
#[test]
fn recovery_report_distinguishes_old_files_from_a_blocked_stage() {
    use feathrise_scene_save::authoring_transaction::{ensure_no_pending_writes, recover_interrupted_writes};
    use std::os::windows::fs::OpenOptionsExt;
    let temp = super::super::tests::SaveTransactionTestDirectory::new();
    let root = &temp.path;
    let lock = std::cell::Cell::new(None);
    let error = rejected_second(root, || {
        let stage = std::fs::read_dir(root).unwrap().map(|item| item.unwrap().path())
            .find(|p| p.to_string_lossy().ends_with("-1.stage")).unwrap();
        // FILE_SHARE_READ，允许核对原字节，暂不允许删除这份夹具的暂存件。
        lock.set(Some(std::fs::File::options().read(true).share_mode(1).open(stage).unwrap()));
    });
    assert_eq!(error.reload_asset_paths(), &["a.glb"]);
    assert!(error.transaction().unwrap().unrestored_targets().is_empty());
    assert!(ensure_no_pending_writes(root).is_err() && recover_interrupted_writes(root).is_err());
    drop(lock);
    assert_eq!(recover_interrupted_writes(root).unwrap(), 1);
    assert!(ensure_no_pending_writes(root).is_ok());
    assert!(error.rollback_complete() && error.transaction().unwrap().message().contains("清理"));
}

fn rejected_second(root: &std::path::Path, block: impl Fn()) -> DraftSaveError {
    let paths = ["a.glb", "b.glb", "c.glb"].map(|p| root.join(p));
    for path in &paths { std::fs::write(path, b"old").unwrap(); }
    let error = (feathrise_editor_scene_io::SCENE_IO.commit)(SaveBatch {
        root,
        writes: paths.iter().map(|path| super::super::transaction::PreparedWrite::new(path.clone(), b"new".to_vec())).collect(),
        deletions: &[],
        access: None,
        check_source: &|path| if path == paths[1] {
            block();
            Err("外部工具已修改来源".into())
        } else { Ok(()) },
    }).unwrap_err();
    let mut files = paths.iter().map(|path| SaveFile::planned(
        scene_document(&SceneId::parse("MAP-report").unwrap(), None, 11, 5), path.clone(), "场景修改的源模型"
    )).collect::<Vec<_>>();
    failed(&mut files, &error);
    assert_eq!(files.iter().map(|row| row.state).collect::<Vec<_>>(),
        [SaveState::RolledBack, SaveState::Conflict, SaveState::Skipped]);
    assert!(files[1].detail.as_deref().unwrap().contains("外部工具"));
    for path in &paths { assert_eq!(std::fs::read(path).unwrap(), b"old"); }
    error
}

#[test]
fn watched_catalog_read_failure_and_conflict_never_blame_the_manifest() {
    use super::super::{domain_files::DraftSourceSaveGuard, transaction::PreparedWrite};
    use feathrise_scene_content::SCENE_CATALOG_ASSET_PATH;
    for unreadable in [true, false] {
        let temp = super::super::tests::SaveTransactionTestDirectory::new();
        let root = &temp.path;
        let mut draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
        draft.boundary_catalog_registration_required = true;
        let manifest = root.join(&draft.folder).join(SCENE_MANIFEST_FILE_NAME);
        let catalog = root.join(SCENE_CATALOG_ASSET_PATH);
        for path in [&manifest, &catalog] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"original").unwrap();
        }
        let guard = DraftSourceSaveGuard::prepare(root, &draft).unwrap();
        let doc = scene_document(&draft.scene_id, None, 4, 1);
        let mut files = vec![SaveFile::planned(doc.clone(), manifest.clone(), "场景清单"),
            SaveFile::planned(doc, catalog.clone(), "场景目录登记")];
        let error = (feathrise_editor_scene_io::SCENE_IO.commit)(SaveBatch {
            root,
            writes: files.iter().map(|file| PreparedWrite::new(file.path.clone(), b"new".to_vec())).collect(),
            deletions: &[], access: None,
            check_source: &|target| {
                assert_eq!(target, manifest);
                if unreadable {
                    std::fs::remove_file(&catalog).unwrap();
                    std::fs::create_dir(&catalog).unwrap();
                } else {
                    std::fs::write(&catalog, b"external").unwrap();
                }
                guard.check(target)
            },
        }).map_err(|error| guard.failure(error)).unwrap_err();
        failed(&mut files, &error);
        assert_eq!(files[0].state, SaveState::Skipped);
        assert_eq!(files[1].state, if unreadable { SaveState::Failed } else { SaveState::Conflict });
        assert_eq!(std::fs::read(&manifest).unwrap(), b"original");
        if unreadable { assert!(catalog.is_dir()); }
        else { assert_eq!(std::fs::read(&catalog).unwrap(), b"external"); }
    }
}

#[test]
fn sdk_stage_and_second_replace_failures_only_blame_the_actual_file() {
    use super::super::transaction::{PreparedWrite, commit_prepared_writes_checked};
    let doc = scene_document(&SceneId::parse("MAP-report").unwrap(), None, 11, 5);
    for phase in [FailurePhase::Stage, FailurePhase::Replace] {
        let temp = super::super::tests::SaveTransactionTestDirectory::new();
        let paths = ["first.json", "second.json", "last.json"].map(|p| temp.path.join(p));
        std::fs::write(&paths[0], b"old").unwrap();
        let mut files = paths.iter().map(|path| SaveFile::planned(doc.clone(), path.clone(), "场景关联资源")).collect::<Vec<_>>();
        let writes = vec![
            PreparedWrite::new(paths[0].clone(), b"new".to_vec()),
            PreparedWrite::deferred(paths[1].clone(), || {
                if phase == FailurePhase::Stage { Err("测试暂存失败".into()) } else { Ok(b"new".to_vec()) }
            }),
            PreparedWrite::new(paths[2].clone(), b"new".to_vec()),
        ];
        let failure = commit_prepared_writes_checked(writes, |index, _| {
            // 所有暂存通过后，外部工具占用第二项目标。首项将真实发布再恢复。
            if index == 1 { std::fs::create_dir(&paths[1]).unwrap(); }
            Ok(())
        }).unwrap_err();
        assert_eq!(failure.phase(), Some(phase));
        assert_eq!(failure.failed_target(), Some(paths[1].as_path()));
        failed(&mut files, &DraftSaveError::from_transaction(&temp.path, failure));
        let first = if phase == FailurePhase::Stage { SaveState::Skipped } else { SaveState::RolledBack };
        assert_eq!(files.iter().map(|row| row.state).collect::<Vec<_>>(), [first, SaveState::Failed, SaveState::Skipped]);
        assert_eq!(std::fs::read(&paths[0]).unwrap(), b"old");
        assert!(!paths[2].exists());
    }
}

#[test]
fn incomplete_rollback_only_marks_the_unrestored_file_uncertain() {
    use super::super::transaction::{PreparedWrite, commit_prepared_writes_checked};
    let temp = super::super::tests::SaveTransactionTestDirectory::new();
    let paths = ["recovered.json", "blocked.json", "last.json"].map(|p| temp.path.join(p));
    for path in &paths { std::fs::write(path, b"old").unwrap(); }
    let doc = scene_document(&SceneId::parse("MAP-report").unwrap(), None, 11, 5);
    let mut files = paths.iter().map(|path| SaveFile::planned(doc.clone(), path.clone(), "场景关联资源")).collect::<Vec<_>>();
    let writes = paths.iter().map(|path| PreparedWrite::new(path.clone(), b"new".to_vec())).collect();
    let failure = commit_prepared_writes_checked(writes, |index, _| {
        if index == 3 {
            std::fs::remove_file(&paths[1]).unwrap();
            std::fs::create_dir(&paths[1]).unwrap();
            return Err("测试第三项无法发布".into());
        }
        Ok(())
    }).unwrap_err();
    assert!(!failure.rollback_complete());
    assert_eq!(failure.unrestored_targets(), &paths[1..2]);
    failed(&mut files, &DraftSaveError::from_transaction(&temp.path, failure));
    assert_eq!(files.iter().map(|row| row.state).collect::<Vec<_>>(),
        [SaveState::RolledBack, SaveState::Uncertain, SaveState::Failed]);
    assert_eq!(std::fs::read(&paths[0]).unwrap(), b"old");
    assert!(paths[1].is_dir());
    assert_eq!(std::fs::read(&paths[2]).unwrap(), b"old");
}

#[test]
fn request_generation_distinguishes_equal_local_tickets_and_repeated_rejections() {
    let mut draft = model(0);
    draft.manifest.terrain.height_path = Some("scenes/test/height.json".to_owned());
    let mut report = SceneSaveReport::default();
    let error = DraftSaveError::from("预检拒绝");
    let joint = report.begin(&draft, None, 5, Some(7), 1);
    joint.complete(&draft, &Err(DraftSaveError::from("预检拒绝")));
    report.finish(1, false, None);
    let global = &report.latest.as_ref().unwrap()[0].document;
    assert_eq!(global, &global_file(&workspace_asset_root(), 7, 1).document);
    assert_eq!(report.request_generation(), 1);
    report.global(7, 1, SaveState::Running, None);
    report.global(7, 1, SaveState::Written, None);
    assert_eq!(report.request_generation(), 2);
    for expected in [3, 4] {
        report.global(7, 0, SaveState::Failed, Some(&error));
        assert_eq!(report.request_generation(), expected);
    }
    let session = EditorAuthoringSession { draft: Some(draft), revision: 5, ..default() };
    for expected in [5, 6] {
        report.reject(&session, None, &GlobalEnvironmentAuthoringState::default(), false, "建筑预检未通过", None);
        assert_eq!(report.request_generation(), expected);
    }
    let draft = session.draft.unwrap();
    report.start_sparse(&draft, None, 5, 1);
    report.finish_sparse(1, SaveState::Written, "已保存高度块".into(), true);
    let continuation = report.begin(&draft, None, 5, Some(7), 1);
    continuation.complete(&draft, &Err(error));
    report.finish(1, false, None);
    assert_eq!(report.request_generation(), 7);
    assert_eq!(report.latest.as_ref().unwrap()[0].state, SaveState::Written);
    report.start_sparse(&draft, None, 5, 1);
    assert_eq!(report.request_generation(), 8); // 同一高度源连续保存，稀疏票据不一定变化。
}

#[test]
fn global_result_keeps_the_original_revision_and_published_sparse_step() {
    let mut draft = model(1);
    draft.manifest.terrain.height_path = Some("scenes/test/height.json".to_owned());
    let mut report = SceneSaveReport::default();
    report.start_sparse(&draft, None, 11, 2);
    report.finish_sparse(2, SaveState::Written, "已保存高度块".into(), true);
    report.global(7, 19, SaveState::Running, None);
    assert!(report.global_files().is_none());
    assert_eq!(report.latest.as_ref().unwrap()[1].state, SaveState::Running);
    report.global(7, 19, SaveState::Written, Some(&DraftSaveError::from("全局配置无效")));
    let files = report.latest.as_deref().unwrap();
    assert_eq!(files[0].state, SaveState::Written);
    assert_eq!(files[1].state, SaveState::Failed);
    assert_eq!(files[1].document.revision, 7);
    assert_eq!(report.request_generation(), 1);
    report.global(9, 20, SaveState::Running, None);
    report.global(9, 20, SaveState::PendingAdoption, None);
    assert_eq!(report.request_generation(), 2);
    assert_eq!(report.scene_files().unwrap().0, 1);
    let (generation, files) = report.global_files().unwrap();
    assert_eq!(generation, 2);
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].state, SaveState::PendingAdoption);
    assert_eq!(files[0].detail.as_deref(), Some(super::super::global::STALE_GLOBAL));
}

#[test]
fn failed_adoption_diagnostic_cannot_replace_a_new_generation() {
    let mut report = SceneSaveReport::default();
    let scene = SceneId::parse("MAP-report").unwrap();
    let doc = scene_document(&scene, None, 11, 5);
    let mut pending = SaveFile::planned(doc, PathBuf::from("scene.glb"), "场景摆放与动画");
    pending.state = SaveState::PendingAdoption;
    report.latest = Some(Arc::from([pending]));
    report.waiting = Some((scene.clone(), Arc::default()));
    let mut gate = WaterFileHandoff::default();
    gate.mark_unresolved(scene, "测试旧交接失败".into());
    report.settle(&gate);
    assert!(report.diagnostic.is_some());
    report.global(11, 5, SaveState::Running, None); // 即便本地票据相同，也只认真实请求代次。
    let current = report.global_files().unwrap().1.clone();
    let limit = Instant::now() + Duration::from_secs(5);
    while report.diagnostic.is_some() {
        report.settle(&gate);
        assert!(Instant::now() < limit, "未归还旧交接诊断");
        std::thread::yield_now();
    }
    assert!(Arc::ptr_eq(&current, report.global_files().unwrap().1));
    assert_eq!(report.scene_files().unwrap().1[0].detail.as_deref(), Some("测试旧交接失败"));
}
