//! 文件预览真实加载与画面回执测试，使用公共候选夹具驱动文件适配器。

use super::super::*;
use crate::ui::mesh_projection::mesh_asset_versions::MeshAssetVersions;
use serde_json::json;
use std::time::{Duration, Instant};

#[test]
fn candidate_rejects_unfrozen_external_buffer_or_image() {
    for extra in [json!({"buffers": [{"uri": "geometry.bin", "byteLength": 4}]}),
                  json!({"images": [{"uri": "texture.png"}]})] {
        let mut value = json!({"asset": {"version": "2.0"}});
        value.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        let error = draft_projection::check_self_contained(test_glb::glb(value)).err().expect("未冻结的外链必须被拒绝");
        assert!(error.contains("外链资源"), "{error}");
    }
}

#[test]
fn missing_scene0_reports_failure_without_requesting_a_second_load() {
    use crate::ui::asset_preview::{loading, types::*};
    let (mut app, _, _) = test_glb::loaded();
    let asset = MeshCandidateAsset::register(app.world().resource::<EmbeddedAssetRegistry>(),
        app.world().resource::<AssetServer>(), test_glb::glb(json!({"asset":{"version":"2.0"}})));
    let root = app.world_mut().spawn((AssetPreviewModelRoot, Visibility::Hidden)).id();
    app.insert_resource(AssetPreviewState {
        content: AssetPreviewContent::Model { handle: default(), root, phase: AssetPreviewPhase::Loading },
        model: Some(AssetPreviewModelSession::new(1, asset.gltf().unwrap().clone())), ..default()
    }).add_systems(Update, loading::poll_asset_preview_loading);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        app.update();
        let preview = app.world().resource::<AssetPreviewState>();
        if matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Failed, .. }) {
            assert!(preview.status.contains("没有 Scene0"), "{}", preview.status);
            assert!(app.world().get::<bevy::world_serialization::WorldAssetRoot>(root).is_none());
            assert!(asset.scene(app.world()).unwrap_err().contains("没有 Scene0"));
            break;
        }
        assert!(Instant::now() < deadline, "无 Scene0 的真实 GLTF 未报告失败");
        std::thread::yield_now();
    }
    drop(asset.retire(app.world().resource::<EmbeddedAssetRegistry>()));
}

#[derive(Resource)]
struct PendingMeshWrite { source: Handle<Mesh>, other: Handle<Mesh>, mode: u8 }

fn write_between_prepare_and_flush(mut meshes: ResMut<Assets<Mesh>>, pending: Res<PendingMeshWrite>) {
    let handle = match pending.mode { 1 => &pending.other, 2 => &pending.source, _ => return };
    let mut mesh = meshes.get_mut(handle).unwrap();
    let count = mesh.count_vertices();
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[7.0, 0.0, 0.0]; count]);
}

#[test]
fn real_flush_during_missing_proof_keeps_unrelated_changes_and_rejects_source_change() {
    let (mut app, asset, loaded) = test_glb::loaded();
    let original = app.world().resource::<Assets<Mesh>>().get(&loaded).unwrap().clone();
    let source_mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(original.clone());
    let other = app.world_mut().resource_mut::<Assets<Mesh>>().add(original);
    let world = app.world_mut();
    let root = world.spawn((Transform::IDENTITY, Visibility::Inherited)).id();
    let node = world.spawn((Transform::IDENTITY, Visibility::Inherited, ChildOf(root))).id();
    let source = world.spawn((Mesh3d(source_mesh.clone()), MeshMaterial3d::<StandardMaterial>::default(),
        Transform::IDENTITY, Visibility::Inherited, ChildOf(node))).id();
    let mut base = NodeSurfaces::begin_direct(world, node, source, 0).unwrap();
    while !base.wrap_step(world).unwrap() {}
    let bounds = Arc::new(vec![Aabb::from_min_max(Vec3::ZERO, Vec3::new(1.0, 1.0, 0.0))]);
    let mut candidate: PreviewCandidate =
        CandidateLifecycle::from_asset(app.world_mut(), None, asset, node, bounds, None);
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        app.update();
        if matches!(candidate.advance(app.world_mut(), &base, 0, node, None, 128).unwrap(), CandidateProgress::Ready) { break; }
        assert!(Instant::now() < deadline, "真实来源和候选未完成监听");
        std::thread::yield_now();
    }
    let shown = candidate.group().unwrap();
    candidate.reveal(app.world_mut(), base.group).unwrap();
    let document = test_glb::document();
    let identity = Identity { document: document.clone(), node: 0, entity: node,
        world: Mat4::IDENTITY, ticket: 0, root, generation: 1, tab: 1 };
    let mut mesh_edit = MeshEditState::default();
    mesh_edit.set_model_target_for_test(document, root, 0, node, Mat4::IDENTITY);
    app.insert_resource(mesh_edit).insert_resource(AssetPreviewState::default())
        .insert_resource(AnimationEditorState::default())
        .insert_resource(SurfaceProjection { identity: Some(identity), base: Some(base), baseline: Some(candidate), ..default() })
        .insert_resource(PendingMeshWrite { source: source_mesh.clone(), other, mode: 0 })
        .add_systems(Update, (prepare, write_between_prepare_and_flush).chain())
        .add_systems(PostUpdate, adopt.after(mesh_asset_versions::collect));
    app.update();
    assert_eq!(app.world().get::<Visibility>(shown), Some(&Visibility::Inherited));

    // 无关资产真实写入并收口，不能撤销当前组。
    app.world_mut().resource_mut::<PendingMeshWrite>().mode = 1;
    app.update();
    assert_eq!(app.world().get::<Visibility>(shown), Some(&Visibility::Inherited));
    assert!(!app.world().resource::<SurfaceProjection>().baseline_failed);

    // 同一帧 Update 准备之后修改真实原 Mesh；PostUpdate 收口后必须立即回到原实体。
    app.world_mut().resource_mut::<PendingMeshWrite>().mode = 2;
    app.update();
    assert!(app.world().resource::<SurfaceProjection>().baseline_failed);
    assert_eq!(app.world().get::<Visibility>(shown), Some(&Visibility::Hidden));
    assert_eq!(app.world().get::<Visibility>(app.world().resource::<SurfaceProjection>().base.as_ref().unwrap().group),
        Some(&Visibility::Inherited));
    assert_eq!(app.world().get::<Mesh3d>(source).unwrap().0, source_mesh);
    app.world_mut().resource_mut::<PendingMeshWrite>().mode = 0;
    while app.world().resource::<SurfaceProjection>().slot.retiring() {
        app.update();
        assert!(Instant::now() < deadline, "候选监听未按预算回收");
    }
    assert!(app.world().resource::<MeshAssetVersions>().pair(source_mesh.id(), loaded.id()).is_none());
}

/// 真实 Assets 和事件屏障，多个图元故意共用同一网格，检查每份引用都能归还。
fn static_group(app: &mut App, count: usize) -> (SurfaceProjection, Handle<Mesh>) {
    let world = app.world_mut();
    let handle = world.resource_mut::<Assets<Mesh>>().add(Mesh::from(Cuboid::default()));
    let node = world.spawn_empty().id();
    for index in 0..count {
        let visibility = if count == 2 && index == 1 { Visibility::Visible } else { Visibility::Inherited };
        world.spawn((Mesh3d(handle.clone()), MeshMaterial3d::<StandardMaterial>::default(),
            EmbeddedPrimitive { index, material: None, inverted: false }, ChildOf(node), visibility));
    }
    let mut base = NodeSurfaces::begin_file(world, node).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !base.wrap_step(app.world_mut()).unwrap() {
        assert!(Instant::now() < deadline, "文件原件的资产事件未收口");
        app.update();
    }
    let mut surface = SurfaceProjection { base: Some(base), ..default() };
    assert!(displayed_assets_ready(app.world_mut(), &mut surface, group_watch::Check::Authorize));
    (surface, handle)
}

#[test]
fn static_file_rejects_same_handle_mesh_writes_and_unwatches_shared_sources() {
    let (mut app, _asset, _mesh) = test_glb::loaded();
    for count in [1, 2] {
        let (mut surface, handle) = static_group(&mut app, count);
        {
            let mut assets = app.world_mut().resource_mut::<Assets<Mesh>>();
            let mut mesh = assets.get_mut(&handle).unwrap();
            let bevy::mesh::VertexAttributeValues::Float32x3(points) = mesh.attribute_mut(Mesh::ATTRIBUTE_POSITION).unwrap()
                else { panic!("立方体必须包含位置数据"); };
            points[0][0] += 0.2;
        }
        assert!(!displayed_assets_ready(app.world_mut(), &mut surface, group_watch::Check::Authorize));
        assert!(!surface.baseline_failed, "事件未收口时只等待");
        app.update();
        assert!(!displayed_assets_ready(app.world_mut(), &mut surface, group_watch::Check::Authorize));
        assert!(surface.baseline_failed, "真实改写应拒绝原有凭据");
        assert!(surface.base.as_mut().unwrap().unwrap_step(app.world_mut()));
        app.update();
        assert!(app.world().resource::<MeshAssetVersions>().pair(handle.id(), handle.id()).is_none());
    }
}

#[test]
fn externally_destroyed_file_group_retires_its_watches_in_batches() {
    let (mut app, _asset, _mesh) = test_glb::loaded();
    let (surface, handle) = static_group(&mut app, BUDGET + 1);
    let group = surface.base.as_ref().unwrap().group;
    app.world_mut().entity_mut(group).insert(bevy::ecs::entity_disabling::Disabled);
    app.world_mut().despawn(group);
    app.update();
    assert!(app.world().resource::<MeshAssetVersions>().pair(handle.id(), handle.id()).is_some());
    app.update();
    assert!(app.world().resource::<MeshAssetVersions>().pair(handle.id(), handle.id()).is_none());
}
