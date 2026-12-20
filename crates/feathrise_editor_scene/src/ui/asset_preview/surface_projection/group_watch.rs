//! 订阅正在交接的候选表面和多图元来源。结构删除走观察器，原位写入用 Bevy 的变更检测补齐。

use super::{CandidateSource, VisibilityPair, primitive_copy::CandidatePrimitive};
use bevy::{
    camera::{primitives::Aabb, visibility::{DynamicSkinnedMeshBounds, NoFrustumCulling, RenderLayers}},
    ecs::{change_detection::{DetectChanges, Tick}, entity_disabling::Disabled, query::Allow, system::SystemChangeTick},
    light::{NotShadowCaster, NotShadowReceiver},
    mesh::{morph::MeshMorphWeights, skinning::SkinnedMesh}, prelude::*,
};
use feathrise_editor_animation_model::types::EmbeddedPrimitive;
use feathrise_scene::ScenePlacementPrimitiveVisual;
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};

#[derive(Component, Default)]
struct Group {
    invalid: Arc<AtomicBool>,
    count: usize,
}

#[derive(Component)]
struct Member {
    invalid: Arc<AtomicBool>,
    since: Tick,
    mesh: AssetId<Mesh>,
    bounds: Option<Aabb>,
}

type Bindings = (Member, ChildOf, Mesh3d, MeshMaterial3d<StandardMaterial>, Transform, Visibility,
    RenderLayers, NoFrustumCulling, DynamicSkinnedMeshBounds, NotShadowCaster, NotShadowReceiver,
    (MeshMorphWeights, SkinnedMesh, EmbeddedPrimitive, ScenePlacementPrimitiveVisual, CandidatePrimitive,
    CandidateSource, Aabb));

#[derive(Resource)]
struct Installed;

fn removed(event: On<Remove<Bindings>>, members: Query<&Member, Allow<Disabled>>) {
    if let Ok(member) = members.get(event.entity) {
        member.invalid.store(true, Ordering::Relaxed);
    }
}

/// 每批由公共包装或候选准备的原有预算驱动。强制可见组也归到同一份证明。
pub(super) fn track(world: &mut World, group: Entity, entity: Entity) {
    if !world.contains_resource::<Installed>() {
        world.add_observer(removed);
        world.insert_resource(Installed);
    }
    let Some(mesh) = world.get::<Mesh3d>(entity).map(|mesh| mesh.0.id()) else { return; };
    let invalid = {
        let Ok(mut parent) = world.get_entity_mut(group) else { return; };
        let mut entry = parent.entry::<Group>().or_default();
        let mut guard = entry.get_mut();
        guard.count += 1;
        guard.invalid.clone()
    };
    // 先被禁用、后加入监听时，下一次冲刷不一定还能看到 Added<Disabled>。
    if world.get::<Disabled>(entity).is_some() { invalid.store(true, Ordering::Relaxed); }
    let bounds = world.get::<Aabb>(entity).copied();
    let since = world.increment_change_tick();
    world.entity_mut(entity).insert(Member { invalid, since, mesh, bounds });
}

pub(super) fn untrack(world: &mut World, entity: Entity) {
    if world.get::<Member>(entity).is_some() { world.entity_mut(entity).remove::<Member>(); }
}

/// 仅在 GeometrySwap 已读回并核对本次写入的完整状态后更新基线。
pub(super) fn accept_write(world: &mut World, entity: Entity) {
    if world.get::<Member>(entity).is_none() { return; }
    let Some(mesh) = world.get::<Mesh3d>(entity).map(|mesh| mesh.0.id()) else { return; };
    let bounds = world.get::<Aabb>(entity).copied();
    let since = world.increment_change_tick();
    let mut member = world.get_mut::<Member>(entity).unwrap();
    member.since = since;
    member.mesh = mesh;
    member.bounds = bounds;
}

type ChangedBindings = Or<(Changed<Mesh3d>, Changed<MeshMaterial3d<StandardMaterial>>, Changed<Transform>,
    Changed<Visibility>, Changed<RenderLayers>, Changed<NoFrustumCulling>, Changed<DynamicSkinnedMeshBounds>,
    Changed<NotShadowCaster>, Changed<NotShadowReceiver>, Changed<MeshMorphWeights>, Changed<SkinnedMesh>,
    Or<(Changed<EmbeddedPrimitive>, Changed<ScenePlacementPrimitiveVisual>, Changed<CandidatePrimitive>,
    Changed<CandidateSource>, Changed<ChildOf>, Changed<Aabb>, Added<Disabled>)>)>;

fn collect(members: Query<(&Member, EntityRef), (Allow<Disabled>, ChangedBindings)>, tick: SystemChangeTick) {
    for (member, entity) in &members {
        if member.invalid.load(Ordering::Relaxed) { continue; }
        // 新加入的图元和事务自己写回的 Mesh 也会命中 Changed，按各自确认的 tick 排除。
        macro_rules! changed {
            ($($ty:ty),*) => { $(entity.get_ref::<$ty>().is_some_and(|value|
                value.last_changed().is_newer_than(member.since, tick.this_run())))||* };
        }
        // Bevy PBR 在新增材质时也会给 Mesh3d 标记 Changed，句柄与内容可能完全没变。
        // 绑定只比较真实 AssetId，同句柄的资产写入由 MeshAssetVersions 另行撤销。
        if entity.contains::<Disabled>()
            || entity.get::<Mesh3d>().is_none_or(|mesh| mesh.0.id() != member.mesh)
            || changed!(MeshMaterial3d<StandardMaterial>, Transform, Visibility, RenderLayers,
                NoFrustumCulling, DynamicSkinnedMeshBounds, NotShadowCaster, NotShadowReceiver,
                MeshMorphWeights, SkinnedMesh, EmbeddedPrimitive, ScenePlacementPrimitiveVisual,
                CandidatePrimitive, CandidateSource, ChildOf)
            || !entity.contains::<DynamicSkinnedMeshBounds>() && entity.get::<Aabb>().copied() != member.bounds
        {
            member.invalid.store(true, Ordering::Relaxed);
        }
    }
}

/// 只在输入取证、显示切换前冲刷活动成员的变更。不按场景遍历，也不重新复制材质、关节或网格。
pub(crate) fn flush(world: &mut World) {
    if world.contains_resource::<Installed>() {
        world.run_system_cached(collect).expect("表面组变更检查只读取活动成员");
    }
}

/// 换代每批写入前也核对直接子实体数量，不能把其他操作追加的图元一起隐藏或显示。
pub(super) fn membership_matches(world: &World, group: Entity, count: usize) -> bool {
    if world.get::<Disabled>(group).is_some()
        || world.get::<VisibilityPair>(group).is_some_and(|pair| world.get::<Disabled>(pair.forced).is_some()) {
        return false;
    }
    let children = |entity| world.get::<Children>(entity).map_or(0, |children| children.len());
    children(group) + world.get::<VisibilityPair>(group).map_or(0, |pair| children(pair.forced)) == count
}

pub(crate) fn current(world: &World, group: Entity, count: usize) -> bool {
    if !membership_matches(world, group, count) { return false; }
    // 原始单图元由来源适配器直接核对。所有候选都必须持有完整监听，不能只看子实体数量。
    if let Some(guard) = world.get::<Group>(group) {
        guard.count == count && !guard.invalid.load(Ordering::Relaxed)
    } else {
        count == 0 || count == 1 && world.get::<super::NodeSurfaceCandidate>(group).is_none()
    }
}
