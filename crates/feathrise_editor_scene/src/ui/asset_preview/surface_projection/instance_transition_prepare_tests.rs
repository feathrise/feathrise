//! 真正加载 GLB 后，从空闲资产系统重试公共历史表面准备，不能卡在首批监听收口。

use super::*;
use std::time::{Duration, Instant};

#[test]
fn real_glb_history_prepare_retries_the_first_watch_after_asset_flush() {
    let (mut app, asset, mesh) = super::super::test_glb::loaded();
    let deadline = Instant::now() + Duration::from_secs(20);
    let world = app.world_mut();
    let node = world.spawn((Transform::IDENTITY, Visibility::Inherited)).id();
    let source = world.spawn((Mesh3d(mesh), MeshMaterial3d::<StandardMaterial>::default(),
        Transform::IDENTITY, Visibility::Inherited, ChildOf(node))).id();
    let mut base = NodeSurfaces::begin_direct(world, node, source, 0).unwrap();
    while !base.wrap_step(world).unwrap() {}
    let bounds = [Aabb::from_min_max(Vec3::ZERO, Vec3::new(1.0, 1.0, 0.0))];
    let mut transition = InstanceTransition::new(0, node);
    app.world_mut().increment_change_tick();
    let _pending = app.world_mut().resource_mut::<Assets<Mesh>>().add(Cuboid::default());

    transition.prepare(app.world_mut(), &base, &asset, &asset, None, &bounds, false, 128, COMPARISON_BYTES_PER_FRAME).unwrap();
    assert!(!transition.ready());
    assert!(transition.watched.is_empty(), "未收口时不能提前认领来源");
    transition.prepare(app.world_mut(), &base, &asset, &asset, None, &bounds, false, 128, COMPARISON_BYTES_PER_FRAME).unwrap();
    assert!(!transition.ready(), "收口前不能使用旧资产票据");
    assert!(transition.watched.is_empty(), "同一帧重试不能提前登记监听");
    while !transition.ready() {
        app.update();
        transition.prepare(app.world_mut(), &base, &asset, &asset, None, &bounds, false, 128, COMPARISON_BYTES_PER_FRAME).unwrap();
        assert!(Instant::now() < deadline, "真实事件收口后历史候选仍未完成准备");
        std::thread::yield_now();
    }
    assert_eq!(transition.watched.len(), 3);
    assert!(transition.assets_ready(app.world()).unwrap());
    assert!(transition.retire_assets(app.world_mut(), 3));
}
