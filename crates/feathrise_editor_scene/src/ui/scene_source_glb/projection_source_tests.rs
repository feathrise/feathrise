use super::*;
use feathrise_editor_mesh_projection::test_glb;
use bevy::{asset::{AssetApp, AssetEventSystems}, world_serialization::{WorldAsset, WorldAssetRoot, WorldInstance, WorldSerializationPlugin}};
use crate::{authoring::{EditorAuthoringSession, source_glbs::{self, NativeChange, surface::{MeshCommitKind, open_node_fixture}, SourceGlbTarget,
    SourceNodeAddress, SourcePrimitivePositionEdit}},
    ui::scene_context_menu::{SceneObjectKey, SceneObjectTarget},
    viewport::placement_move::interaction_tests as fixture};
use feathrise_editor_animation_model::data::GlbStructure;
use feathrise_scene_content::{ScenePlacementsAsset, SCENE_SCHEMA_VERSION};
use feathrise_scene_glb::write_scene_placements_glb;
use serde_json::json;

impl SceneProjection {
    /// 只读取首次完成比较、尚未包装的真实图元，不改动投影阶段或回执。
    pub(crate) fn compared_source_mesh(&self) -> Option<Handle<Mesh>> {
        let job = self.job.as_ref()?;
        if !matches!(job.phase, Phase::Compared(_)) || !can_retry_unpublished(job) { return None; }
        job.source_mesh.as_ref()?.meshes.values().next().cloned()
    }

    pub(crate) fn retrying_comparison(&self) -> bool {
        self.job.as_ref().is_some_and(|job| matches!(job.phase, Phase::RetryComparison))
    }
}

#[test]
fn ready_primitives_share_frame_bytes_and_stop_at_the_first_pending_proof() {
    use bevy::{asset::RenderAssetUsages, mesh::PrimitiveTopology};
    let pair = MeshVersions { original: 1, candidate: 2, barrier: 0 };
    // 每份位置数据占整帧 3/4。第二份只能比较前 1/4，第三项不能提前开始。
    let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0f32; 3]; BYTES_PER_FRAME / 16]);
    let mut proofs = [(); 3].map(|_| (test_glb::operations().compare)(&mesh, &mesh, pair).unwrap());
    let mut seen = Vec::new();
    compare_ready_primitives(proofs.len(), |bytes| {
        seen.push(*bytes);
        proofs[seen.len() - 1].advance_budgeted(&mesh, &mesh, pair, bytes)
    }).unwrap();
    assert_eq!(seen, [BYTES_PER_FRAME, BYTES_PER_FRAME / 4]);
    let mut next = BYTES_PER_FRAME;
    assert!(proofs[1].advance_budgeted(&mesh, &mesh, pair, &mut next).unwrap());
    assert_eq!(next, BYTES_PER_FRAME / 2, "下一帧只续比未读部分");
}

#[test]
fn small_primitives_stop_at_the_node_budget_or_the_next_unready_asset() {
    let mut visits = 0;
    compare_ready_primitives(NODES_PER_FRAME + 1, |_| { visits += 1; Ok(true) }).unwrap();
    assert_eq!(visits, NODES_PER_FRAME);
    visits = 0;
    compare_ready_primitives(3, |_| { visits += 1; Ok(visits == 1) }).unwrap();
    assert_eq!(visits, 2, "等待资产时不在同帧重试或跳过当前图元");
}

#[test]
fn persistent_source_proof_waits_for_backlog_and_rejects_changed_global_barrier() {
    use bevy::asset::AssetEvent;
    let (mut app, _, _) = fixture::app();
    app.init_asset::<Mesh>().init_resource::<MeshAssetVersions>()
        .add_systems(PostUpdate, mesh_asset_versions::before_flush.before(AssetEventSystems))
        .add_systems(PostUpdate, mesh_asset_versions::collect.after(AssetEventSystems));
    let (source, unrelated) = {
        let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
        (meshes.add(Cuboid::default()), meshes.add(Cuboid::default()))
    };
    app.world_mut().resource_mut::<MeshAssetVersions>().watch(source.id());
    app.update();
    let mut source = {
        let mut versions = app.world_mut().resource_mut::<MeshAssetVersions>();
        let mut proof = SourceMesh::new(&mut versions, "baseline".into(), None);
        proof.capture(&mut versions, 0, &source).unwrap();
        versions.unwatch(source.id());
        proof
    };
    assert!(matches!(source_proof_current(app.world(), Some(&source)), Ok(true)));
    assert!(!source_baseline_changed(Some(&source), "baseline"));
    // 文件或外链先于 AssetEvent 换代时，原 Mesh 票据暂时仍相等，也必须重新比较。
    assert!(source_baseline_changed(Some(&source), "saved-or-external-update"));
    for _ in 0..257 { app.world_mut().write_message(AssetEvent::Modified { id: unrelated.id() }); }
    app.update();
    assert!(matches!(source_proof_current(app.world(), Some(&source)), Ok(false)));
    app.update();
    assert!(source_proof_current(app.world(), Some(&source)).is_err());
    assert!(source.retire(&mut app.world_mut().resource_mut::<MeshAssetVersions>()));
}

#[test]
fn source_recheck_restarts_at_the_first_primitive_and_rejects_changed_geometry() {
    let (mut app, _, _) = fixture::app();
    app.insert_resource(test_glb::operations());
    app.init_asset::<Mesh>().init_resource::<MeshAssetVersions>().init_resource::<AuthoringRetirement>()
        .init_resource::<HierarchyWatch>()
        .add_systems(PostUpdate, mesh_asset_versions::before_flush.before(AssetEventSystems))
        .add_systems(PostUpdate, mesh_asset_versions::collect.after(AssetEventSystems));
    let (first, second, baseline, large) = {
        let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
        let mut wide = Mesh::new(bevy::mesh::PrimitiveTopology::TriangleList, bevy::asset::RenderAssetUsages::default());
        wide.insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0; 3]; BYTES_PER_FRAME / 12 + 2]);
        (meshes.add(Cuboid::default()), meshes.add(wide.clone()), meshes.add(Cuboid::default()), meshes.add(wide))
    };
    let mut versions = app.world_mut().resource_mut::<MeshAssetVersions>();
    let group = versions.new_group();
    let mut source = SourceMesh::new(&mut versions, "baseline".into(), None);
    source.capture(&mut versions, 0, &first).unwrap();
    source.capture(&mut versions, 1, &second).unwrap();
    let mut job = tests::compared_job(Entity::PLACEHOLDER, group);
    job.source_mesh = Some(source);
    job.primitive_count = Some(2);
    app.update();
    // 已扫描完实例，但还没有发布。来源再次失效必须回到磁盘核验，不得进入失败或直接显示。
    for _ in 0..257 { app.world_mut().write_message(AssetEvent::Modified { id: baseline.id() }); }
    app.update();
    app.update();
    advance_job(app.world_mut(), &mut job);
    assert!(matches!(job.phase, Phase::RetryComparison));
    advance_job(app.world_mut(), &mut job);
    assert!(matches!(job.phase, Phase::CheckSource));
    job.phase = Phase::CompareSource;
    job.source_check = Some(SourceCheck {
        asset: MeshCandidateAsset::from_handles(0, vec![baseline, large.clone()]),
        next: 0, visual_bytes: 0, version: None, comparison: None,
    });
    for _ in 0..2 { advance_source_check(app.world_mut(), &mut job).unwrap(); }
    let check = job.source_check.as_ref().unwrap();
    assert!(check.next == 1 && check.comparison.is_some());
    // 第二个图元尚未比完时，第一个图元真的被改写。旧进度和临时监听必须一起撤销。
    app.world_mut().resource_mut::<Assets<Mesh>>().get_mut(&first).unwrap()
        .insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[3.0, 0.0, 0.0]; 24]);
    app.update();
    advance_source_check(app.world_mut(), &mut job).unwrap();
    let check = job.source_check.as_ref().unwrap();
    assert!(check.next == 0 && check.comparison.is_none());
    assert!(app.world().resource::<MeshAssetVersions>().pair(second.id(), large.id()).is_none());
    let error = advance_source_check(app.world_mut(), &mut job).unwrap_err();
    assert!(error.contains("网格顶点与来源不同"), "{error}");
    assert!(source_proof_current(app.world(), job.source_mesh.as_ref()).is_err());
}

#[test]
fn saved_source_rechecks_full_mesh_and_rejects_a_late_real_change() {
    let (mut app, _, _) = fixture::app();
    app.init_asset::<Mesh>().init_resource::<MeshAssetVersions>()
        .add_systems(PostUpdate, mesh_asset_versions::before_flush.before(AssetEventSystems))
        .add_systems(PostUpdate, mesh_asset_versions::collect.after(AssetEventSystems));
    let (source, baseline) = {
        let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
        (meshes.add(Cuboid::default()), meshes.add(Cuboid::default()))
    };
    {
        let mut versions = app.world_mut().resource_mut::<MeshAssetVersions>();
        versions.watch(source.id()); versions.watch(baseline.id());
    }
    app.update();
    let mut previous = {
        let mut versions = app.world_mut().resource_mut::<MeshAssetVersions>();
        let mut proof = SourceMesh::new(&mut versions, "old-disk-and-external".into(), None);
        proof.capture(&mut versions, 0, &source).unwrap();
        proof
    };
    let new_positions = vec![[2.0, 0.0, 0.0]; 24];
    app.world_mut().resource_mut::<Assets<Mesh>>().get_mut(&baseline).unwrap()
        .insert_attribute(Mesh::ATTRIBUTE_POSITION, new_positions.clone());
    app.update();
    assert!(matches!(source_proof_current(app.world(), Some(&previous)), Ok(true)));
    assert!(source_baseline_changed(Some(&previous), "new-disk-and-external"));
    let comparison = |app: &App| {
        let versions = app.world().resource::<MeshAssetVersions>().pair(source.id(), baseline.id()).unwrap();
        let meshes = app.world().resource::<Assets<Mesh>>();
        SourceComparison { mesh: baseline.clone(), expected: versions,
            proof: (test_glb::operations().compare)(meshes.get(&source).unwrap(), meshes.get(&baseline).unwrap(), versions).unwrap() }
    };
    let mut different = comparison(&app);
    loop {
        match advance_source_comparison(app.world(), &source, &mut different, 64) {
            Ok(None) => {},
            Err(_) => break,
            Ok(Some(_)) => panic!("内存旧来源与新磁盘基线不同时不能换代"),
        }
    }
    app.world_mut().resource_mut::<Assets<Mesh>>().get_mut(&source).unwrap()
        .insert_attribute(Mesh::ATTRIBUTE_POSITION, new_positions.clone());
    app.update();
    assert!(source_proof_current(app.world(), Some(&previous)).is_err());
    let mut interrupted = comparison(&app);
    assert!(advance_source_comparison(app.world(), &source, &mut interrupted, 4).unwrap().is_none());
    app.world_mut().resource_mut::<Assets<Mesh>>().get_mut(&source).unwrap()
        .insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[3.0, 0.0, 0.0]; 24]);
    app.update();
    assert!(advance_source_comparison(app.world(), &source, &mut interrupted, 64).is_err());
    app.world_mut().resource_mut::<Assets<Mesh>>().get_mut(&source).unwrap()
        .insert_attribute(Mesh::ATTRIBUTE_POSITION, new_positions);
    app.update();
    let mut complete = comparison(&app);
    let current = loop {
        if let Some(version) = advance_source_comparison(app.world(), &source, &mut complete, 64).unwrap() { break version; }
    };
    let versions = app.world().resource::<MeshAssetVersions>();
    assert_eq!(versions.pair(source.id(), source.id()), Some(current));
    previous.version = versions.group_version(previous.group).unwrap();
    previous.baseline_hash = "new-disk-and-external".into();
    assert!(matches!(source_proof_current(app.world(), Some(&previous)), Ok(true)));
    assert!(!source_baseline_changed(Some(&previous), "new-disk-and-external"));
    let mut versions = app.world_mut().resource_mut::<MeshAssetVersions>();
    assert!(previous.retire(&mut versions));
    versions.unwatch(source.id()); versions.unwatch(baseline.id());
}

/// 两个真实 World 实例同时换树时，草稿的重新发现意图必须存活，但旧节点及监听不能泄漏。
#[test]
fn world_reload_keeps_draft_recovery_and_scene_close_releases_source() {
    let placements = ["author", "native"].into_iter().map(|id| json!({
        "id":id, "asset_target":{"kind":"cuboid", "size_mm":[1000,1000,1000],
            "color_srgb":[128,128,128], "roughness_milli":500, "collision":true},
        "translation":[0,0,0], "yaw_degrees":0, "scale":[1,1,1]
    })).collect::<Vec<_>>();
    let scene: ScenePlacementsAsset = serde_json::from_value(json!({
        "schema_version":SCENE_SCHEMA_VERSION, "scene_id":"SCENE-source-reload", "placements":placements
    })).unwrap();
    let bytes = write_scene_placements_glb(&scene, "source.glb", None).unwrap();
    let mut document = GlbStructure::from_bytes(&bytes).unwrap();
    document.set_node_extra(2, "feathrise_builtin", None).unwrap();
    document.set_node_extra(2, "feathrise_builtin_mesh", None).unwrap();
    let original = document.encode().unwrap();
    let root = std::env::temp_dir().canonicalize().unwrap();
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let relative = format!("feathrise-scene-reload-{}-{nonce}.glb", std::process::id());
    let path = root.join(&relative);
    struct TempFile(std::path::PathBuf);
    impl Drop for TempFile { fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); } }
    let _temp = TempFile(path.clone());
    std::fs::write(&path, &original).unwrap();
    let mesh_index = document.node(2).unwrap().mesh.unwrap();
    let target = SourceGlbTarget { path: relative.clone(), world: Mat4::IDENTITY,
        node: Some(SourceNodeAddress { scene: 0, index: 2, path: document.node_path_in_scene(0, 2).unwrap().into(),
            mesh: Some(mesh_index as u32) }) };
    let before = source_glbs::SourceGlbEdits::default();
    let (mesh, primitives, _) = source_glbs::read_mesh(&root, &target, &before).unwrap();
    let (positions, indices) = &primitives[0];
    let mut moved = positions.clone();
    moved[0] += Vec3::Z;
    let changes: Arc<[SourcePrimitivePositionEdit]> = vec![SourcePrimitivePositionEdit { primitive: 0, expected_positions: positions.clone().into(),
        expected_indices: indices.clone().into(), positions: moved.into(), local_linear: Mat3::IDENTITY,
        affected: vec![0].into(), mirrored: Default::default(), weighted: Default::default() }].into();
    let scene = open_node_fixture(&root, &before, &target).unwrap();
    let cancel = AtomicBool::new(false);
    let change = NativeChange::Positions(changes);
    let prepare = || {
        let next = change.edit_document(&scene.document, scene.node, mesh, &cancel).unwrap().unwrap();
        bevy::tasks::block_on(feathrise_editor_scene_glb::surface::commit_document(&scene, &root, &cancel, next, MeshCommitKind::Geometry)).unwrap().after
    };
    let draft = prepare();
    // 两个方块最初共享网格，真实几何事务已为目标写时复制。保留另一个目录的原始绑定，
    // 同路径、同名、同节点也必须从场景当前草稿读取本次复制后的编号。
    let binding = draft.version(&relative).unwrap().file.node_binding(2).unwrap();
    let mut browser = crate::ui::gltf_browser::EditorGltfBrowserState::default();
    browser.load_test_file(&root, &relative, document.json().clone());
    let selected = |edits| browser.mounted_mesh_index(edits, &relative, 2, &binding.node_path, &binding.mesh_name);
    assert_eq!(selected(&before), Some(mesh_index as u32));
    assert_ne!(selected(&before), binding.mesh_index);
    assert_eq!(selected(&draft), binding.mesh_index);
    // 确认后画面先到而输入仍是旧版，应等待当前作者版本，而不是撤销已确认画面。
    assert!(!presented_history_rebuild(Some(&draft), &before, &draft));
    assert!(!presented_history_rebuild(Some(&draft), &draft, &draft));
    // 用户紧接着撤销到旧 entry 时，entry 没变但画面仍是新版本，必须重新投影。
    assert!(presented_history_rebuild(Some(&draft), &before, &before));
    let unrelated = source_glbs::SourceGlbEdits::default();
    assert!(!presented_history_rebuild(Some(&draft), &before, &unrelated));

    let (mut app, _, _) = fixture::app();
    app.insert_resource(test_glb::operations())
        .add_plugins(WorldSerializationPlugin).init_asset::<Mesh>()
        .init_resource::<MeshAssetVersions>().init_resource::<DisplayedIndex>().init_resource::<AuthoringRetirement>()
        .add_observer(remember_displayed).add_observer(forget_displayed)
        .add_systems(Update, (retire_sources, crate::authoring::poll_authoring_retirement))
        .add_systems(PostUpdate, mesh_asset_versions::before_flush.before(AssetEventSystems))
        .add_systems(PostUpdate, mesh_asset_versions::collect.after(AssetEventSystems));
    app.world_mut().resource_mut::<EditorAuthoringSession>().draft.as_mut().unwrap().source_glb_edits = draft.clone();
    app.finish();
    app.cleanup();
    let source = app.world_mut().resource_mut::<Assets<Mesh>>().add(Cuboid::default());
    let previous = app.world_mut().resource_mut::<Assets<Mesh>>().add(Cuboid::default());
    let mut inner = World::new();
    inner.spawn_empty();
    let scene_asset = app.world_mut().resource_mut::<Assets<WorldAsset>>().add(WorldAsset::new(inner));
    let roots = [app.world_mut().spawn(WorldAssetRoot(scene_asset.clone())).id(),
        app.world_mut().spawn(WorldAssetRoot(scene_asset.clone())).id()];
    for mesh in [&previous, &source] { app.world_mut().resource_mut::<MeshAssetVersions>().watch(mesh.id()); }
    app.update();
    let nodes = roots.map(|root| app.world().get::<Children>(root).unwrap()[0]);
    let instances = roots.map(|root| **app.world().get::<WorldInstance>(root).unwrap());
    let session = app.world().resource::<EditorAuthoringSession>();
    let scene_id = session.draft.as_ref().unwrap().scene_id.clone();
    let revision = session.revision;
    for (index, (&root, &node)) in roots.iter().zip(nodes.iter()).enumerate() {
        let source = if index == 0 { &previous } else { &source };
        let primitive = app.world_mut().spawn((Mesh3d(source.clone()), ChildOf(node))).id();
        let entry = SceneNativeEntry { object: SceneObjectTarget { scene_id: scene_id.clone(), revision,
            key: SceneObjectKey::Placement { index, id: format!("same-source-{index}"), mesh: None },
            name: "网格".into(), hidden: false, locked: false, copyable: true },
            source: target.clone(), edits: draft.clone(), hash: draft.version(&relative).unwrap().content_hash.clone(),
            root, node: 2, entity: node, world: Mat4::IDENTITY };
        let mut versions = app.world_mut().resource_mut::<MeshAssetVersions>();
        let mut source_mesh = SourceMesh::new(&mut versions, "baseline".into(), None);
        source_mesh.capture(&mut versions, 0, source).unwrap();
        versions.unwatch(source.id());
        app.world_mut().entity_mut(node).insert(SceneDisplayedMesh { entry, primitive, mesh: source.clone(), visual: None,
            source_mesh,
            source: DisplayedSource::Draft(draft.version(&relative).unwrap().clone()),
            baseline_hash: "baseline".into(), saved: 0, primitives: 1 });
    }
    let key = (relative.clone(), 2);
    // 撤销 UV 时，旧批次可能尚未卸下。旧来源失效不得让新发布节点丢失广播资格。
    app.world_mut().resource_mut::<Assets<Mesh>>().get_mut(&previous).unwrap()
        .insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[3.0, 0.0, 0.0]; 24]);
    app.update();
    let old = app.world().get::<SceneDisplayedMesh>(nodes[0]).unwrap();
    assert!(source_proof_current(app.world(), Some(&old.source_mesh)).is_err());
    let group = &app.world().resource::<DisplayedIndex>().groups[&key];
    assert_eq!(group.owners.len(), 2);
    assert_eq!(group.entry.entity, nodes[1]);
    assert!(broadcast_source_current(app.world(), group));
    // 修改另一份文件时，A 的发现游标和正在准备的实例仍能沿用已冻结的 A。
    let mut pending = app.world().resource::<DisplayedIndex>().groups[&key].entry.clone();
    let mut with_other = draft.clone();
    with_other.stage_for_test("other.glb".into(), draft.version(&relative).unwrap().clone());
    assert!(with_other.verify_current(&draft).is_err());
    let set_edits = |world: &mut World, edits| {
        world.resource_mut::<EditorAuthoringSession>().draft.as_mut().unwrap().source_glb_edits = edits;
    };
    set_edits(app.world_mut(), with_other.clone());
    assert!(broadcast_source_current(app.world(), &app.world().resource::<DisplayedIndex>().groups[&key]));
    assert!(refresh_display_entry(app.world_mut(), &mut pending));
    assert!(pending.edits.verify_current(&with_other).is_ok());
    assert!(current_entry_session(app.world(), &pending).is_some());
    // 即便路径、摘要和字节内容相同，也不能把另一代来源当成悬挂任务持有的版本。
    let mut replacement = with_other.clone();
    let copy = prepare();
    let mut other = copy.version(&relative).unwrap().clone();
    other.content_hash.clone_from(&draft.version(&relative).unwrap().content_hash);
    replacement.stage_for_test(relative.clone(), other);
    for stale in [replacement, before.clone()] {
        set_edits(app.world_mut(), stale);
        assert!(!broadcast_source_current(app.world(), &app.world().resource::<DisplayedIndex>().groups[&key]));
        assert!(current_entry_session(app.world(), &pending).is_none());
        assert!(!refresh_display_entry(app.world_mut(), &mut pending));
    }
    // 最后一根刚被领取就撤销，不能因为发现任务失效跳过这个摆放。
    install_hierarchy_watch(app.world_mut());
    acquire_primitive_watch(app.world_mut());
    {
        let mut index = app.world_mut().resource_mut::<DisplayedIndex>();
        index.groups.get_mut(&key).unwrap().cursor = roots.len();
        index.discovery = Some(BroadcastScan { key: key.clone(), root: roots[1], root_revision: 1,
            scanner: InstanceNodeScan::new(SceneWatch::Background, roots[1], 2, 1) });
    }
    assert!(next_broadcast(app.world_mut()).is_none());
    let index = app.world().resource::<DisplayedIndex>();
    assert!(index.discovery.is_none());
    assert_eq!(index.groups[&key].cursor, roots.len() - 1);
    assert_eq!(app.world().resource::<PrimitiveWatchOwners>().users, 0);
    set_edits(app.world_mut(), draft.clone());
    assert!(refresh_display_entry(app.world_mut(), &mut pending));
    drop((pending, with_other));
    // Added 事件会被 Bevy 短暂防抖；先让它收口，再实际改内容触发新的 Modified。
    for _ in 0..6 { app.update(); }
    app.world_mut().resource_mut::<Assets<WorldAsset>>().get_mut(&scene_asset).unwrap().world.spawn_empty();
    // Bevy 自己撤销全部旧子树并在原实例 ID 下重新生成。
    for _ in 0..10 { app.update(); }
    assert!(nodes.iter().all(|node| app.world().get_entity(*node).is_err()));
    assert_eq!(roots.map(|root| **app.world().get::<WorldInstance>(root).unwrap()), instances);
    assert!(roots.iter().all(|root| app.world().get::<Children>(*root).is_some_and(|children| !children.is_empty())));
    refresh_recovery_groups(app.world_mut());
    let group = &app.world().resource::<DisplayedIndex>().groups[&(relative.clone(), 2)];
    assert!(group.owners.is_empty() && broadcast_source_current(app.world(), group));
    assert!(app.world().resource::<EditorAuthoringSession>().draft.as_ref().unwrap()
        .source_glb_edits.verify_current(&draft).is_ok());
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert!(app.world().resource::<MeshAssetVersions>().pair(source.id(), source.id()).is_none());
    // 首根无 WorldInstance 不能挡住后面的有效根。批次在根就绪后才激活时，
    // 目录和 WorldInstance 均未改变，只有活动门换代，已耗尽的组仍须重新发现同伴。
    app.init_resource::<ScenePlacementGateEpoch>()
        .add_observer(crate::ui::placement_instances::register_placement_instance_root);
    let unavailable = app.world_mut().spawn_empty().id();
    for (i, root) in [unavailable, roots[0], roots[1]].into_iter().enumerate() {
        let mut record = fixture::record();
        record.asset_path.clone_from(&relative);
        record.id = format!("reload-{i}");
        app.world_mut().entity_mut(root).insert(feathrise_scene::ScenePlacementInstance::new(&scene_id, &record));
    }
    let next_root = |world: &mut World| {
        let scan = world.resource_scope(|world, mut index: Mut<DisplayedIndex>| begin_broadcast(world, &mut index))?;
        let root = scan.root;
        retire_discovery(world, scan);
        Some(root)
    };
    let directory = app.world().resource::<PlacementInstanceIndex>().source_revision(&relative).unwrap();
    assert_eq!(next_root(app.world_mut()), Some(roots[0]));
    assert_eq!(next_root(app.world_mut()), Some(roots[1]));
    assert_eq!(next_root(app.world_mut()), None);
    app.insert_resource(ScenePlacementGateEpoch::default());
    assert_eq!(app.world().resource::<PlacementInstanceIndex>().source_revision(&relative), Some(directory));
    assert_eq!(next_root(app.world_mut()), Some(roots[0]));
    assert_eq!(app.world().resource::<PrimitiveWatchOwners>().users, 0);
    // 整树已换代，首个新标记还未建立时撤销到基线，再重做仍能重新发现同源摆放。
    app.world_mut().resource_mut::<EditorAuthoringSession>().redo.push(
        crate::authoring::EditorCommand::SourceGlbsChanged {
            before: before.clone(), after: draft.clone(), bytes: 0, sources: [relative.clone()].into(),
        });
    set_edits(app.world_mut(), before);
    refresh_recovery_groups(app.world_mut());
    let dormant = &app.world().resource::<DisplayedIndex>().groups[&key];
    assert!(!broadcast_source_current(app.world(), dormant));
    assert!(dormant.entry.edits.version(&relative).is_none());
    app.world_mut().resource_mut::<EditorAuthoringSession>().redo.clear();
    set_edits(app.world_mut(), draft);
    refresh_recovery_groups(app.world_mut());
    assert!(broadcast_source_current(app.world(), &app.world().resource::<DisplayedIndex>().groups[&key]));
    // 会话真正关闭后分预算释放空组；不依赖后续再次移除节点。
    app.world_mut().resource_mut::<EditorAuthoringSession>().draft = None;
    refresh_recovery_groups(app.world_mut());
    assert!(app.world().resource::<DisplayedIndex>().groups.is_empty());
    let source_id = source.id();
    drop(source);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while app.world().resource::<Assets<Mesh>>().contains(source_id) && std::time::Instant::now() < deadline {
        app.update(); // 正式后台析构与 Bevy 资产回收都必须真正运行。
        std::thread::yield_now();
    }
    assert!(!app.world().resource::<Assets<Mesh>>().contains(source_id), "退休后的最后一份来源强句柄必须释放");
}

impl SceneProjection {
    /// 只读实际发布结果，测试不能代替正式流程创建表面。
    pub(crate) fn projected_entities(&self) -> Option<(Entity, Entity, Entity, Entity)> {
        let job = self.job.as_ref()?;
        let wrapped = job.wrapped.front()?;
        Some((wrapped.proof.instance.node.entity, wrapped.surfaces.group,
            *wrapped.surfaces.originals.values().next()?, job.candidates.visible()?.group()?))
    }

    pub(crate) fn projection_retiring(&self) -> bool { self.retiring.is_some() }
}
