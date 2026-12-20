//! 同字节重载使用真实 Scene0、资产事件和公共历史交接，不伪造节点实例。

use super::*;
use super::before_tests::{Fixture, SceneLayout, positions};
use bevy::{camera::visibility::VisibilitySystems, ecs::change_detection::DetectChanges};
use feathrise_editor_animation_model::{
    assembly::AnimationSystems,
    host::{AnimationHost, AnimationProjectIdentity, SceneEditorNumericScrubMouseGuard},
    media::{AssetPreviewNavigation,
        AssetPreviewWorkspace, ExpandedAssetPreview},
    resources::{MeshGeometryTarget, Session},
};
use feathrise_editor_core::PresetWorkspaceTab;
use feathrise_scene_content::gltf_source::EmbeddedSceneRestPose;
use std::{collections::VecDeque, time::{Duration, Instant}};

/// 只在状态边沿记录少量现场，避免验收逐帧扫描或淹没真实失败。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct TraceKey {
    source_changed: bool,
    pending: bool,
    conflict: bool,
    busy: bool,
    transition: bool,
    scene_ready: bool,
    mesh_count: usize,
    scanning: bool,
    root: Option<Entity>,
    history: bool,
    history_failed: bool,
    source_complete: bool,
    ancestors_complete: bool,
    has_before_asset: bool,
    has_full_asset: bool,
    before_registered: bool,
    before_version: bool,
    before_primitive: bool,
    before_compared: bool,
    before_complete: bool,
    instance_ready: bool,
    revealed: bool,
    patched: bool,
    blocked: bool,
}

#[derive(Resource, Default)]
struct RevalidationTrace {
    previous: Option<TraceKey>,
    events: VecDeque<String>,
}

fn trace_revalidation(editor: Res<AnimationEditorState>, preview: Res<AssetPreviewState>,
    surface: Res<SurfaceProjection>, mut trace: ResMut<RevalidationTrace>) {
    let session = editor.active.as_ref().and_then(|path| editor.sessions.get(path));
    let history = surface.history.as_ref();
    let recovery = history.and_then(|history| history.recovery.as_ref());
    let before = recovery.and_then(|recovery| recovery.before_scene.as_ref());
    let model = preview.model.as_ref();
    let key = TraceKey {
        source_changed: session.is_some_and(|session| session.source_changed),
        pending: session.is_some_and(|session| session.mesh_visual_revalidation.is_some()),
        conflict: session.is_some_and(|session| session.mesh_visual_conflict),
        busy: editor.busy(), transition: editor.mesh_geometry_transition.is_some(),
        scene_ready: model.is_some_and(|model| model.scene_ready),
        mesh_count: model.map_or(0, |model| model.scene_mesh_count),
        scanning: preview.bounds_scan.is_some(), root: preview.scene_root(),
        history: history.is_some(), history_failed: history.is_some_and(|history| history.failed),
        source_complete: recovery.is_some_and(|recovery| recovery.source_complete),
        ancestors_complete: recovery.is_some_and(|recovery| recovery.next_ancestor.is_none()),
        has_before_asset: history.is_some_and(|history| history.before_asset.is_some()),
        has_full_asset: history.is_some_and(|history| history.full.is_some()),
        before_registered: before.is_some(), before_version: before.is_some_and(|before| before.version.is_some()),
        before_primitive: before.is_some_and(|before| before.primitive_complete),
        before_compared: before.is_some_and(|before| before.compared != 0),
        before_complete: before.is_some_and(|before| before.complete),
        instance_ready: history.is_some_and(|history| history.instance.ready()),
        revealed: history.is_some_and(|history| history.instance.revealed()),
        patched: history.is_some_and(|history| history.instance.patched()),
        blocked: surface.failed_document.is_some(),
    };
    if trace.previous == Some(key) { return; }
    if trace.events.len() == 24 { trace.events.pop_front(); }
    trace.events.push_back(format!("{key:?}; editor={}; preview={}; feedback={:?}",
        editor.status, preview.status, editor.structure_feedback));
    trace.previous = Some(key);
}

fn revalidation_diagnostic(app: &App, path: &std::path::Path) -> String {
    let world = app.world();
    let editor = world.resource::<AnimationEditorState>();
    let session = &editor.sessions[path];
    let pending = session.mesh_visual_revalidation.as_ref();
    let preview = world.resource::<AssetPreviewState>();
    let surface = world.resource::<SurfaceProjection>();
    let model = preview.model.as_ref();
    let root = preview.scene_root();
    let node = pending.and_then(|pending| model.and_then(|model| model.scene_nodes.get(&pending.node))).map(|node| node.entity);
    let scene = match &preview.content { AssetPreviewContent::Model { handle, .. } => Some(handle), _ => None };
    let instance = root.and_then(|root| world.get::<WorldInstance>(root)).map(|instance| **instance);
    let source = scene.and_then(|scene| world.resource::<Assets<WorldAsset>>().get(scene))
        .and_then(EmbeddedSceneRestPose::from_asset)
        .and_then(|pose| pending.and_then(|pending| pose.source_node(pending.node)));
    let mapped = scene.and_then(|scene| world.resource::<Assets<WorldAsset>>().get(scene))
        .and_then(|asset| SceneInstance::current(world, asset, instance?, root?))
        .and_then(|identity| identity.source(world, node?));
    let world_assets = world.get_resource_ref::<Assets<WorldAsset>>().unwrap();
    let world_versions = world.resource::<mesh_asset_versions::WorldAssetVersions>();
    let world_events = world.resource::<Messages<AssetEvent<WorldAsset>>>();
    let gltfs = world.get_resource_ref::<Assets<Gltf>>().unwrap();
    let gltf_versions = world.resource::<mesh_asset_versions::GltfAssetVersions>();
    let gltf_events = world.resource::<Messages<AssetEvent<Gltf>>>();
    let gltf = model.map(|model| &model.catalog.gltf);
    let server = world.resource::<AssetServer>();
    let scene_ready = scene.is_some_and(|scene| server.is_loaded_with_dependencies(scene.id()));
    let gltf_ready = gltf.is_some_and(|gltf| server.is_loaded_with_dependencies(gltf.id()));
    let scene_belongs = scene.zip(gltf).is_some_and(|(scene, gltf)|
        gltfs.get(gltf).is_some_and(|gltf| gltf.scenes.first() == Some(scene)));
    let host = world.resource::<AnimationHost>();
    let workspace = world.resource::<AssetPreviewWorkspace>();
    format!("pending={} source_changed={} conflict={} local_recovery={} cursor={}/{} quiescent={} base={} visible={} baseline={} retiring={} failed={:?} root={root:?} node={node:?} source={source:?} mapped={mapped:?} instance={instance:?} scene={:?} scene_loaded={scene_ready} gltf={:?} gltf_loaded={gltf_ready} scene_belongs={scene_belongs} world_settled={} world_pair={:?} gltf_settled={} gltf_pair={:?} selected_tab={:?} selected_path={:?} host_open={} host_closing={} switching={} workspace_active={} expanded={:?} project_matches={:?} target={:?} source_was_clean={:?} pending_scene={:?} before_asset={} full_asset={} trace={:#?}",
        pending.is_some(), session.source_changed, session.mesh_visual_conflict, session.mesh_local_recovery,
        session.cursor, session.history.len(), surface.quiescent(), surface.base.is_some(), surface.slot.visible().is_some(),
        surface.baseline.is_some(), surface.slot.retiring(), surface.failed_document.as_ref().map(|failed| (failed.root, failed.generation)),
        scene.map(|scene| scene.id()), gltf.map(|gltf| gltf.id()),
        world_versions.caught_up_notified(world_assets.last_changed(), world_events),
        scene.and_then(|scene| world_versions.pair(scene.id(), scene.id())),
        gltf_versions.caught_up_notified(gltfs.last_changed(), gltf_events),
        gltf.and_then(|gltf| gltf_versions.content_pair(gltf.id(), gltf.id())),
        preview.selected_tab, preview.selected_path, host.open, host.closing, host.switching_scene,
        workspace.active(host.tab), workspace.expanded.as_ref().map(|tab| (tab.id, &tab.path)),
        pending.map(|pending| host.project_identity.as_ref() == Some(&pending.project)),
        pending.map(|pending| (pending.target.tab, pending.target.root, pending.target.entity, pending.target.generation)),
        pending.map(|pending| pending.source_was_clean), pending.and_then(|pending| pending.scene.as_ref()).map(|scene| scene.id()),
        surface.history.as_ref().is_some_and(|history| history.before_asset.is_some()),
        surface.history.as_ref().is_some_and(|history| history.full.is_some()),
        world.resource::<RevalidationTrace>().events)
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum LateGltfChange { #[default] None, BeforeFlush, AfterFlushTarget, AfterFlushUnrelated }

#[derive(Resource)]
struct LateGltfWrite {
    id: bevy::asset::AssetId<Gltf>,
    written: bool,
    original: Option<(Entity, Handle<Mesh>)>,
    candidate: Option<Entity>,
    forced_candidate: Option<Entity>,
}

/// 在最后一次历史采用之前真实修改 GLTF 资产，而不是手工伪造 AssetEvent。
fn write_gltf_after_source_watch(mut assets: ResMut<Assets<Gltf>>, mut write: ResMut<LateGltfWrite>,
    worlds: Res<Assets<WorldAsset>>, pairs: Query<&VisibilityPair>, surface: Res<SurfaceProjection>) {
    let Some(history) = surface.history.as_ref().filter(|history|
        history.recovery.is_some() && history.instance.revealed() && history.instance.patched()) else { return; };
    if write.written { return; }
    let recovery = history.recovery.as_ref().unwrap();
    let source = recovery.primitives[&0].source;
    let original = surface.base.as_ref().expect("换代前必须核对实际来源图元").originals[&0];
    let mesh = worlds.get(&recovery.source.scene).unwrap().world.get::<Mesh3d>(source).unwrap().0.clone();
    write.original = Some((original, mesh));
    write.candidate = history.instance.group();
    write.forced_candidate = write.candidate.and_then(|group| pairs.get(group).ok()).map(|pair| pair.forced);
    let mut gltf = assets.get_mut(write.id).expect("实际 GLTF 应仍驻留");
    gltf.default_scene = if gltf.default_scene.is_some() { None } else { gltf.scenes.first().cloned() };
    write.written = true;
}

fn app_with_real_root(fixture: &Fixture, layout: SceneLayout, mut late_source_ready: bool)
    -> (App, Arc<AnimationDocument>, MeshCandidateAsset) {
    let (mut app, unrelated, _) = super::super::test_glb::loaded_world_at(&fixture.folder);
    feathrise_editor_animation::test_support::install_document_drive(&mut app);
    crate::ui::mesh_projection::instance_scan::install_hierarchy_watch(app.world_mut());
    app.init_resource::<SceneEditorNumericScrubMouseGuard>()
        .init_resource::<AssetPreviewNavigation>()
        .init_resource::<RevalidationTrace>()
        .init_resource::<SurfaceProjection>()
        .add_systems(Update, super::super::prepare.after(AnimationSystems::Drive))
        .add_systems(Update, trace_revalidation.after(super::super::prepare))
        .add_systems(PostUpdate, super::super::adopt.after(mesh_asset_versions::collect)
            .after(mesh_asset_versions::world_collect).after(mesh_asset_versions::gltf_collect))
        .add_systems(PostUpdate, trace_revalidation.after(super::super::adopt))
        .add_systems(PostUpdate, (super::super::super::model::advance_asset_preview_bounds
            .after(VisibilitySystems::CalculateBounds), super::super::super::model::reveal_asset_preview).chain());
    app.world_mut().add_observer(super::super::super::model::observe_asset_preview_world_ready);
    super::super::super::draft_projection::install(&mut app);

    // 由正式选择与轮询加载根和 Scene0。单独请求 #Scene0 会让 Bevy 重读同一 GLTF。
    let session = Session::new(AnimationDocument::load(&fixture.path).unwrap());
    let mesh_count = if layout == SceneLayout::Single { 1 } else { 2 };
    let mut editor = AnimationEditorState { active: Some(fixture.path.clone()),
        model_generation: Some((fixture.path.clone(), 1)), ..default() };
    editor.sessions.insert(fixture.path.clone(), session);
    let workspace = AssetPreviewWorkspace { expanded: Some(ExpandedAssetPreview { id: 1, path: "fixture.glb".into(),
        return_tab: PresetWorkspaceTab::Scene, view: default(), image: default(),
        framed: false, target: default(), audio_position: 0.0 }), central_active: true, ..default() };
    app.insert_resource(AnimationHost { asset_root: fixture.folder.clone(),
        project_identity: Some(AnimationProjectIdentity { asset_root: fixture.folder.clone(), context: Some(1) }),
        open: true, selected_asset: Some("fixture.glb".into()), sidebar_assets_visible: true,
        tab: PresetWorkspaceTab::AssetPreview, ..default() })
        .init_resource::<AssetPreviewState>().insert_resource(workspace).insert_resource(editor);

    // Scene0 换代会先失去可见资格。由正式画布系统依据当前宿主和布局恢复，不直接写回收口结果。
    app.insert_resource(crate::resources::SceneEditorState { open: true, ..default() })
        .init_resource::<crate::ui::sidebars::SceneEditorSidebarState>()
        .init_resource::<crate::game_authoring::ExternalAssetPreviewRequest>()
        .init_resource::<feathrise_editor_core::PresetWorkspaceState>()
        .add_systems(Update, (super::super::super::loading::sync_asset_preview_selection,
            super::super::super::loading::poll_asset_preview_loading).chain().before(super::super::prepare));
    app.world_mut().resource_mut::<feathrise_editor_core::PresetWorkspaceState>().active_tab = PresetWorkspaceTab::AssetPreview;
    let viewport = || (ComputedNode { size: Vec2::splat(300.0), ..default() }, UiGlobalTransform::default());
    app.world_mut().spawn((feathrise_editor_animation_model::media::AssetPreviewCanvas, viewport()));
    app.world_mut().spawn((crate::viewport::components::ViewportWorkspace, viewport()));
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut roots = app.world().resource::<Messages<AssetEvent<Gltf>>>().get_cursor_current();
    let mut scenes = app.world().resource::<Messages<AssetEvent<WorldAsset>>>().get_cursor_current();
    let mut added = (0, 0);
    let before = loop {
        app.update();
        // 仅观察首载窗口。真实来源与作者草稿各自只能产生一次 Added，不应互相覆盖而触发 Modified。
        for event in roots.read(app.world().resource::<Messages<AssetEvent<Gltf>>>()) {
            match event {
                AssetEvent::Added { .. } => added.0 += 1,
                AssetEvent::Modified { id } => panic!("首载重复改写 GLTF：{id:?}"),
                _ => {}
            }
        }
        for event in scenes.read(app.world().resource::<Messages<AssetEvent<WorldAsset>>>()) {
            match event {
                AssetEvent::Added { .. } => added.1 += 1,
                AssetEvent::Modified { id } => panic!("首载重复改写 Scene0：{id:?}"),
                _ => {}
            }
        }
        let preview = app.world().resource::<AssetPreviewState>();
        let editor = app.world().resource::<AnimationEditorState>();
        let current = &editor.sessions[&fixture.path].document;
        if late_source_ready && app.world().resource::<super::super::super::draft_projection::DraftProjection>()
            .preparing_document(current) {
            // 首载真实根已被监听，编码尚未轮询。让源 Scene0 的依赖通知在下一帧才到达。
            let root = preview.scene_root().unwrap();
            let source = app.world().get::<WorldAssetRoot>(root).unwrap().0.id();
            app.world_mut().write_message(AssetEvent::<WorldAsset>::LoadedWithDependencies { id: source });
            late_source_ready = false;
            continue;
        }
        if preview.displayed_model_document(current).is_some()
            && preview.model.as_ref().is_some_and(|model| model.scene_mesh_count == mesh_count && model.scene_nodes.contains_key(&0))
            && !editor.busy() && !editor.sessions[&fixture.path].source_changed { break current.clone(); }
        assert!(Instant::now() < deadline, "真实完整 Scene0 未就绪：{}\n{}",
            preview.status, revalidation_diagnostic(&app, &fixture.path));
        std::thread::yield_now();
    };
    assert!(!late_source_ready, "必须命中完整草稿准备窗口");
    assert_eq!(added, (2, 2), "首次显示应各加载一份来源和一份完整草稿");
    (app, before, unrelated)
}

#[test]
fn first_scene_retries_after_source_dependencies_arrive_during_encoding() {
    let fixture = Fixture::with_layout(false, SceneLayout::OtherNode);
    let (app, document, _) = app_with_real_root(&fixture, SceneLayout::OtherNode, true);
    let preview = app.world().resource::<AssetPreviewState>();
    assert!(preview.displayed_model_document(&document).is_some());
    assert_eq!(preview.model.as_ref().unwrap().scene_mesh_count, 2);
}

fn current_surface(app: &App, node_index: usize, primitive_index: usize) -> (Entity, Entity, Handle<Mesh>) {
    let preview = app.world().resource::<AssetPreviewState>();
    let root = preview.scene_root().unwrap();
    let node = preview.model.as_ref().unwrap().scene_nodes[&node_index].entity;
    let instance = **app.world().get::<WorldInstance>(root).expect("必须使用实际 WorldInstance");
    let spawner = app.world().resource::<WorldInstanceSpawner>();
    assert!(spawner.instance_is_ready(instance));
    let primitive = spawner.iter_instance_entities(instance).find(|&entity|
        app.world().get::<EmbeddedPrimitive>(entity).is_some_and(|value| value.index == primitive_index)
            && app.world().get::<ChildOf>(entity).is_some_and(|parent| parent.parent() == node
                || app.world().get::<NodeSurfaceGroup>(parent.parent()).is_some_and(|group| group.node == node))
            && app.world().get::<Mesh3d>(entity).is_some()).expect("真实实例缺少图元");
    (node, primitive, app.world().get::<Mesh3d>(primitive).unwrap().0.clone())
}

#[derive(Default)]
struct Reload {
    layout: SceneLayout,
    external_change: Option<usize>,
    late_gltf_write: LateGltfChange,
    reparent: bool,
    replaced_tab: u8,
    spoof: u8,
    external_world_change: u8,
    use_candidate_root: bool,
    save: bool,
}

fn real_same_byte_reload(case: Reload) {
    let Reload { layout, external_change, late_gltf_write, reparent, replaced_tab, spoof,
        external_world_change, use_candidate_root, save } = case;
    let external_mesh_change = external_change.is_some();
    let fixture = Fixture::with_layout(false, layout);
    let original_file = std::fs::read(&fixture.path).unwrap();
    let (mut app, mut before, unrelated) = app_with_real_root(&fixture, layout, false);
    let unrelated_gltf = unrelated.gltf().expect("对照夹具来自完整 GLB");
    if use_candidate_root {
        // 通过现有文档事务触发完整草稿根，不伪造候选或实例票据。
        let source_root = app.world().resource::<AssetPreviewState>().scene_root().unwrap();
        app.world_mut().resource_mut::<AnimationEditorState>()
            .queue_structure_edit(&fixture.path, |structure| structure.rename_node(0, "candidate-root"))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            app.update();
            let editor = app.world().resource::<AnimationEditorState>();
            let document = &editor.sessions[&fixture.path].document;
            let preview = app.world().resource::<AssetPreviewState>();
            if !Arc::ptr_eq(document, &before) && !editor.busy()
                && preview.scene_root().is_some_and(|root| root != source_root)
                && preview.displayed_model_document(document).is_some_and(|shown| shown.complete_root) {
                before = document.clone();
                break;
            }
            assert!(Instant::now() < deadline, "完整候选根未采用：{}", preview.status);
            std::thread::yield_now();
        }
    }
    let initial_cursor = app.world().resource::<AnimationEditorState>().sessions[&fixture.path].cursor;
    let gltf: Handle<Gltf> = app.world().resource::<AssetServer>().load("fixture.glb");
    if late_gltf_write != LateGltfChange::None {
        let id = if late_gltf_write == LateGltfChange::AfterFlushUnrelated { unrelated_gltf.id() } else { gltf.id() };
        assert_ne!(unrelated_gltf.id(), gltf.id(), "对照资产必须有独立句柄");
        app.insert_resource(LateGltfWrite { id, written: false, original: None, candidate: None, forced_candidate: None });
        if late_gltf_write == LateGltfChange::BeforeFlush {
            app.add_systems(PostUpdate, write_gltf_after_source_watch
                .before(bevy::asset::AssetEventSystems).before(super::super::adopt));
        } else {
            app.add_systems(PostUpdate, write_gltf_after_source_watch.after(bevy::asset::AssetEventSystems)
                .after(mesh_asset_versions::collect).before(super::super::adopt));
        }
    }
    let (mut node, primitive, source) = current_surface(&app, 0, 0);
    let (_, changed_primitive, changed_mesh) = current_surface(&app, 0, external_change.unwrap_or(0));
    let untouched = match layout {
        SceneLayout::Single => None,
        SceneLayout::OtherNode => Some((5, 0)),
        SceneLayout::TwoPrimitives => Some((0, 1)),
    }.map(|(node, index)| {
        let (_, entity, mesh) = current_surface(&app, node, index);
        assert_ne!(mesh.id(), source.id());
        (node, index, entity, positions(app.world(), &mesh))
    });
    let mut foreign = None;
    if spoof != 0 {
        // 外部实体可复制普通节点标记；实际 WorldInstance 不应把它当成自己的成员。
        let fake = if spoof == 1 {
            app.world_mut().spawn((EmbeddedNodeIndex(0), Transform::IDENTITY, Visibility::Inherited, ChildOf(node))).id()
        } else {
            let outside = app.world_mut().spawn(Transform::IDENTITY).id();
            app.world_mut().entity_mut(primitive).insert(ChildOf(outside));
            node
        };
        let fake_primitive = if spoof == 3 {
            // 复制所有可反射组件也不得转移实例身份；原件仍在另一父级下。
            let copy = app.world_mut().entity_mut(primitive).clone_and_spawn();
            app.world_mut().entity_mut(copy).insert(ChildOf(fake));
            copy
        } else {
            app.world_mut().spawn((Mesh3d(source.clone()), MeshMaterial3d::<StandardMaterial>::default(),
                EmbeddedPrimitive { index: 0, material: None, inverted: false },
                Transform::IDENTITY, Visibility::Inherited, ChildOf(fake))).id()
        };
        foreign = Some((fake_primitive, fake));
        if spoof == 1 { app.world_mut().entity_mut(fake_primitive).insert(bevy::camera::visibility::NoAutoAabb); }
        let root = app.world().resource::<AssetPreviewState>().scene_root().unwrap();
        {
            let mut preview = app.world_mut().resource_mut::<AssetPreviewState>();
            preview.model.as_mut().unwrap().scene_nodes.clear();
            preview.model.as_mut().unwrap().scene_mesh_count = 0;
            preview.bounds_scan = Some(feathrise_editor_animation_model::media::AssetPreviewBoundsScan::new(root));
            if let AssetPreviewContent::Model { phase, .. } = &mut preview.content { *phase = AssetPreviewPhase::Scanning; }
        }
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            app.update();
            let preview = app.world().resource::<AssetPreviewState>();
            if preview.model.as_ref().is_some_and(|model| model.scene_nodes.get(&0).is_some_and(|node| node.entity == fake)
                && model.scene_mesh_count == 1) && preview.bounds_scan.is_none() { break; }
            assert!(Instant::now() < deadline, "真实预算扫描未遇到混入节点");
            std::thread::yield_now();
        }
        node = fake;
    }
    let (author_positions, indices) = before.inspect_structure(|structure| structure.primitive_geometry(0, 0)).unwrap();
    assert_eq!(positions(app.world(), &source), author_positions.iter().map(|point| point.to_array()).collect::<Vec<_>>());
    let root = app.world().resource::<AssetPreviewState>().scene_root().unwrap();
    let generation = app.world().resource::<AssetPreviewState>().model.as_ref().unwrap().generation;
    let project = app.world().resource::<AnimationHost>().project_identity.clone().unwrap();
    let (started, wait_started) = std::sync::mpsc::sync_channel(1);
    let (resume, wait_resume) = std::sync::mpsc::sync_channel(1);
    let after = crate::ui::asset_preview::structure_edits::translated_candidate(&before);
    let owner = MeshGeometryTarget { tab: 1, entity: node, root, generation };
    app.world_mut().resource_mut::<AnimationEditorState>()
        .queue_prepared_mesh_edit(&fixture.path, &before, 0,
            feathrise_editor_animation_model::resources::MeshCommitKind::Geometry, owner, &project, after, move || {
            started.send(()).unwrap();
            wait_resume.recv().unwrap();
            Ok(())
        }).unwrap();
    wait_started.recv_timeout(Duration::from_secs(5)).expect("几何后台任务未启动");
    std::fs::write(&fixture.path, &original_file).unwrap();
    app.world().resource::<AssetServer>().reload("fixture.glb");
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        app.update();
        if app.world().resource::<AnimationEditorState>().sessions[&fixture.path].source_changed { break; }
        assert!(Instant::now() < deadline, "未收到真实 GLTF 重载通知");
        std::thread::yield_now();
    }
    assert!(!app.world().resource::<AssetPreviewState>().displayed_document.as_ref().unwrap().valid);
    let mut expected_source = positions(app.world(), &changed_mesh);
    if external_mesh_change {
        expected_source[0][0] += 5.0;
        app.world_mut().increment_change_tick();
        app.world_mut().resource_mut::<Assets<Mesh>>().get_mut(&changed_mesh).unwrap()
            .insert_attribute(Mesh::ATTRIBUTE_POSITION, expected_source.clone());
    }
    let mut restore_scene = None;
    if external_world_change != 0 {
        // 写入发生在恢复事务首次登记 WorldAsset 之前，随后必须看见真实 Modified。
        let scene = match &app.world().resource::<AssetPreviewState>().content {
            AssetPreviewContent::Model { handle, .. } => handle.clone(),
            _ => panic!("夹具必须使用真实 Scene0"),
        };
        let mut events = app.world().resource::<Messages<AssetEvent<WorldAsset>>>().get_cursor();
        {
            let mut assets = app.world_mut().resource_mut::<Assets<WorldAsset>>();
            let mut asset = assets.get_mut(&scene).expect("实际来源场景必须已加载");
            let source_node = EmbeddedSceneRestPose::from_asset(&asset).unwrap().source_node(0).unwrap();
            if matches!(external_world_change, 1 | 4) {
                if external_world_change == 4 {
                    restore_scene = Some((scene.clone(), *asset.world.get::<Transform>(source_node).unwrap()));
                }
                asset.world.get_mut::<Transform>(source_node).unwrap().translation.x += 3.0;
            } else if external_world_change == 2 {
                let primitive = asset.world.get::<Children>(source_node).unwrap()[..].iter().copied()
                    .find(|&entity| asset.world.get::<EmbeddedPrimitive>(entity).is_some()).unwrap();
                let mut marker = asset.world.get_mut::<EmbeddedPrimitive>(primitive).unwrap();
                marker.inverted = !marker.inverted;
            } else {
                // 用真实资产写入触发同句柄换树，内容必须与原始作者文档完全相同。
                let original = *asset.world.get::<Transform>(source_node).unwrap();
                *asset.world.get_mut::<Transform>(source_node).unwrap() = original;
            }
        }
        loop {
            app.update();
            if events.read(app.world().resource::<Messages<AssetEvent<WorldAsset>>>())
                .any(|event| matches!(event, AssetEvent::Modified { id } if *id == scene.id())) { break; }
            assert!(Instant::now() < deadline, "未收到真实 Scene0 原位修改事件");
            std::thread::yield_now();
        }
        if external_world_change == 3 {
            // 确实等到相同根的新节点，而不是只验证资产事件或沿用原节点。
            loop {
                app.update();
                let preview = app.world().resource::<AssetPreviewState>();
                assert_eq!(preview.scene_root(), Some(root), "同一实例换树不得替换模型根");
                if preview.model.as_ref().is_some_and(|model| model.scene_ready
                    && model.scene_nodes.get(&0).is_some_and(|current| current.entity != node))
                    && preview.bounds_scan.is_none() { break; }
                assert!(Instant::now() < deadline, "同一 Scene0 未完成真实换树：{}", preview.status);
                std::thread::yield_now();
            }
        }
    }
    if replaced_tab != 0 {
        app.world_mut().resource_mut::<AssetPreviewWorkspace>().expanded.as_mut().unwrap().id = 2;
        app.world_mut().resource_mut::<AssetPreviewState>().selected_tab = Some(2);
        if replaced_tab == 2 {
            let replacement = Session::new(AnimationDocument::load(&fixture.path).unwrap());
            app.world_mut().resource_mut::<AnimationEditorState>().sessions.insert(fixture.path.clone(), replacement);
        }
    }
    resume.send(()).unwrap();
    let mut gltf_events = app.world().resource::<Messages<AssetEvent<Gltf>>>().get_cursor();
    let late_id = app.world().get_resource::<LateGltfWrite>().map_or(gltf.id(), |write| write.id);
    let mut late_checked = false;
    let mut saw_late_event = false;
    let mut source_restored = false;
    let mut moved_to = None;
    loop {
        app.update();
        saw_late_event |= gltf_events.read(app.world().resource::<Messages<AssetEvent<Gltf>>>())
            .any(|event| matches!(event, AssetEvent::Modified { id } if *id == late_id));
        if late_gltf_write != LateGltfChange::None && !late_checked
            && app.world().resource::<LateGltfWrite>().written {
            let write = app.world().resource::<LateGltfWrite>();
            let (original, mesh) = write.original.as_ref().expect("必须记录实际来源网格");
            let original_restored = app.world().get::<Mesh3d>(*original).is_some_and(|actual| actual.0 == *mesh);
            let candidate = write.candidate.expect("必须记录已揭示候选");
            let candidate_hidden = [Some(candidate), write.forced_candidate].into_iter().flatten().all(|entity|
                app.world().get_entity(entity).is_err() || app.world().get::<Visibility>(entity) == Some(&Visibility::Hidden));
            let session = &app.world().resource::<AnimationEditorState>().sessions[&fixture.path];
            let pending = session.mesh_visual_revalidation.is_some() && !session.mesh_local_recovery;
            let receipt_invalid = app.world().resource::<AssetPreviewState>().displayed_document.as_ref()
                .is_some_and(|displayed| !displayed.valid);
            let cursor = (session.cursor, session.history.len());
            // flush 后的真实写入要到下一帧才能产生消息；保留第一帧实际显隐再等消息。
            while !saw_late_event {
                app.update();
                saw_late_event |= gltf_events.read(app.world().resource::<Messages<AssetEvent<Gltf>>>())
                    .any(|event| matches!(event, AssetEvent::Modified { id } if *id == late_id));
                assert!(Instant::now() < deadline, "真实 GLTF 写入未产生 Modified 事件");
                std::thread::yield_now();
            }
            assert!(pending && receipt_invalid, "未收口来源不能发布旧画面票据");
            assert!(original_restored, "来源收口前应恢复实际原图元 Mesh");
            assert!(candidate_hidden, "来源收口前已揭示候选及其强制可见组必须隐藏");
            assert_eq!(cursor, (initial_cursor + 1, initial_cursor + 1));
            late_checked = true;
            if late_gltf_write != LateGltfChange::AfterFlushUnrelated { return; }
        }
        if reparent && moved_to.is_none() && app.world().resource::<SurfaceProjection>().history.as_ref()
            .and_then(|history| history.recovery.as_ref()).is_some_and(|watch| watch.next_ancestor.is_none()) {
            let other = app.world_mut().spawn(Transform::IDENTITY).id();
            app.world_mut().entity_mut(node).insert(ChildOf(other));
            moved_to = Some(other);
            continue;
        }
        if let Some(other) = moved_to
            && app.world().resource::<AnimationEditorState>().mesh_geometry_transition.is_none() {
            let session = &app.world().resource::<AnimationEditorState>().sessions[&fixture.path];
            assert!(session.mesh_visual_revalidation.is_some() && !session.mesh_local_recovery,
                "节点重挂后旧来源不能认领新父链");
            assert_eq!(app.world().get::<ChildOf>(node).map(ChildOf::parent), Some(other));
            assert_eq!((session.cursor, session.history.len()), (initial_cursor + 1, initial_cursor + 1));
            return;
        }
        let editor = app.world().resource::<AnimationEditorState>();
        let session = &editor.sessions[&fixture.path];
        if spoof != 0 {
            assert!(!session.mesh_local_recovery, "非 WorldInstance 成员不得被恢复为作者几何");
            let (fake_primitive, expected_parent) = foreign.unwrap();
            assert_eq!(app.world().get::<ChildOf>(fake_primitive).map(ChildOf::parent), Some(expected_parent),
                "未证明归属的图元不能被包装或换父");
            assert_eq!(app.world().get::<Mesh3d>(fake_primitive).unwrap().0, source);
            if app.world().resource::<AssetPreviewState>().status.contains("不属于当前 GLB 实例") {
                assert_eq!((session.cursor, session.history.len()), (initial_cursor + 1, initial_cursor + 1));
                assert_eq!(app.world().get::<Mesh3d>(primitive).unwrap().0, source);
                return;
            }
        }
        let world_conflict = match external_world_change {
            1 | 4 => Some("实际来源节点与作者基线不同"),
            2 => Some("实际来源图元与作者基线不同"),
            _ => None,
        };
        if let Some(world_conflict) = world_conflict
            && !source_restored
            && app.world().resource::<AssetPreviewState>().status.contains(world_conflict) {
            assert!(session.mesh_visual_revalidation.is_some() && !session.mesh_local_recovery);
            assert_eq!((session.cursor, session.history.len()), (initial_cursor + 1, initial_cursor + 1));
            let (_, _, current) = current_surface(&app, 0, 0);
            assert_eq!(positions(app.world(), &current), author_positions.iter().map(|point| point.to_array()).collect::<Vec<_>>());
            assert_eq!(std::fs::read(&fixture.path).unwrap(), original_file);
            if let Some((scene, original)) = restore_scene.take() {
                loop {
                    app.update();
                    let surface = app.world().resource::<SurfaceProjection>();
                    if surface.quiescent() { break; }
                    assert!(Instant::now() < deadline, "失败候选没有完成回收");
                    std::thread::yield_now();
                }
                // 无关 GLTF 的真实事件不能解锁来源失败；只允许目标 Scene0 新代次重试。
                let mut other_events = app.world().resource::<Messages<AssetEvent<Gltf>>>().get_cursor();
                {
                    let mut assets = app.world_mut().resource_mut::<Assets<Gltf>>();
                    let mut other = assets.get_mut(unrelated_gltf).expect("无关 GLTF 应仍驻留");
                    other.default_scene = if other.default_scene.is_some() { None } else { other.scenes.first().cloned() };
                }
                loop {
                    app.update();
                    if other_events.read(app.world().resource::<Messages<AssetEvent<Gltf>>>())
                        .any(|event| matches!(event, AssetEvent::Modified { id } if *id == unrelated_gltf.id())) { break; }
                    assert!(Instant::now() < deadline, "未收到无关 GLTF 的真实修改事件");
                    std::thread::yield_now();
                }
                for _ in 0..3 {
                    app.update();
                    let surface = app.world().resource::<SurfaceProjection>();
                    assert!(surface.quiescent() && surface.failed_document.is_some(),
                        "无关 GLTF 更新不能解除目标来源的失败票据或启动新候选");
                }
                let mut events = app.world().resource::<Messages<AssetEvent<WorldAsset>>>().get_cursor();
                {
                    let mut assets = app.world_mut().resource_mut::<Assets<WorldAsset>>();
                    let mut asset = assets.get_mut(&scene).expect("实际来源场景必须仍驻留");
                    let source_node = EmbeddedSceneRestPose::from_asset(&asset).unwrap().source_node(0).unwrap();
                    *asset.world.get_mut::<Transform>(source_node).unwrap() = original;
                }
                loop {
                    app.update();
                    if events.read(app.world().resource::<Messages<AssetEvent<WorldAsset>>>())
                        .any(|event| matches!(event, AssetEvent::Modified { id } if *id == scene.id())) { break; }
                    assert!(Instant::now() < deadline, "未收到目标 Scene0 的真实恢复事件");
                    std::thread::yield_now();
                }
                source_restored = true;
                continue;
            }
            return;
        }
        if replaced_tab != 0 && !editor.busy() {
            assert!(!session.mesh_local_recovery && editor.mesh_geometry_transition.is_none(),
                "同路径的新标签不能认领旧标签的恢复票据");
            if replaced_tab == 1 {
                assert_eq!(session.cursor, initial_cursor + 1, "切标签不能丢弃已确认的旧会话编辑");
                assert!(session.mesh_visual_revalidation.is_some());
            } else {
                assert_eq!(session.cursor, 0, "旧任务不能写入同路径的新会话");
                assert!(session.mesh_visual_revalidation.is_none());
            }
            assert_eq!(app.world().get::<Mesh3d>(primitive).unwrap().0, source);
            return;
        }
        if external_mesh_change && session.mesh_visual_conflict { break; }
        if !external_mesh_change && matches!(late_gltf_write, LateGltfChange::None | LateGltfChange::AfterFlushUnrelated)
            && !reparent && replaced_tab == 0 && spoof == 0 && (world_conflict.is_none() || source_restored)
            && session.mesh_local_recovery && !editor.busy() { break; }
        assert!(Instant::now() < deadline, "同字节重载未完成真实来源重验：{} / {}\n{}",
            editor.status, app.world().resource::<AssetPreviewState>().status, revalidation_diagnostic(&app, &fixture.path));
        std::thread::yield_now();
    }
    let editor = app.world().resource::<AnimationEditorState>();
    let session = &editor.sessions[&fixture.path];
    assert_eq!((session.cursor, session.history.len()), (initial_cursor + 1, initial_cursor + 1));
    assert_eq!(std::fs::read(&fixture.path).unwrap(), original_file);
    assert_eq!(indices.len(), 6);
    if external_mesh_change {
        assert!(!session.mesh_local_recovery);
        assert_eq!(app.world().get::<Mesh3d>(primitive).unwrap().0, source);
        assert_eq!(app.world().get::<Mesh3d>(changed_primitive).unwrap().0, changed_mesh);
        assert_eq!(positions(app.world(), &changed_mesh), expected_source, "真实外部网格不得被草稿覆盖");
    } else {
        assert!(!session.mesh_visual_conflict && session.mesh_visual_revalidation.is_none());
        let preview = app.world().resource::<AssetPreviewState>();
        let displayed = preview.modeling_base_document(&session.document).expect("局部网格应有已比较的画面票据");
        assert!(!displayed.complete_root, "局部比较不能冒充完整根证明");
        assert_eq!(preview.scene_root(), Some(root), "重验不得替换真实实例根");
        if external_world_change == 4 {
            assert_ne!(displayed.generation, generation, "同根来源恢复应认领换树后的预览代次");
        }
        let current_primitive = if matches!(external_world_change, 3 | 4) {
            let (current_node, current_primitive, _) = current_surface(&app, 0, 0);
            assert_ne!(current_node, node, "必须通过实际实例映射认领换代后的节点");
            current_primitive
        } else { primitive };
        let updated = &app.world().get::<Mesh3d>(current_primitive).unwrap().0;
        let expected = author_positions.iter().map(|point| *point + Vec3::Y).collect::<Vec<_>>();
        assert_eq!(positions(app.world(), updated), expected.iter().map(|point| point.to_array()).collect::<Vec<_>>());
        if let Some((_, _, original, values)) = &untouched {
            assert_eq!(positions(app.world(), &app.world().get::<Mesh3d>(*original).unwrap().0), *values);
        }
        if save {
            // 同一文件的重验必须实际解除保存等待，并把这一笔写回真实工程。
            app.world_mut().resource_mut::<AnimationEditorState>().pending =
                Some(feathrise_editor_animation_model::resources::PendingAction::Save);
            loop {
                app.update();
                let editor = app.world().resource::<AnimationEditorState>();
                if !editor.busy() {
                    assert!(!editor.sessions[&fixture.path].dirty(), "保存未完成：{}", editor.status);
                    break;
                }
                assert!(Instant::now() < deadline, "保存等待超时：{}", editor.status);
                std::thread::yield_now();
            }
            let reopened = AnimationDocument::load(&fixture.path).unwrap();
            assert_eq!(reopened.inspect_structure(|s| s.primitive_geometry(0, 0)).unwrap().0, expected);
            if let Some((node, index, _, values)) = untouched {
                let (points, _) = reopened.inspect_structure(|s| s.primitive_geometry(node, index)).unwrap();
                assert_eq!(points.iter().map(|p| p.to_array()).collect::<Vec<_>>(), values);
            }
        }
    }
}

#[test]
fn same_byte_reload_revalidates_real_single_primitive_without_replacing_root() {
    real_same_byte_reload(Reload { save: true, ..default() });
}

#[test]
fn same_byte_reload_recovers_when_another_node_has_a_mesh() {
    real_same_byte_reload(Reload { layout: SceneLayout::OtherNode, save: true, ..default() });
}

#[test]
fn same_byte_reload_confirms_every_primitive_before_saving() {
    real_same_byte_reload(Reload { layout: SceneLayout::TwoPrimitives, save: true, ..default() });
}

#[test]
fn same_byte_reload_rejects_change_to_second_primitive() {
    real_same_byte_reload(Reload { layout: SceneLayout::TwoPrimitives, external_change: Some(1), ..default() });
}

#[test]
fn same_byte_reload_cannot_cover_real_external_mesh_change() {
    real_same_byte_reload(Reload { external_change: Some(0), ..default() });
}

#[test]
fn same_byte_reload_does_not_publish_after_same_frame_gltf_write() {
    real_same_byte_reload(Reload { late_gltf_write: LateGltfChange::BeforeFlush, ..default() });
}

#[test]
fn same_byte_reload_restores_original_when_target_gltf_changes_after_flush() {
    real_same_byte_reload(Reload { late_gltf_write: LateGltfChange::AfterFlushTarget, ..default() });
}

#[test]
fn same_byte_reload_recovers_after_unrelated_gltf_changes_after_flush() {
    real_same_byte_reload(Reload { late_gltf_write: LateGltfChange::AfterFlushUnrelated, ..default() });
}

#[test]
fn same_byte_reload_rejects_reparented_real_source_ancestor() {
    real_same_byte_reload(Reload { reparent: true, ..default() });
}

#[test]
fn same_byte_reload_keeps_old_draft_but_rejects_new_tab_and_session() {
    real_same_byte_reload(Reload { replaced_tab: 1, ..default() });
    real_same_byte_reload(Reload { replaced_tab: 2, ..default() });
}

#[test]
fn same_byte_reload_rejects_fake_node_outside_real_world_instance() {
    real_same_byte_reload(Reload { spoof: 1, ..default() });
}

#[test]
fn same_byte_reload_rejects_fake_primitive_outside_real_world_instance() {
    real_same_byte_reload(Reload { spoof: 2, ..default() });
}

#[test]
fn same_byte_reload_rejects_a_clone_of_the_original_primitive() {
    real_same_byte_reload(Reload { spoof: 3, ..default() });
}

#[test]
fn same_scene_instances_do_not_share_recovery_ownership() {
    let fixture = Fixture::new(false);
    let (mut app, _, _) = app_with_real_root(&fixture, SceneLayout::Single, false);
    let root = app.world().resource::<AssetPreviewState>().scene_root().unwrap();
    let scene = app.world().get::<WorldAssetRoot>(root).unwrap().0.clone();
    let other = app.world_mut().spawn(WorldAssetRoot(scene.clone())).id();
    let deadline = Instant::now() + Duration::from_secs(10);
    let second = loop {
        app.update();
        if let Some(instance) = app.world().get::<WorldInstance>(other)
            && app.world().resource::<WorldInstanceSpawner>().instance_is_ready(**instance) { break **instance; }
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    };
    let world = app.world();
    let asset = world.resource::<Assets<WorldAsset>>().get(&scene).unwrap();
    let first = **world.get::<WorldInstance>(root).unwrap();
    let identity = SceneInstance::current(world, asset, first, root).unwrap();
    let other_identity = SceneInstance::current(world, asset, second, other).unwrap();
    let (node, _, _) = current_surface(&app, 0, 0);
    let other_node = world.resource::<WorldInstanceSpawner>().iter_instance_entities(second)
        .find(|&entity| world.get::<EmbeddedNodeIndex>(entity).is_some_and(|index| index.0 == 0)).unwrap();
    assert_eq!(identity.source(world, node), authored_scene_node(asset, 0));
    assert_eq!(other_identity.source(world, other_node), authored_scene_node(asset, 0));
    assert!(identity.source(world, other_node).is_none());
    assert!(SceneInstance::current(world, asset, first, other).is_none());
}

#[test]
fn same_byte_reload_rejects_real_scene_change_before_first_watch() {
    real_same_byte_reload(Reload { external_world_change: 1, ..default() });
}

#[test]
fn same_byte_reload_rejects_real_primitive_metadata_change_before_first_watch() {
    real_same_byte_reload(Reload { external_world_change: 2, ..default() });
}

#[test]
fn same_byte_reload_revalidates_a_previously_adopted_candidate_root() {
    real_same_byte_reload(Reload { use_candidate_root: true, ..default() });
}

#[test]
fn same_byte_candidate_scene_rebuild_revalidates_replaced_real_node() {
    real_same_byte_reload(Reload { external_world_change: 3, use_candidate_root: true, ..default() });
}

#[test]
fn changed_candidate_scene_rebuild_cannot_cover_source_node() {
    real_same_byte_reload(Reload { external_world_change: 1, use_candidate_root: true, ..default() });
}

#[test]
fn changed_candidate_scene_rebuild_cannot_cover_source_primitive() {
    real_same_byte_reload(Reload { external_world_change: 2, use_candidate_root: true, ..default() });
}

#[test]
fn same_byte_reload_retries_failed_scene_after_its_real_version_changes() {
    real_same_byte_reload(Reload { external_world_change: 4, use_candidate_root: true, ..default() });
}

#[test]
fn focus_all_uses_current_geometry_after_translation_shrink_and_undo() {
    use bevy::ecs::system::RunSystemOnce;
    use crate::viewport::{context::Views, components::ViewportHost};
    use feathrise_editor_animation_model::resources::PendingAction;

    // 用实际挂载的图元算真实世界范围，避免拿正在检查的节点缓存当作期望值。
    fn verify(app: &mut App, layout: SceneLayout) {
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        let mut include = |node, index| {
            let (_, primitive, handle) = current_surface(app, node, index);
            let transform = *app.world().get::<GlobalTransform>(primitive).unwrap();
            for position in positions(app.world(), &handle) {
                let point = transform.transform_point(Vec3::from_array(position));
                min = min.min(point);
                max = max.max(point);
            }
        };
        include(0, 0);
        match layout {
            SceneLayout::OtherNode => include(5, 0),
            SceneLayout::TwoPrimitives => include(0, 1),
            SceneLayout::Single => {}
        }
        app.world_mut().run_system_once(|mut views: Views| views.focus(ViewportHost::Asset, false)).unwrap();
        let view = app.world().resource::<AssetPreviewNavigation>().view;
        let cache = app.world().resource::<AssetPreviewState>().model_bounds.unwrap();
        assert!(view.center.abs_diff_eq((min + max) * 0.5, 0.0001)
            && view.scene_half_extents.abs_diff_eq((max - min) * 0.5, 0.0001),
            "实际图元 {min:?}..{max:?}，取景缓存 {:?}..{:?}，取景中心 {:?}，半宽 {:?}",
            cache.minimum, cache.maximum, view.center, view.scene_half_extents);
    }

    for (layout, shrink) in [(SceneLayout::Single, false), (SceneLayout::Single, true),
        (SceneLayout::OtherNode, false), (SceneLayout::TwoPrimitives, false)] {
        let fixture = Fixture::with_layout(false, layout);
        let (mut app, before, _unrelated) = app_with_real_root(&fixture, layout, false);
        verify(&mut app, layout);
        let (node, _, _) = current_surface(&app, 0, 0);
        let preview = app.world().resource::<AssetPreviewState>();
        let root = preview.scene_root().unwrap();
        let generation = preview.model.as_ref().unwrap().generation;
        let project = app.world().resource::<AnimationHost>().project_identity.clone().unwrap();
        let owner = MeshGeometryTarget { tab: 1, entity: node, root, generation };
        let (scale, offset) = if shrink { (Vec3::splat(0.5), Vec3::ZERO) } else { (Vec3::ONE, Vec3::Y) };
        let after = crate::ui::asset_preview::structure_edits::transformed_candidate(&before, scale, offset);
        app.world_mut().resource_mut::<AnimationEditorState>()
            .queue_prepared_mesh_edit(&fixture.path, &before, 0,
                feathrise_editor_animation_model::resources::MeshCommitKind::Geometry, owner, &project, after, || Ok(())).unwrap();
        for cursor in [1, 0] {
            if cursor == 0 { app.world_mut().resource_mut::<AnimationEditorState>().pending = Some(PendingAction::Undo); }
            let deadline = Instant::now() + Duration::from_secs(20);
            loop {
                app.update();
                let editor = app.world().resource::<AnimationEditorState>();
                let session = &editor.sessions[&fixture.path];
                let preview = app.world().resource::<AssetPreviewState>();
                assert_eq!(preview.scene_root(), Some(root));
                if session.cursor == cursor && !editor.busy() && editor.mesh_geometry_transition.is_none()
                    && preview.modeling_base_document(&session.document).is_some_and(|displayed| !displayed.complete_root)
                    && preview.model.as_ref().unwrap().bounds_refresh.is_none() { break; }
                assert!(Instant::now() < deadline, "等待范围采用超时 {}", revalidation_diagnostic(&app, &fixture.path));
                std::thread::yield_now();
            }
            verify(&mut app, layout);
        }
    }
}
