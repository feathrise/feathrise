//! 真实 GLB 候选从空闲状态启动监听；取消和重试共用既有候选退休流程。

use bevy::{camera::primitives::Aabb, prelude::*};
use feathrise_editor_mesh_projection_model::{NodeSurfaces, candidate_lifecycle::{CandidateLifecycle, CandidateProgress, CandidateSlot},
    mesh_asset_versions::MeshAssetVersions};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[test]
fn real_glb_candidate_waits_for_idle_flush_and_cancel_releases_it() {
    let (mut app, asset, mesh) = crate::test_glb::loaded();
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
    assert!(cancelled.proof().unwrap().items.is_empty(), "事件未收口时不能登记候选票据");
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

#[test]
fn real_candidate_accepts_file_morph_default_and_rejects_changed_pose() {
    use bevy::mesh::morph::{MeshMorphWeights, MorphWeights};

    let (mut app, asset, mesh) = crate::test_glb::loaded();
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
    let mut slot = CandidateSlot::default();
    assert!(slot.start_with(|| candidate));
    slot.adopt_gesture(app.world_mut(), &base, base.group, 0, &(), None).unwrap();
    assert!(slot.verified());
    slot.verify_gesture(app.world(), Some((&base, &()))).unwrap();
    assert!(slot.verified());
    slot.withdraw(app.world_mut(), base.group).unwrap();
    while !slot.retire_step(app.world_mut(), 128).unwrap() {}

    app.world_mut().get_mut::<MorphWeights>(node).unwrap().weights_mut()[0] = 0.9;
    let mut stale = CandidateLifecycle::from_asset(app.world_mut(), (), asset, node, bounds, ());
    assert!(stale.advance(app.world_mut(), &base, 0, node, Some(&[0.5]), 128).is_err(),
        "播放中的形态不能冒充同版文件默认值");
    while !stale.retire_step(app.world_mut(), 128).unwrap() {}
}
