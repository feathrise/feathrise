//! 权重预览切源时真实 ECS 回滚、预算与迟到接管回归；待接入统一退休流程。

#[path = "preview_selective_retirement_tests.rs"]
mod selective_tests;

#[path = "preview_surface_index_tests.rs"]
mod surface_index_tests;

#[path = "preview_measurement_tests.rs"]
mod measurement_tests;

use super::*;
use bevy::{ecs::system::RunSystemOnce, tasks::AsyncComputeTaskPool};
use feathrise_editor_animation_model::{
    media::{AssetPreviewModelSession, DisplayedModelDocument, ExpandedAssetPreview},
    resources::Session as AnimationSession,
    types::{EmbeddedNodeIndex, EmbeddedPrimitive},
};
use feathrise_editor_core::{PresetWorkspaceTab, PresetWorkspaceState};
use feathrise_editor_animation_model::media::{AssetPreviewState, AssetPreviewWorkspace, AssetPreviewContent, AssetPreviewPhase};
use feathrise_editor_documents_model::session::DocumentState;
use feathrise_editor_scene_model::sidebars::SceneEditorSidebarState;
use super::super::resources::Session;

fn preview_test_world() -> (World, Session) {
    AsyncComputeTaskPool::get_or_init(Default::default);
    let (mut world, session, _, _, _, _) = super::super::posed::tests::large_capture();
    let key = session.key.clone();
    let root = session.owner.root;
    let source = session.source.clone();
    let gltf = session.gltf.clone();
    let path = key.root.join(&key.path);
    let mut model = AnimationSession::new((*source).clone());
    model.document = source.clone();
    let mut animation = AnimationEditorState { active: Some(path.clone()),
        model_generation: Some((path.clone(), 1)), ..default() };
    animation.sessions.insert(path, model);
    let mut preview = AssetPreviewState { selected_path: Some(key.path.clone()), render_visible: true,
        content: AssetPreviewContent::Model { handle: default(), root, phase: AssetPreviewPhase::Ready },
        model: Some(AssetPreviewModelSession::new(1, gltf.clone())),
        displayed_document: Some(DisplayedModelDocument { document: source, root, generation: 1, gltf,
            scene: default(), valid: true, complete_root: true }), ..default() };
    preview.model.as_mut().unwrap().scene_ready = true;
    let media = AssetPreviewWorkspace { expanded: Some(ExpandedAssetPreview { id: key.tab, path: key.path.clone(),
        return_tab: PresetWorkspaceTab::Scene, view: default(), image: default(),
        framed: false, target: default(), audio_position: 0.0 }), central_active: true, ..default() };
    let mut workspace = PresetWorkspaceState::default();
    workspace.active_tab = PresetWorkspaceTab::AssetPreview;
    let mut documents = DocumentState::default();
    documents.set_asset_root_for_tests(key.root.clone());
    world.insert_resource(preview);
    world.insert_resource(media);
    world.insert_resource(workspace);
    world.insert_resource(documents);
    world.insert_resource(animation);
    world.insert_resource(SceneEditorSidebarState::default());
    world.insert_resource(WeightEditor::default());
    (world, session)
}

#[test]
fn preview_restores_large_retired_source_in_batches_before_readopting_the_same_root() {
    let (mut world, session) = preview_test_world();
    let key = session.key.clone();
    let root = session.owner.root;

    let meshes = Assets::<Mesh>::default();
    let original = meshes.reserve_handle();
    let edited = meshes.reserve_handle();
    let materials = Assets::<StandardMaterial>::default();
    let original_material = materials.reserve_handle();
    let heat = materials.reserve_handle();
    let mut draw = WeightPreview { key: Some(key.clone()), roots: [Some(root), None, None],
        applied: Some((1, true, false)), scan_epoch: 7, ..default() };
    let node = world.spawn((EmbeddedNodeIndex(0), ChildOf(root))).id();
    let mut entities = Vec::new();
    for surface in 0..513 {
        let entity = world.spawn((Mesh3d(original.clone()), MeshMaterial3d(original_material.clone()),
            EmbeddedPrimitive { index: surface, material: None, inverted: false }, ChildOf(node))).id();
        entities.push(entity);
        let before = Part { entity, root, parent: Some(node), lease: 0, surface, original_mesh: original.clone(),
            original_material: Some(original_material.clone()), current_mesh: original.clone(),
            source_mesh_tick: world.entity(entity).get_ref::<Mesh3d>().unwrap().last_changed(),
            source_material_tick: world.entity(entity).get_ref::<MeshMaterial3d<StandardMaterial>>().map(|value| value.last_changed()),
            current_material: Some(original_material.clone()) };
        let mut after = before.clone();
        after.current_mesh = edited.clone();
        after.current_material = Some(heat.clone());
        world.increment_change_tick();
        assert!(apply_part(&mut world, &before, &after));
        world.increment_change_tick();
        draw.parts.push(after, NODES_PER_FRAME);
        draw.pose_parts.entry(root).or_default().push((entity, Geometry::Skin(surface)));
    }
    world.insert_resource(draw);
    let count_restored = |world: &World| entities.iter().filter(|&&entity|
        world.get::<Mesh3d>(entity).is_some_and(|mesh| mesh.0 == original)).count();

    // 真实预览系统收到关闭，旧组件回滚不能在这一帧遍历全部 513 个图元。
    world.run_system_once(update).unwrap();
    let mut restored = count_restored(&world);
    assert!(restored <= NODES_PER_FRAME, "一次关闭超出每帧退休预算");
    assert!(world.resource::<WeightPreview>().pose_parts(&key, root).is_none());
    assert_ne!(world.resource::<WeightPreview>().scan_epoch, 7, "旧姿态票据必须立即失效");

    let waiting: Vec<_> = entities.iter().copied().filter(|&entity|
        world.get::<Mesh3d>(entity).is_some_and(|mesh| mesh.0 == edited)).take(3).collect();
    assert_eq!(waiting.len(), 3);
    let other_root = world.spawn_empty().id();
    world.increment_change_tick();
    // 同一句柄被外部重新认领、实体被重挂，以及实体销毁，都不能被迟到恢复覆盖。
    world.entity_mut(waiting[0]).insert((Mesh3d(edited.clone()), MeshMaterial3d(heat.clone())));
    world.entity_mut(waiting[1]).insert(ChildOf(other_root));
    world.despawn(waiting[2]);
    world.resource_mut::<WeightEditor>().session = Some(session); // 实际重新打开同一来源。

    for _ in 0..20 {
        world.run_system_once(update).unwrap();
        let next = count_restored(&world);
        assert!(next - restored <= NODES_PER_FRAME, "每帧只能恢复固定预算的旧图元");
        restored = next;
        if world.resource::<WeightPreview>().key.as_ref() == Some(&key) { break; }
        assert!(world.resource::<WeightPreview>().pose_parts(&key, root).is_none(),
            "旧租约未收完时不能发布新姿态凭据");
    }
    assert_eq!(world.resource::<WeightPreview>().key.as_ref(), Some(&key), "新来源应在旧租约完成后自动认领");
    assert_eq!(restored, 510);
    for &entity in &waiting[..2] {
        assert_eq!(world.get::<Mesh3d>(entity).unwrap().0, edited, "不能覆盖被新所有者认领的句柄");
        assert_eq!(world.get::<MeshMaterial3d<StandardMaterial>>(entity).unwrap().0, heat);
    }
    assert!(world.get_entity(waiting[2]).is_err());
}

#[test]
fn new_session_adopts_the_reserved_baseline_table_before_preview_update() {
    let (mut world, session) = preview_test_world();
    let key = session.key.clone();
    let mut baselines = std::collections::HashMap::new();
    baselines.try_reserve(513).unwrap();
    let capacity = baselines.capacity();
    let mut draw = WeightPreview::default();
    draw.replace_baselines(baselines, &key, 0, None);
    world.insert_resource(draw);
    world.resource_mut::<WeightEditor>().session = Some(session);
    world.run_system_once(update).unwrap();
    let draw = world.resource::<WeightPreview>();
    assert_eq!(draw.baseline_key.as_ref(), Some(&key));
    assert_eq!(draw.baseline.capacity(), capacity, "首次预览更新不能丢掉后台预留容量");
}

#[test]
fn synchronous_observer_cannot_claim_another_part_during_preview_batch() {
    use bevy::ecs::world::CommandQueue;

    for (shared_watch, claimed_first) in [(false, true), (false, false), (true, true), (true, false)] {
        let mut app = App::new();
        app.init_resource::<feathrise_editor_core::retirement::AuthoringRetirement>();
        app.add_plugins(feathrise_editor_mesh_projection::MeshProjectionPlugin);
        let world = app.world_mut();
        let root = world.spawn_empty().id();
        let meshes = Assets::<Mesh>::default();
        let original = meshes.reserve_handle();
        let edited = meshes.reserve_handle();
        let materials = Assets::<StandardMaterial>::default();
        let original_material = materials.reserve_handle();
        let heat = materials.reserve_handle();
        let spawn = |world: &mut World| world.spawn((Mesh3d(original.clone()),
            MeshMaterial3d(original_material.clone()), ChildOf(root))).id();
        let target = spawn(world);
        let trigger = spawn(world);
        let ticket = shared_watch.then(|| begin_weight_hierarchy_watch(world).unwrap());
        if let Some(ticket) = ticket {
            let mut watch = world.resource_mut::<HierarchyWatch>();
            assert!(watch.watch_weight_ancestor(ticket, root));
            for entity in [target, trigger] {
                assert!(watch.watch_weight_ancestor(ticket, entity));
                assert!(watch.watch_weight_primitive(ticket, entity));
            }
        }
        let part = |world: &World, entity| Part { entity, root, parent: Some(root), lease: 1, surface: 0,
            original_mesh: original.clone(), original_material: Some(original_material.clone()),
            source_mesh_tick: world.entity(entity).get_ref::<Mesh3d>().unwrap().last_changed(),
            source_material_tick: world.entity(entity).get_ref::<MeshMaterial3d<StandardMaterial>>().map(|value| value.last_changed()),
            current_mesh: original.clone(), current_material: Some(original_material.clone()) };
        let prepare = |before: Part| {
            let mut after = before.clone();
            after.current_mesh = edited.clone();
            after.current_material = Some(heat.clone());
            (before, after)
        };
        let target_part = prepare(part(world, target));
        let trigger_part = prepare(part(world, trigger));

        // 此观察器只监听第二个实体；它直接重写另一个实体的相同句柄，不产生新的生命周期事件。
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = hits.clone();
        world.entity_mut(trigger).observe(move |_: On<Insert<Mesh3d>>,
            mut query: Query<(&mut Mesh3d, &mut MeshMaterial3d<StandardMaterial>)>| {
            let (mut mesh, mut material) = query.get_mut(target).unwrap();
            let same_mesh = mesh.0.clone();
            let same_material = material.0.clone();
            mesh.0 = same_mesh;
            material.0 = same_material;
            observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        });
        world.flush();

        let order = if claimed_first {
            vec![target_part.clone(), trigger_part]
        } else {
            vec![trigger_part, target_part.clone()]
        };
        // 真实应用总有预览资源；不能依赖资源缺失时授予写入权限。
        world.insert_resource(WeightPreview { lease_revision: 1, applied: Some((1, true, false)),
            hierarchy: ticket, ..default() });
        let mut queue = CommandQueue::default();
        let mut commands = Commands::new(&mut queue, world);
        queue_apply_batch(&mut commands, order, (1, true, false));
        queue.apply(world);
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);

        if claimed_first {
            // 先被本批改写，随后遭第三方同句柄接管；迟到恢复不得覆盖对方。
            restore_part(world, target_part.1);
            assert_eq!(world.get::<Mesh3d>(target).unwrap().0, edited);
            assert_eq!(world.get::<MeshMaterial3d<StandardMaterial>>(target).unwrap().0, heat);
        } else {
            // 先被第三方改写，随后到本批处理；不能把相同的句柄当成未变更。
            assert_eq!(world.get::<Mesh3d>(target).unwrap().0, original);
            assert_eq!(world.get::<MeshMaterial3d<StandardMaterial>>(target).unwrap().0, original_material);
        }
        if let Some(ticket) = ticket { assert!(end_weight_hierarchy_watch(world, ticket)); }
    }
}

#[test]
fn reparenting_a_watched_ancestor_cannot_restore_a_foreign_preview_part() {
    use bevy::ecs::world::CommandQueue;

    AsyncComputeTaskPool::get_or_init(Default::default);
    let mut app = App::new();
    app.init_resource::<feathrise_editor_core::retirement::AuthoringRetirement>();
    app.add_plugins(feathrise_editor_mesh_projection::MeshProjectionPlugin);
    let world = app.world_mut();
    let root = world.spawn_empty().id();
    let other = world.spawn_empty().id();
    let node = world.spawn(ChildOf(root)).id();
    let meshes = Assets::<Mesh>::default();
    let original = meshes.reserve_handle();
    let edited = meshes.reserve_handle();
    let materials = Assets::<StandardMaterial>::default();
    let source_material = materials.reserve_handle();
    let heat = materials.reserve_handle();
    let entity = world.spawn((ChildOf(node), Mesh3d(original.clone()), MeshMaterial3d(source_material.clone()))).id();
    let ticket = begin_weight_hierarchy_watch(world).unwrap();
    {
        let mut watch = world.resource_mut::<HierarchyWatch>();
        for entity in [root, node, entity] { assert!(watch.watch_weight_ancestor(ticket, entity)); }
        assert!(watch.watch_weight_primitive(ticket, entity));
    }
    let before = Part { entity, root, parent: Some(node), lease: 7, surface: 0,
        original_mesh: original.clone(), original_material: Some(source_material.clone()),
        source_mesh_tick: world.entity(entity).get_ref::<Mesh3d>().unwrap().last_changed(),
        source_material_tick: world.entity(entity).get_ref::<MeshMaterial3d<StandardMaterial>>().map(|value| value.last_changed()),
        current_mesh: original, current_material: Some(source_material) };
    let mut after = before.clone();
    after.current_mesh = edited.clone();
    after.current_material = Some(heat.clone());
    world.increment_change_tick();
    assert!(apply_part(world, &before, &after));
    world.entity_mut(node).insert(ChildOf(other));
    assert!(!world.resource::<HierarchyWatch>().weight_current(ticket));

    let mut draw = WeightPreview { hierarchy: Some(ticket), parts: vec![after].into(), ..default() };
    let mut queue = CommandQueue::default();
    draw.restore(&mut Commands::new(&mut queue, world), None);
    world.insert_resource(draw);
    queue.apply(world);
    assert_eq!(world.get::<Mesh3d>(entity).unwrap().0, edited);
    assert_eq!(world.get::<MeshMaterial3d<StandardMaterial>>(entity).unwrap().0, heat);
    assert!(world.get::<PreviewLease>(entity).is_none());
    let next = begin_weight_hierarchy_watch(world).expect("旧根退休后应归还共用订阅槽");
    assert!(end_weight_hierarchy_watch(world, next));
}
