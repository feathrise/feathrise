//! 真正加载 GLB 后，从空闲资产系统重试公共历史表面准备，不能卡在首批监听收口。

use super::*;
use std::time::{Duration, Instant};

/// 从真实加载器得到图元、材质槽和网格，重复索引项模拟共享网格的宽节点。
fn multi_fixture(count: usize) -> (App, MeshCandidateAsset, NodeSurfaces, Entity, Vec<Aabb>) {
    use bevy::gltf::{Gltf, GltfMesh};
    use feathrise_editor_animation_model::types::EmbeddedPrimitive;

    let (mut app, asset, mesh) = super::super::test_glb::loaded();
    let world = app.world_mut();
    let handle = world.resource::<Assets<Gltf>>().get(asset.gltf().unwrap()).unwrap().meshes[0].clone();
    {
        let mut meshes = world.resource_mut::<Assets<GltfMesh>>();
        let mut mesh = meshes.get_mut(&handle).unwrap();
        for index in 1..count {
            let mut primitive = mesh.primitives[0].clone();
            primitive.index = index;
            mesh.primitives.push(primitive);
        }
    }
    let original = world.resource::<Assets<Mesh>>().get(&mesh).unwrap().clone();
    let original = world.resource_mut::<Assets<Mesh>>().add(original);
    let node = world.spawn((Transform::IDENTITY, Visibility::Inherited)).id();
    for index in 0..count {
        let visibility = if index == 1 { Visibility::Visible } else { Visibility::Inherited };
        world.spawn((Mesh3d(original.clone()), MeshMaterial3d::<StandardMaterial>::default(),
            Transform::IDENTITY, visibility, ChildOf(node), EmbeddedPrimitive { index, material: None, inverted: false }));
    }
    let mut base = NodeSurfaces::begin(world, node).unwrap();
    while !base.wrap_step(world).unwrap() {}
    app.update();
    let world = app.world_mut();
    super::super::group_watch::flush(world);
    assert!(base.intact(world, super::super::group_watch::Check::Authorize));
    let bounds = vec![Aabb::from_min_max(Vec3::ZERO, Vec3::new(1.0, 1.0, 0.0)); count];
    (app, asset, base, node, bounds)
}

#[test]
fn multi_candidate_publishes_across_budget_and_rejects_late_takeover() {
    for takeover in [false, true] {
        let (mut app, asset, base, node, bounds) = multi_fixture(super::super::BUDGET + 1);
        let world = app.world_mut();
        let mut t = InstanceTransition::new(0, node);
        let deadline = Instant::now() + Duration::from_secs(20);
        while !t.ready() {
            assert!(Instant::now() < deadline, "多图元准备未收口");
            t.prepare(world, &base, &asset, &asset, None, &bounds, false, 16, COMPARISON_BYTES_PER_FRAME).unwrap();
        }
        let group = t.group().unwrap();
        t.reveal(world, base.group).unwrap();
        assert!(paired_visibility_matches(world, group, Visibility::Inherited));
        assert!(paired_visibility_matches(world, base.group, Visibility::Hidden));
        t.apply(world, 1).unwrap();
        assert!(!t.patched());
        if takeover { *world.get_mut::<Visibility>(base.originals[&0]).unwrap() = Visibility::Hidden; }
        while !t.patched() { t.apply(world, 16).unwrap(); }
        let result = t.finish(world, base.group, false);
        if takeover {
            assert!(result.is_err() && t.conflicted());
            while !t.rolled_back() { t.rollback(world, 16).unwrap(); }
            assert_eq!(world.get::<Visibility>(base.originals[&0]), Some(&Visibility::Hidden));
        } else {
            result.unwrap();
            assert!(paired_visibility_matches(world, group, Visibility::Hidden));
            assert!(paired_visibility_matches(world, base.group, Visibility::Inherited));
            for (index, &entity) in &base.originals {
                assert_eq!(world.get::<Mesh3d>(entity).unwrap().0, asset.primitive(world, 0, *index).unwrap().unwrap().1);
            }
        }
        while !t.retire_assets(world, 16) {}
    }
}

#[test]
fn multi_candidate_gesture_rechecks_both_groups_and_releases_aliases() {
    use crate::ui::mesh_projection::candidate_lifecycle::{CandidateLifecycle, CandidateProgress, CandidateSlot};
    use std::sync::Arc;
    for change in 0..4 {
        let (mut app, asset, base, node, bounds) = multi_fixture(2);
        let world = app.world_mut();
        let mut slot = CandidateSlot::default();
        let original = world.get::<Mesh3d>(base.originals[&1]).unwrap().0.id();
        let mesh = asset.primitive(world, 0, 0).unwrap().unwrap().1;
        slot.start_with(|| CandidateLifecycle::from_asset(world, (), asset, node, Arc::new(bounds), ()));
        let loading = slot.loading_mut().unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        while !matches!(loading.advance(world, &base, 0, node, None, 1).unwrap(), CandidateProgress::Ready) {
            assert!(Instant::now() < deadline, "多图元候选未就绪");
        }
        let group = loading.group().unwrap();
        let child = world.get::<Children>(group).unwrap()[0];
        // 真实 PBR 材质提取会在下一帧标记 Mesh3d 已变，不能使原样保留的绑定失效。
        app.update();
        let world = app.world_mut();
        match change {
            0 => *world.get_mut::<Visibility>(base.originals[&1]).unwrap() = Visibility::Hidden,
            1 => world.get_mut::<Transform>(child).unwrap().translation.x += 1.,
            2 => { world.entity_mut(child).remove::<MeshMaterial3d<StandardMaterial>>(); }
            _ => {}
        }
        let result = slot.publish(world, base.group);
        if change == 3 {
            result.unwrap();
            assert!(slot.visible().unwrap().readiness(world, &base, true).unwrap());
            slot.restore(world, base.group).unwrap();
            assert!(slot.retire_visible());
        } else {
            assert!(result.is_err());
            assert!(slot.retire_loading());
        }
        assert!(paired_visibility_matches(world, base.group, Visibility::Inherited));
        while !slot.retire_step(world, 1).unwrap() {
            assert!(Instant::now() < deadline, "多图元候选未完成回收");
        }
        assert!(world.resource::<MeshAssetVersions>().pair(original, mesh.id()).is_none());
    }
}

#[test]
fn retained_static_group_keeps_watches_after_history_retires() {
    use crate::ui::mesh_projection::candidate_lifecycle::CandidateLifecycle;
    let (mut app, asset, base, node, bounds) = multi_fixture(2);
    let world = app.world_mut();
    let mut t = InstanceTransition::new(0, node);
    let deadline = Instant::now() + Duration::from_secs(20);
    while !t.ready() {
        t.prepare(world, &base, &asset, &asset, Some(&asset), &bounds, true, 1, COMPARISON_BYTES_PER_FRAME).unwrap();
        assert!(Instant::now() < deadline, "静态交接未收口");
    }
    t.reveal(world, base.group).unwrap();
    while !t.patched() { t.apply(world, 1).unwrap(); }
    t.finish(world, base.group, true).unwrap();
    let (group, forced) = t.take_group().unwrap();
    let mut retained = CandidateLifecycle::from_visible_pair((), asset, group, forced, node, base.display_visibility(), ());
    retained.attach_proof(t.take_static_proof(), bounds);
    while !t.retire_assets(world, 1) {}
    assert!(retained.readiness(world, &base, true).unwrap());
    let mesh = world.get::<Mesh3d>(base.originals[&1]).unwrap().0.clone();
    world.increment_change_tick();
    world.resource_mut::<Assets<Mesh>>().get_mut(&mesh).unwrap()
        .insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0., 0., 0.]; 3]);
    app.update();
    assert!(retained.watched_assets_ready(app.world(), super::super::group_watch::Check::Authorize).is_err());
}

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

#[test]
fn history_rechecks_single_and_multi_primitive_groups_at_every_handoff() {
    use bevy::ecs::entity_disabling::Disabled;
    use Change::*;
    enum Change { CandidateMaterial, MissingOriginal, DisabledSource, ExtraChild, LateMaterial, DisabledBeforeFinish }
    for count in [1, 2] {
        for change in [CandidateMaterial, MissingOriginal, DisabledSource, ExtraChild, LateMaterial, DisabledBeforeFinish] {
            let (mut app, asset, base, node, bounds) = multi_fixture(count);
            let world = app.world_mut();
            let mut transition = InstanceTransition::new(0, node);
            let deadline = Instant::now() + Duration::from_secs(5);
            while !transition.ready() {
                assert!(Instant::now() < deadline);
                transition.prepare(world, &base, &asset, &asset, None, &bounds, false, 16, COMPARISON_BYTES_PER_FRAME).unwrap();
            }
            let group = transition.group().unwrap();
            let child = world.get::<Children>(group).unwrap()[0];
            let source = base.originals[&0];
            match change {
                CandidateMaterial => {
                    world.entity_mut(child).remove::<MeshMaterial3d<StandardMaterial>>();
                    assert!(transition.reveal(world, base.group).is_err());
                }
                MissingOriginal => {
                    transition.reveal(world, base.group).unwrap();
                    world.despawn(base.group);
                    assert!(transition.rollback(world, 1).is_err());
                    assert!(transition.conflicted() && !transition.revealed());
                }
                DisabledSource | ExtraChild => {
                    if matches!(change, DisabledSource) { world.entity_mut(source).insert(Disabled); }
                    else { world.spawn(ChildOf(base.group)); }
                    assert!(transition.reveal(world, base.group).is_err());
                    assert!(transition.conflicted());
                    assert!(paired_visibility_matches(world, base.group, Visibility::Inherited));
                }
                LateMaterial | DisabledBeforeFinish => {
                    transition.reveal(world, base.group).unwrap();
                    if matches!(change, LateMaterial) {
                        let before = world.get::<Mesh3d>(source).unwrap().0.clone();
                        world.entity_mut(child).remove::<MeshMaterial3d<StandardMaterial>>();
                        assert!(transition.apply(world, 1).is_err());
                        assert_eq!(world.get::<Mesh3d>(source).unwrap().0, before);
                        assert!(!transition.conflicted(), "候选失败不应误报原件冲突");
                    } else {
                        while !transition.patched() { transition.apply(world, 1).unwrap(); }
                        world.entity_mut(source).insert(Disabled);
                        assert!(transition.finish(world, base.group, false).is_err());
                        assert!(transition.conflicted());
                    }
                    while !transition.rolled_back() { transition.rollback(world, 1).unwrap(); }
                    transition.hide_candidate(world);
                }
            }
            assert_eq!(world.get::<Visibility>(group), Some(&Visibility::Hidden));
            while !transition.retire_assets(world, 1) {}
            assert!(transition.watched.is_empty());
        }
    }
}
