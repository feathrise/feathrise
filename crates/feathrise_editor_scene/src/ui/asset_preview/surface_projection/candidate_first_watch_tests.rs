//! 真实 GLB 候选从空闲状态启动监听；取消和重试共用既有候选退休流程。

use super::*;
use std::time::{Duration, Instant};

#[test]
fn real_glb_candidate_waits_for_idle_flush_and_cancel_releases_it() {
    let (mut app, asset, mesh) = super::super::test_glb::loaded();
    let deadline = Instant::now() + Duration::from_secs(20);
    let world = app.world_mut();
    let node = world.spawn((Transform::IDENTITY, Visibility::Inherited)).id();
    let source = world.spawn((Mesh3d(mesh.clone()), MeshMaterial3d::<StandardMaterial>::default(),
        Transform::IDENTITY, Visibility::Inherited, ChildOf(node))).id();
    let mut base = NodeSurfaces::begin_direct(world, node, source, 0).unwrap();
    while !base.wrap_step(world).unwrap() {}
    let bounds = Arc::new(vec![Aabb::from_min_max(Vec3::ZERO, Vec3::new(1.0, 1.0, 0.0))]);
    app.world_mut().increment_change_tick();
    let _pending = app.world_mut().resource_mut::<Assets<Mesh>>().add(Cuboid::default());
    let world = app.world_mut();
    let mut cancelled = CandidateLifecycle::from_asset(world, (), asset.clone(), node, bounds.clone(), ());
    assert!(matches!(cancelled.advance(app.world_mut(), &base, 0, node, None, 128).unwrap(), CandidateProgress::Pending));
    assert!(cancelled.body.as_ref().unwrap().surface.proof.items.is_empty(), "事件未收口时不能登记候选票据");
    assert!(cancelled.retire_step(app.world_mut(), 128).unwrap());
    assert!(app.world().resource::<MeshAssetVersions>().pair(mesh.id(), mesh.id()).is_none());

    let mut candidate = CandidateLifecycle::from_asset(app.world_mut(), (), asset, node, bounds, ());
    assert!(matches!(candidate.advance(app.world_mut(), &base, 0, node, None, 128).unwrap(), CandidateProgress::Pending));
    loop {
        app.update();
        if matches!(candidate.advance(app.world_mut(), &base, 0, node, None, 128).unwrap(), CandidateProgress::Ready) { break; }
        assert!(Instant::now() < deadline, "收口后真实候选仍未准备完成");
        std::thread::yield_now();
    }
    assert!(candidate.readiness(app.world(), &base, false).unwrap(), "必须取得正式单图元画面证明");
    assert!(candidate.retire_step(app.world_mut(), 128).unwrap());
    assert!(app.world().resource::<MeshAssetVersions>().pair(mesh.id(), mesh.id()).is_none(),
        "原网格与候选别名的两次监听必须全部归还");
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
    use super::super::{Identity, SurfaceProjection};
    use crate::authoring::mesh_edit::MeshEditState;
    use feathrise_editor_animation_model::{data::AnimationDocument, media::AssetPreviewState,
        resources::AnimationEditorState};
    use bevy::ecs::schedule::IntoScheduleConfigs;

    let (mut app, asset, loaded) = super::super::test_glb::loaded();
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
    let mut candidate: super::super::PreviewCandidate =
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
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../feathrise_editor_animation/tests/fixtures/animation_preview/skinned_rig.glb");
    let document = Arc::new(AnimationDocument::load(&path).unwrap());
    let identity = Identity { document: document.clone(), node: 0, entity: node,
        world: Mat4::IDENTITY, ticket: 0, root, generation: 1, tab: 1 };
    let mut mesh_edit = MeshEditState::default();
    mesh_edit.set_model_target_for_test(document, root, 0, node, Mat4::IDENTITY);
    app.insert_resource(mesh_edit).insert_resource(AssetPreviewState::default())
        .insert_resource(AnimationEditorState::default())
        .insert_resource(SurfaceProjection { identity: Some(identity), base: Some(base), baseline: Some(candidate), ..default() })
        .insert_resource(PendingMeshWrite { source: source_mesh.clone(), other, mode: 0 })
        .add_systems(Update, (super::super::prepare, write_between_prepare_and_flush).chain())
        .add_systems(PostUpdate, super::super::adopt.after(super::super::mesh_asset_versions::collect));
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

#[test]
fn real_candidate_accepts_file_morph_default_and_rejects_changed_pose() {
    use bevy::mesh::morph::{MeshMorphWeights, MorphWeights};

    let (mut app, asset, mesh) = super::super::test_glb::loaded();
    let deadline = Instant::now() + Duration::from_secs(20);
    let world = app.world_mut();
    let node = world.spawn((Transform::IDENTITY, Visibility::Inherited,
        MorphWeights::new(vec![0.5], None).unwrap())).id();
    let source = world.spawn((Mesh3d(mesh), MeshMaterial3d::<StandardMaterial>::default(),
        MeshMorphWeights::Reference(node), Transform::IDENTITY, Visibility::Inherited, ChildOf(node))).id();
    let mut base = NodeSurfaces::begin_direct(world, node, source, 0).unwrap();
    while !base.wrap_step(world).unwrap() {}
    let bounds = Arc::new(vec![Aabb::from_min_max(Vec3::ZERO, Vec3::new(1.0, 1.0, 0.0))]);
    let mut candidate = CandidateLifecycle::from_asset(app.world_mut(), (), asset.clone(), node, bounds.clone(), ());
    loop {
        app.update();
        if matches!(candidate.advance(app.world_mut(), &base, 0, node, Some(&[0.5]), 128).unwrap(), CandidateProgress::Ready) { break; }
        assert!(Instant::now() < deadline, "同版非零形态候选未准备完成");
        std::thread::yield_now();
    }
    let group = candidate.group().unwrap();
    let child = app.world().get::<Children>(group).unwrap()[0];
    assert!(matches!(app.world().get::<MeshMorphWeights>(child), Some(MeshMorphWeights::Reference(owner)) if *owner == node));
    assert_eq!(app.world().get::<MorphWeights>(node).unwrap().weights(), &[0.5]);
    let mut slot = CandidateSlot { loading: Some(candidate), ..default() };
    slot.adopt_gesture(app.world_mut(), &base, base.group, 0, &()).unwrap();
    assert!(matches!(slot.receipt, Some(Receipt::Verified)));
    slot.verify_gesture(app.world(), Some((&base, &()))).unwrap();
    assert!(matches!(slot.receipt, Some(Receipt::Verified)));
    slot.withdraw(app.world_mut(), base.group).unwrap();
    while !slot.retire_step(app.world_mut(), 128).unwrap() {}

    app.world_mut().get_mut::<MorphWeights>(node).unwrap().weights_mut()[0] = 0.9;
    let mut stale = CandidateLifecycle::from_asset(app.world_mut(), (), asset, node, bounds, ());
    assert!(stale.advance(app.world_mut(), &base, 0, node, Some(&[0.5]), 128).is_err(),
        "播放中的形态不能冒充同版文件默认值");
    while !stale.retire_step(app.world_mut(), 128).unwrap() {}
}
