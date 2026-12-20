//! 图元登记属于本次包装的父组。结构变化即时撤销，空闲分批巡检，发布和确认前核对本次涉及的整组。

use super::{CandidateSource, VisibilityPair, mesh_asset_versions::{MeshAssetVersions, MeshGroupVersion, MeshWatchGroup},
    primitive_copy::CandidatePrimitive};
use bevy::{
    camera::{primitives::Aabb, visibility::{DynamicSkinnedMeshBounds, NoFrustumCulling, RenderLayers}},
    ecs::{change_detection::{DetectChanges, Tick}, entity_disabling::Disabled, query::Allow},
    light::{NotShadowCaster, NotShadowReceiver},
    mesh::{morph::MeshMorphWeights, skinning::SkinnedMesh}, prelude::*,
};
use feathrise_editor_animation_model::types::EmbeddedPrimitive;
use feathrise_scene::ScenePlacementPrimitiveVisual;
use std::{collections::{BTreeMap, LinkedList}, sync::atomic::{AtomicBool, AtomicU64, Ordering}};

#[derive(Component)]
struct Group {
    owner: Entity,
    invalid: AtomicBool,
    checked: AtomicU64,
    polled_frame: AtomicU64,
    next: AtomicU64,
    // 文件原件的网格引用和成员记录同寿命。候选与场景由各自的来源证明持有资产代次。
    meshes: Option<(MeshWatchGroup, MeshGroupVersion)>,
    // 强制可见和继承可见的图元按实际父级分组。登记不挂在子实体上，换父也不会带走旧监听。
    members: BTreeMap<Entity, Member>,
}

struct Member {
    since: Tick,
    mesh: AssetId<Mesh>,
    bounds: Option<Aabb>,
}

// 组内受控写只修改网格、包围盒和动态裁剪；其余结构增删无需等到下一次显示检查。
type Bindings = (ChildOf, MeshMaterial3d<StandardMaterial>, Transform, Visibility, RenderLayers,
    DynamicSkinnedMeshBounds, NotShadowCaster, NotShadowReceiver, MeshMorphWeights, SkinnedMesh,
    EmbeddedPrimitive, ScenePlacementPrimitiveVisual, CandidatePrimitive, CandidateSource);

/// 同一独占读写阶段可能反复核对同一组。进入下一次输入或发布前必须重新取证，即使仍在同一帧。
#[derive(Resource)]
struct Pass(u64);

/// 巡检只用于等待或隐藏的中间步骤。不得将其结果用作显示、输入确认或交接完成的依据。
#[derive(Clone, Copy)]
pub(crate) enum Check { Poll, Authorize }

fn invalidate(entity: Entity, parents: &Query<&ChildOf, Allow<Disabled>>, groups: &Query<&Group, Allow<Disabled>>) {
    if let Ok(parent) = parents.get(entity)
        && let Ok(group) = groups.get(parent.parent())
        && group.members.contains_key(&entity) {
        group.invalid.store(true, Ordering::Relaxed);
    }
}

fn removed(event: On<Remove<(Bindings, Mesh3d, Aabb, NoFrustumCulling)>>,
    parents: Query<&ChildOf, Allow<Disabled>>, groups: Query<&Group, Allow<Disabled>>) {
    invalidate(event.entity, &parents, &groups);
}

fn inserted(event: On<Insert<(Bindings, Disabled)>>,
    parents: Query<&ChildOf, Allow<Disabled>>, groups: Query<&Group, Allow<Disabled>>) {
    invalidate(event.entity, &parents, &groups);
}

/// 外部接管或直接销毁整组时，只转移已有的索引。每个成员交还一次引用，包括共用同一句柄的图元。
#[derive(Resource, Default)]
struct RetiringSources(LinkedList<(MeshWatchGroup, BTreeMap<Entity, Member>)>);

pub(super) fn install(app: &mut App) {
    if !app.world().contains_resource::<RetiringSources>() {
        app.init_resource::<RetiringSources>().add_systems(Update, retire_sources);
    }
}

fn removed_group(event: On<Remove<Group>>, mut groups: Query<&mut Group, Allow<Disabled>>,
    sources: Option<ResMut<RetiringSources>>, retirement: Option<ResMut<crate::authoring::AuthoringRetirement>>) {
    let Ok(mut group) = groups.get_mut(event.entity) else { return; };
    if let Some((id, _)) = group.meshes.take() {
        sources.expect("文件来源登记时已安装退休队列").0.push_back((id, std::mem::take(&mut group.members)));
    } else if let Some(mut retirement) = retirement {
        retirement.push(std::mem::take(&mut group.members));
    }
}

fn retire_sources(mut sources: ResMut<RetiringSources>, mut versions: ResMut<MeshAssetVersions>) {
    if sources.0.is_empty() { return; }
    for _ in 0..super::BUDGET {
        let Some((id, members)) = sources.0.front_mut() else { break; };
        if let Some((_, member)) = members.pop_first() { versions.unwatch_group(*id, member.mesh); }
        if members.is_empty() {
            versions.retire_group(*id);
            sources.0.pop_front();
        }
    }
}

/// 由原有包装、候选准备的逐批预算驱动，首次登记时才安装生命周期观察器。
pub(super) fn track(world: &mut World, owner: Entity, entity: Entity, mesh_tick: Option<Tick>) {
    if !world.contains_resource::<Pass>() {
        world.add_observer(removed);
        world.add_observer(inserted);
        world.add_observer(removed_group);
        world.insert_resource(Pass(1));
    }
    let Some(parent) = world.get::<ChildOf>(entity).map(ChildOf::parent) else { return; };
    if parent != owner && world.get::<VisibilityPair>(owner).is_none_or(|pair| pair.forced != parent) { return; }
    let Some(mesh) = world.get::<Mesh3d>(entity).map(|mesh| mesh.0.id()) else { return; };
    let current = world.get::<Group>(parent);
    if current.is_some_and(|group| group.owner != owner || group.members.contains_key(&entity)) { return; }
    let mut meshes = current.and_then(|group| group.meshes);
    if let Some(tick) = mesh_tick {
        let mut versions = world.resource_mut::<MeshAssetVersions>();
        let id = meshes.map_or_else(|| versions.new_group(), |(id, _)| id);
        let version = versions.watch_group_caught_up(id, &[mesh], tick).expect("同一包装批次已核对资产收口");
        meshes.get_or_insert((id, version));
    }
    let bounds = world.get::<Aabb>(entity).copied();
    let disabled = world.get::<Disabled>(entity).is_some();
    let since = world.increment_change_tick();
    let mut parent = world.entity_mut(parent);
    let mut entry = parent.entry::<Group>().or_insert_with(|| Group {
        owner, meshes, invalid: AtomicBool::new(false), checked: AtomicU64::new(0),
        polled_frame: AtomicU64::new(0), next: AtomicU64::new(Entity::PLACEHOLDER.to_bits()), members: BTreeMap::new(),
    });
    let mut group = entry.get_mut();
    if disabled { group.invalid.store(true, Ordering::Relaxed); }
    group.members.insert(entity, Member { since, mesh, bounds });
}

/// 正常恢复、取消和外部接管都只归还旧登记，不再需要找回或重新挂接已被移走的子实体。
pub(super) fn release(world: &mut World, owner: Entity, forced: Option<Entity>) {
    for parent in [Some(owner), forced].into_iter().flatten() {
        if world.get::<Group>(parent).is_some_and(|group| group.owner == owner) {
            world.entity_mut(parent).remove::<Group>();
        }
    }
}

/// 仅在 GeometrySwap 已读回并核对本次写入的完整状态后更新基线。
pub(super) fn accept_write(world: &mut World, entity: Entity) {
    let Some(parent) = world.get::<ChildOf>(entity).map(ChildOf::parent) else { return; };
    if world.get::<Group>(parent).is_none() { return; }
    let Some(mesh) = world.get::<Mesh3d>(entity).map(|mesh| mesh.0.id()) else { return; };
    let bounds = world.get::<Aabb>(entity).copied();
    let since = world.increment_change_tick();
    let mut group = world.get_mut::<Group>(parent).unwrap();
    let Some(member) = group.members.get_mut(&entity) else { return; };
    let old = member.mesh;
    *member = Member { since, mesh, bounds };
    if let Some((id, _)) = group.meshes && old != mesh {
        // 隐藏写回和回滚都走这里。只移动本图元的引用，不刷新整组代次掩盖其他图元的外部改写。
        let mut versions = world.resource_mut::<MeshAssetVersions>();
        versions.watch_group(id, mesh);
        versions.unwatch_group(id, old);
    }
}

/// 组件绑定和 Mesh 资产内容分别取证。分组版本只需读取一或两个父组，不遍历原始图元。
pub(super) fn source_assets_ready(world: &World, owner: Entity) -> Result<bool, String> {
    let forced = world.get::<VisibilityPair>(owner).map(|pair| pair.forced);
    for parent in [Some(owner), forced].into_iter().flatten() {
        if world.get::<Children>(parent).is_none_or(|children| children.is_empty()) { continue; }
        let (id, expected) = world.get::<Group>(parent).and_then(|group| group.meshes).ok_or("原图元组缺少资产监听")?;
        let versions = world.resource::<MeshAssetVersions>();
        if !versions.caught_up(world.resource_ref::<Assets<Mesh>>().last_changed()) { return Ok(false); }
        if versions.group_version(id) != Some(expected) { return Err("原图元的网格资产已变化".into()); }
    }
    Ok(true)
}

/// 不对所有已登记实体执行 Changed 查询。后续实际要读取的组各自在本阶段首次取证。
pub(crate) fn flush(world: &mut World) {
    if let Some(mut pass) = world.get_resource_mut::<Pass>() { pass.0 = pass.0.wrapping_add(1).max(1); }
}

fn member_current(world: &World, parent: Entity, entity: Entity, member: &Member, now: Tick) -> bool {
    let Ok(entity) = world.get_entity(entity) else { return false; };
    macro_rules! changed {
        ($($ty:ty),*) => { $(entity.get_ref::<$ty>().is_some_and(|value|
            value.last_changed().is_newer_than(member.since, now)))||* };
    }
    // Bevy PBR 可能仅标记 Mesh3d 为 Changed。核对真实 AssetId，同句柄内容由 MeshAssetVersions 另行维护。
    !entity.contains::<Disabled>() && entity.get::<ChildOf>().map(ChildOf::parent) == Some(parent)
        && entity.get::<Mesh3d>().is_some_and(|mesh| mesh.0.id() == member.mesh)
        && !changed!(MeshMaterial3d<StandardMaterial>, Transform, Visibility, RenderLayers,
            NoFrustumCulling, MeshMorphWeights, SkinnedMesh, EmbeddedPrimitive, CandidatePrimitive, CandidateSource, ChildOf)
        && (entity.contains::<DynamicSkinnedMeshBounds>() || entity.get::<Aabb>().copied() == member.bounds)
}

fn checked_group(world: &World, owner: Entity, parent: Entity, check: Check, budget: usize) -> bool {
    let count = world.get::<Children>(parent).map_or(0, |children| children.len());
    let Some(group) = world.get::<Group>(parent) else { return count == 0; };
    if group.owner != owner || group.members.len() != count || group.invalid.load(Ordering::Relaxed) { return false; }
    let pass = world.resource::<Pass>().0;
    if group.checked.load(Ordering::Relaxed) == pass { return true; }
    let now = world.read_change_tick();
    let valid = |(&entity, member): (&Entity, &Member)| member_current(world, parent, entity, member, now);
    let unchanged = match check {
        Check::Poll => {
            // Update 和 PostUpdate 可能询问同一组多次，按实际帧共享一次巡检额度。
            let frame = world.get_resource::<bevy::diagnostic::FrameCount>().map_or(pass, |frame| u64::from(frame.0) + 1);
            if group.polled_frame.swap(frame, Ordering::Relaxed) == frame { return true; }
            let start = Entity::from_bits(group.next.load(Ordering::Relaxed));
            let mut members = if start == Entity::PLACEHOLDER { group.members.range(..) } else { group.members.range(start..) };
            let unchanged = members.by_ref().take(budget).all(valid);
            let next = members.next().map_or(Entity::PLACEHOLDER, |(&entity, _)| entity);
            group.next.store(next.to_bits(), Ordering::Relaxed);
            unchanged
        }
        Check::Authorize => {
            // Bevy 的原位 get_mut 没有插入事件。巡检过的图元也可能同帧晚写，不能沿用分批结果。
            let unchanged = group.members.iter().all(valid);
            if unchanged { group.checked.store(pass, Ordering::Relaxed); }
            unchanged
        }
    };
    if !unchanged { group.invalid.store(true, Ordering::Relaxed); }
    unchanged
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

pub(crate) fn current(world: &World, group: Entity, count: usize, check: Check) -> bool {
    if !membership_matches(world, group, count) { return false; }
    // 原始单图元由来源适配器直接核对。所有候选都必须持有完整监听，不能只看子实体数量。
    if count == 1 && world.get::<super::NodeSurfaceCandidate>(group).is_none() && world.get::<Group>(group).is_none() {
        return true;
    }
    let pair = world.get::<VisibilityPair>(group);
    let budget = if pair.is_some() { super::BUDGET / 2 } else { super::BUDGET };
    checked_group(world, group, group, check, budget)
        && pair.is_none_or(|pair| checked_group(world, group, pair.forced, check, budget))
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{BUDGET, NodeSurfaces};

    fn wrapped(world: &mut World, count: usize) -> NodeSurfaces {
        let node = world.spawn_empty().id();
        for index in 0..count {
            world.spawn((Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(),
                Transform::IDENTITY, Visibility::Inherited, ChildOf(node),
                EmbeddedPrimitive { index, material: None, inverted: false }));
        }
        let mut surfaces = NodeSurfaces::begin(world, node).unwrap();
        while !surfaces.wrap_step(world).unwrap() {}
        surfaces
    }

    #[test]
    fn retiring_a_taken_over_original_releases_only_the_old_registration() {
        for takeover in [false, true] {
            let mut world = World::new();
            let mut source = wrapped(&mut world, 2);
            flush(&mut world);
            assert!(current(&world, source.group, 2, Check::Authorize));
            let child = *world.get::<Children>(source.group).unwrap().last().unwrap();
            let target = world.spawn_empty().id();
            if takeover {
                world.entity_mut(child).insert(ChildOf(target));
                track(&mut world, target, child, None);
                flush(&mut world);
                assert!(!current(&world, source.group, 2, Check::Authorize));
            }
            assert!(source.unwrap_step(&mut world));
            assert_eq!(source.restore_valid(), !takeover);
            assert!(world.get::<Group>(source.group).is_none());
            assert_eq!(world.get::<ChildOf>(child).unwrap().parent(), if takeover { target } else { source.node });
            if takeover {
                flush(&mut world);
                assert!(world.get::<Group>(target).unwrap().members.contains_key(&child));
                assert!(current(&world, target, 1, Check::Authorize));
            }
        }
    }

    #[test]
    fn idle_poll_shares_one_budget_across_stages_without_authorizing_later_writes() {
        use bevy::diagnostic::FrameCount;
        let mut world = World::new();
        world.init_resource::<FrameCount>();
        let count = BUDGET * 2 + 1;
        let source = wrapped(&mut world, count);
        let last = *world.get::<Group>(source.group).unwrap().members.last_key_value().unwrap().0;
        let handle = Assets::<Mesh>::default().reserve_handle();
        world.get_mut::<Mesh3d>(last).unwrap().0 = handle;
        for frame in 0..=2 {
            world.resource_mut::<FrameCount>().0 = frame;
            for _ in 0..3 {
                flush(&mut world);
                assert_eq!(current(&world, source.group, count, Check::Poll), frame < 2);
            }
        }
        assert_eq!(world.get::<Group>(source.group).unwrap().checked.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn later_write_to_wide_group_invalidates_the_next_proof_in_the_same_frame() {
        for material in [false, true] {
            let mut world = World::new();
            let count = BUDGET * 2 + 1;
            let source = wrapped(&mut world, count);
            let idle = wrapped(&mut world, count);
            flush(&mut world);
            assert!(current(&world, source.group, count, Check::Authorize));
            flush(&mut world);
            assert!(current(&world, source.group, count, Check::Poll));
            let checked = *world.get::<Group>(source.group).unwrap().members.first_key_value().unwrap().0;
            if material {
                let handle = Assets::<StandardMaterial>::default().reserve_handle();
                world.get_mut::<MeshMaterial3d<StandardMaterial>>(checked).unwrap().0 = handle;
            } else {
                let handle = Assets::<Mesh>::default().reserve_handle();
                world.get_mut::<Mesh3d>(checked).unwrap().0 = handle;
            }
            assert!(!current(&world, source.group, count, Check::Authorize));
            assert_eq!(world.get::<Group>(idle.group).unwrap().checked.load(Ordering::Relaxed), 0,
                "只应核验本次要使用的组");
        }
    }
}
