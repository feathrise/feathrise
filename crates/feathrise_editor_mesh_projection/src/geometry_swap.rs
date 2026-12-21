//! 原图元在隐藏组内分帧换代；出现失效时按逆序恢复，绝不露出半套几何。

use bevy::{camera::{primitives::Aabb, visibility::{DynamicSkinnedMeshBounds, NoFrustumCulling, RenderLayers}},
    ecs::change_detection::{DetectChanges, Tick}, mesh::{morph::MeshMorphWeights, skinning::{SkinnedMesh, SkinnedMeshInverseBindposes}}, prelude::*};
use feathrise_editor_mesh_projection_model::{GeometryTransfer, NodeSurfaces, NodeSurfaceGroup, VisibilityPair, paired_group_owned, paired_visibility_matches, set_paired_visibility};
use std::collections::BTreeMap;

/// 临时图元复制的显示组件必须与原图元属于同一版本。
#[derive(Clone, PartialEq)]
struct DisplaySnapshot {
    material: Option<(Handle<StandardMaterial>, Tick)>,
    transform: Option<(Transform, Tick)>,
    visibility: Option<(Visibility, Tick)>,
    layers: Option<(Tick, usize, u64, u64)>,
    no_culling: Option<Tick>,
    no_shadow: Option<Tick>,
    no_receive: Option<Tick>,
}

fn display_snapshot(world: &World, entity: Entity) -> Option<DisplaySnapshot> {
    let source = world.get_entity(entity).ok()?;
    Some(DisplaySnapshot {
        material: source.get_ref::<MeshMaterial3d<StandardMaterial>>().map(|value| (value.0.clone(), value.last_changed())),
        transform: source.get_ref::<Transform>().map(|value| (*value, value.last_changed())),
        visibility: source.get_ref::<Visibility>().map(|value| (*value, value.last_changed())),
        // 常用单块掩码可完整比较；多块掩码的中间部分仍依赖组件变更检测。
        layers: source.get_ref::<RenderLayers>().map(|value| {
            let bits = value.bits();
            (value.last_changed(), bits.len(), bits.first().copied().unwrap_or_default(), bits.last().copied().unwrap_or_default())
        }),
        no_culling: source.get_ref::<NoFrustumCulling>().map(|value| value.last_changed()),
        no_shadow: source.get_ref::<bevy::light::NotShadowCaster>().map(|value| value.last_changed()),
        no_receive: source.get_ref::<bevy::light::NotShadowReceiver>().map(|value| value.last_changed()),
    })
}

#[derive(PartialEq)]
struct SkinSnapshot {
    tick: Tick,
    inverse_bindposes: Handle<SkinnedMeshInverseBindposes>,
    joint_count: usize,
    first_joint: Option<Entity>,
    last_joint: Option<Entity>,
}

fn skin_snapshot(world: &World, entity: Entity) -> Option<SkinSnapshot> {
    let original = world.get_entity(entity).ok()?;
    let skin = original.get_ref::<SkinnedMesh>()?;
    Some(SkinSnapshot { tick: skin.last_changed(), inverse_bindposes: skin.inverse_bindposes.clone(),
        joint_count: skin.joints.len(), first_joint: skin.joints.first().copied(), last_joint: skin.joints.last().copied() })
}

#[derive(PartialEq)]
enum MorphBinding {
    Reference(Entity),
    Value(usize),
}

fn morph_snapshot(world: &World, entity: Entity) -> Option<(Tick, MorphBinding)> {
    let original = world.get_entity(entity).ok()?;
    let morph = original.get_ref::<MeshMorphWeights>()?;
    let binding = match &*morph {
        MeshMorphWeights::Reference(node) => MorphBinding::Reference(*node),
        MeshMorphWeights::Value { weights } => MorphBinding::Value(weights.len()),
    };
    Some((morph.last_changed(), binding))
}

struct Item {
    entity: Entity,
    group: Entity,
    old_mesh: Handle<Mesh>,
    old_mesh_tick: Tick,
    old_bounds: Option<Aabb>,
    dynamic_bounds_tick: Option<Tick>,
    skin: Option<SkinSnapshot>,
    morph: Option<(Tick, MorphBinding)>,
    display: DisplaySnapshot,
    new_mesh: Handle<Mesh>,
    new_bounds: Aabb,
    applied_mesh_tick: Option<Tick>,
    added_no_culling: Option<Tick>,
}

/// 调用方先完整准备可见候选，再隐藏此原始组；切换或回滚只触碰它拥有的原图元。
pub(crate) struct GeometrySwap {
    group: Entity,
    forced_group: Option<Entity>,
    owner: Option<Entity>,
    items: BTreeMap<usize, Item>,
    expected: usize,
    applied: usize,
    conflicted: bool,
}

impl GeometrySwap {
    pub(crate) fn new(group: Entity, primitive_count: usize) -> Self {
        // 不按总图元数一次分配；record 由已有帧预算逐项建立，并核对完整数量后才允许写回。
        Self { group, forced_group: None, owner: None, items: BTreeMap::new(), expected: primitive_count,
            applied: 0, conflicted: false }
    }

    /// 原组的身份在换代和回调期间都必须保持，不能把被外部重挂的组当作写入目标。
    pub(crate) fn for_node(group: Entity, node: Entity, primitive_count: usize) -> Self {
        Self { owner: Some(node), ..Self::new(group, primitive_count) }
    }

    /// 同一节点内强制可见图元另有表面组；换代时两组都必须保持隐藏。
    pub(crate) fn for_node_pair(group: Entity, forced_group: Option<Entity>, node: Entity, primitive_count: usize) -> Self {
        Self { forced_group, ..Self::for_node(group, node, primitive_count) }
    }

    fn hidden(&self, world: &World) -> Result<(), String> {
        (owns_group(world, self.group, self.forced_group, self.owner)
            && paired_visibility_matches(world, self.group, Visibility::Hidden))
            .then_some(()).ok_or_else(|| "原图元组尚未隐藏，不能分帧换代".into())
    }

}

pub(super) fn begin(base: &NodeSurfaces) -> feathrise_editor_mesh_projection_model::GeometrySwap {
    Box::new(GeometrySwap::for_node_pair(base.group, base.paired_original(), base.node, base.originals.len()))
}

impl GeometryTransfer for GeometrySwap {
    fn count(&self) -> usize { self.expected }
    fn recorded(&self) -> usize { self.items.len() }
    fn applied(&self) -> usize { self.applied }

    /// 显示候选和交还原组使用同一份证明。单图元没有成员监听，须额外核对实际绑定。
    fn verify(&mut self, world: &World, applied: bool) -> Result<(), String> {
        if applied { self.hidden(world)?; }
        let written = if applied { self.expected } else { 0 };
        if self.expected == 0 || self.items.len() != self.expected || self.applied != written {
            return Err("原图元组尚未完成换代准备".into());
        }
        let intact = owns_group(world, self.group, self.forced_group, self.owner)
            && super::group_watch::current(world, self.group, self.expected, super::group_watch::Check::Authorize);
        let bindings_match = match (self.expected, applied) {
            (1, false) => original_unchanged(world, self.group, &self.items[&0]),
            (1, true) => {
                let item = &self.items[&0];
                applied_unchanged(world, self.group, item, Some(item.new_bounds))
            }
            _ => true, // 多图元的显示绑定由组监听分帧跟踪。
        };
        if !intact || !bindings_match {
            self.conflicted = true;
            return Err("原图元组已被其他操作修改".into());
        }
        Ok(())
    }

    fn record(&mut self, world: &World, entity: Entity,
        new_mesh: Handle<Mesh>, new_bounds: Aabb) -> Result<(), String> {
        let parent = world.get::<ChildOf>(entity).map(ChildOf::parent);
        if self.applied != 0 || self.items.len() == self.expected || !owns_group(world, self.group, self.forced_group, self.owner)
            || !parent.is_some_and(|parent| parent == self.group || Some(parent) == self.forced_group) {
            return Err("原图元身份在准备期间发生变化".into());
        }
        let original = world.entity(entity);
        let mesh = original.get_ref::<Mesh3d>().ok_or("原图元缺少网格")?;
        let bounds = original.get_ref::<Aabb>();
        self.items.insert(self.items.len(), Item { entity, group: parent.expect("已核对原图元父级"), old_mesh: mesh.0.clone(), old_mesh_tick: mesh.last_changed(),
            old_bounds: bounds.as_deref().copied(),
            dynamic_bounds_tick: original.get_ref::<DynamicSkinnedMeshBounds>().map(|value| value.last_changed()),
            skin: skin_snapshot(world, entity),
            morph: morph_snapshot(world, entity),
            display: display_snapshot(world, entity).ok_or("原图元已失效")?,
            new_mesh, new_bounds, applied_mesh_tick: None, added_no_culling: None });
        // 分隔后续独占 World 操作的变更 tick；可变长绑定仍需依靠组件自身变更检测。
        world.as_unsafe_world_cell_readonly().increment_change_tick();
        Ok(())
    }

    /// 单次最多处理 budget 个图元，未完成时原组必须继续隐藏。
    fn apply(&mut self, world: &mut World, budget: usize) -> Result<bool, String> {
        self.hidden(world)?;
        if self.items.len() != self.expected { return Err("原图元尚未全部准备完成".into()); }
        let end = self.applied.saturating_add(budget).min(self.items.len());
        while self.applied < end {
            let item = self.items.get_mut(&self.applied).expect("原图元按连续索引登记");
            if !super::group_watch::membership_matches(world, self.group, self.expected)
                || !original_unchanged(world, self.group, item) {
                self.conflicted = true; // 连尚未写入的原图元发生外部改动也必须撤销旧画面凭据。
                return Err("原图元在表面换代期间发生变化".into());
            }
            let dynamic = item.skin.is_some() || item.morph.is_some();
            item.applied_mesh_tick = Some(world.read_change_tick());
            // 网格与静态边界一次写入，使观察器看到完整组合且不会覆盖其后续改动。
            if let Ok(mut original) = world.get_entity_mut(item.entity) {
                if item.dynamic_bounds_tick.is_none() {
                    original.insert((Mesh3d(item.new_mesh.clone()), item.new_bounds));
                } else {
                    original.insert(Mesh3d(item.new_mesh.clone()));
                }
            }
            self.applied += 1;
            if !restore_hidden(world, self.group, self.forced_group, self.owner) || !applied_unchanged(world, self.group, item, Some(item.new_bounds)) {
                self.conflicted = true;
                return Err("原图元在网格写入回调期间发生变化".into());
            }
            if dynamic && item.display.no_culling.is_none() {
                // 预先记录本次写入的 tick，不能把回调产生的新绑定认作自己的。
                let tick = world.read_change_tick();
                item.added_no_culling = Some(tick);
                item.display.no_culling = Some(tick);
                if let Ok(mut original) = world.get_entity_mut(item.entity) {
                    original.insert(NoFrustumCulling);
                }
                if !restore_hidden(world, self.group, self.forced_group, self.owner) || !applied_unchanged(world, self.group, item, Some(item.new_bounds)) {
                    self.conflicted = true;
                    return Err("原图元在裁剪设置回调期间发生变化".into());
                }
            }
            super::group_watch::accept_write(world, item.entity);
        }
        // 后续写入与本次换代分离；仅靠 tick 不能代替多图元跨帧身份屏障。
        world.increment_change_tick();
        Ok(self.applied == self.items.len())
    }

    /// 只回滚仍指向本次候选的图元；外部已改动的实体不被静默覆盖。
    fn rollback(&mut self, world: &mut World, budget: usize) -> Result<bool, String> {
        // 仍拥有原组时允许重新隐藏并在下一帧重试。失去归属时必须终止。
        if !restore_hidden(world, self.group, self.forced_group, self.owner) {
            self.hidden(world)?;
            return Ok(false);
        }
        let end = self.applied.saturating_sub(budget);
        while self.applied > end {
            let item = &self.items[&(self.applied - 1)];
            if !applied_unchanged(world, self.group, item, Some(item.new_bounds)) {
                // 任一显示绑定被接管时保留完整组合，不用旧网格覆盖新所有者。
                self.conflicted = true;
                self.applied -= 1;
                continue;
            }
            if item.dynamic_bounds_tick.is_none() && item.old_bounds.is_none() {
                if let Ok(mut entity) = world.get_entity_mut(item.entity) { entity.remove::<Aabb>(); }
                if !restore_hidden(world, self.group, self.forced_group, self.owner) || !applied_unchanged(world, self.group, item, None) {
                    self.conflicted = true;
                    self.applied -= 1;
                    continue;
                }
            }
            let restored_tick = world.read_change_tick();
            if let Ok(mut entity) = world.get_entity_mut(item.entity) {
                // 动态边界归 Bevy 所有；静态网格和边界保持成组写入。
                if item.dynamic_bounds_tick.is_none() && let Some(bounds) = item.old_bounds {
                    entity.insert((Mesh3d(item.old_mesh.clone()), bounds));
                } else {
                    entity.insert(Mesh3d(item.old_mesh.clone()));
                }
            }
            if !restore_hidden(world, self.group, self.forced_group, self.owner)
                || !same_state(world, self.group, item, &item.old_mesh, Some(restored_tick), item.old_bounds, &item.display) {
                self.conflicted = true;
                self.applied -= 1;
                continue;
            }
            // 只撤销本次添加且仍归本次交接所有的裁剪标记。
            if item.added_no_culling.is_some() {
                if let Ok(mut entity) = world.get_entity_mut(item.entity) { entity.remove::<NoFrustumCulling>(); }
                let mut display = item.display.clone();
                display.no_culling = None;
                if !restore_hidden(world, self.group, self.forced_group, self.owner)
                    || !same_state(world, self.group, item, &item.old_mesh, Some(restored_tick), item.old_bounds, &display) {
                    self.conflicted = true;
                }
            }
            super::group_watch::accept_write(world, item.entity);
            self.applied -= 1;
        }
        Ok(self.applied == 0)
    }

    /// 外部图元无法凭当前文档认领，调用方须撤销旧画面身份并重新核验。
    fn conflicted(&self) -> bool { self.conflicted }
}

fn owns_group(world: &World, group: Entity, forced_group: Option<Entity>, owner: Option<Entity>) -> bool {
    world.get::<VisibilityPair>(group).map(|pair| pair.forced) == forced_group
        && paired_group_owned(world, group)
        && owner.is_none_or(|node| world.get::<NodeSurfaceGroup>(group).is_some_and(|marker| marker.node == node)
        && world.get::<ChildOf>(group).map(ChildOf::parent) == Some(node)
        && world.get::<Transform>(group) == Some(&Transform::IDENTITY))
}

fn restore_hidden(world: &mut World, group: Entity, forced_group: Option<Entity>, owner: Option<Entity>) -> bool {
    if !owns_group(world, group, forced_group, owner) { return false; }
    if paired_visibility_matches(world, group, Visibility::Hidden) { return true; }
    // 原组归投影事务所有；回调意外显示时先同时隐藏，再撤销本次身份凭据。
    set_paired_visibility(world, group, Visibility::Hidden);
    false
}

fn original_unchanged(world: &World, group: Entity, item: &Item) -> bool {
    same_state(world, group, item, &item.old_mesh, Some(item.old_mesh_tick), item.old_bounds, &item.display)
}

fn applied_unchanged(world: &World, group: Entity, item: &Item, bounds: Option<Aabb>) -> bool {
    same_state(world, group, item, &item.new_mesh, item.applied_mesh_tick, bounds, &item.display)
}

fn same_state(world: &World, group: Entity, item: &Item, expected_mesh: &Handle<Mesh>,
    mesh_tick: Option<Tick>, bounds: Option<Aabb>, display: &DisplaySnapshot) -> bool {
    (group == item.group || world.get::<VisibilityPair>(group).is_some_and(|pair| pair.forced == item.group))
        && world.get::<ChildOf>(item.entity).map(ChildOf::parent) == Some(item.group)
        && world.get_entity(item.entity).ok().is_some_and(|original|
            !original.contains::<bevy::ecs::entity_disabling::Disabled>()
            && original.get_ref::<Mesh3d>().is_some_and(|mesh|
                mesh.0 == *expected_mesh && Some(mesh.last_changed()) == mesh_tick)
            && original.get_ref::<DynamicSkinnedMeshBounds>().map(|value| value.last_changed()) == item.dynamic_bounds_tick
            // 动态边界由 Bevy 更新，静态边界允许重算相同值。
            && (item.dynamic_bounds_tick.is_some() || original.get::<Aabb>().copied() == bounds)
            // 关节数组中间部分和独立形态数组仍依赖 tick，不对跨帧整组作完整性保证。
            && skin_snapshot(world, item.entity) == item.skin
            && morph_snapshot(world, item.entity) == item.morph
            && display_snapshot(world, item.entity).as_ref() == Some(display))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::asset::Assets;

    #[test]
    fn paired_original_groups_must_both_remain_hidden_during_swap() {
        let mut world = World::new();
        let meshes = Assets::<Mesh>::default();
        let node = world.spawn_empty().id();
        let group = world.spawn((NodeSurfaceGroup { node }, Transform::IDENTITY,
            Visibility::Hidden, ChildOf(node))).id();
        let forced = world.spawn((NodeSurfaceGroup { node }, Transform::IDENTITY,
            Visibility::Hidden, ChildOf(node))).id();
        world.entity_mut(group).insert(VisibilityPair { forced });
        let first = world.spawn((Mesh3d(meshes.reserve_handle()), ChildOf(group))).id();
        let second = world.spawn((Mesh3d(meshes.reserve_handle()), ChildOf(forced))).id();
        let new = meshes.reserve_handle();
        let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
        let mut swap = GeometrySwap::for_node_pair(group, Some(forced), node, 2);
        swap.record(&world, first, new.clone(), bounds).unwrap();
        swap.record(&world, second, new.clone(), bounds).unwrap();

        assert!(!swap.apply(&mut world, 1).unwrap());
        *world.get_mut::<Visibility>(forced).unwrap() = Visibility::Visible;
        assert!(swap.apply(&mut world, 1).is_err());
        assert_ne!(world.get::<Mesh3d>(second).unwrap().0, new);
        *world.get_mut::<Visibility>(forced).unwrap() = Visibility::Hidden;
        assert!(swap.apply(&mut world, 1).unwrap());
        assert_eq!(world.get::<Mesh3d>(second).unwrap().0, new);
    }

    #[test]
    fn updates_only_hidden_originals_and_reverses_a_partial_change() {
        let mut world = World::new();
        let meshes = Assets::<Mesh>::default();
        let old = meshes.reserve_handle();
        let next = meshes.reserve_handle();
        let group = world.spawn(Visibility::Inherited).id();
        let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
        let mut originals = Vec::new();
        for _ in 0..5 {
            originals.push(world.spawn((Mesh3d(old.clone()), bounds, ChildOf(group))).id());
        }
        let mut swap = GeometrySwap::new(group, originals.len());
        for entity in &originals {
            swap.record(&world, *entity, next.clone(), Aabb::from_min_max(-Vec3::ONE, Vec3::ONE)).unwrap();
        }
        assert!(swap.apply(&mut world, 2).is_err());
        *world.get_mut::<Visibility>(group).unwrap() = Visibility::Hidden;
        assert!(!swap.apply(&mut world, 2).unwrap());
        assert_eq!(world.get::<Mesh3d>(originals[0]).unwrap().0, next);
        assert_eq!(world.get::<Mesh3d>(originals[2]).unwrap().0, old);
        assert!(!swap.rollback(&mut world, 1).unwrap());
        assert!(swap.rollback(&mut world, 1).unwrap());
        assert!(originals.iter().all(|entity| world.get::<Mesh3d>(*entity).unwrap().0 == old));
        assert!(originals.iter().all(|entity| *world.get::<Aabb>(*entity).unwrap() == bounds));
    }

    #[test]
    fn skips_external_changes_and_finishes_a_bounded_rollback() {
        let mut world = World::new();
        let meshes = Assets::<Mesh>::default();
        let old = meshes.reserve_handle();
        let next = meshes.reserve_handle();
        let external = meshes.reserve_handle();
        let group = world.spawn(Visibility::Hidden).id();
        let entities = (0..3).map(|_| world.spawn((Mesh3d(old.clone()), ChildOf(group))).id()).collect::<Vec<_>>();
        let mut swap = GeometrySwap::new(group, entities.len());
        for entity in &entities {
            swap.record(&world, *entity, next.clone(), Aabb::from_min_max(Vec3::ZERO, Vec3::ONE)).unwrap();
        }
        assert!(swap.apply(&mut world, 3).unwrap());
        world.entity_mut(entities[1]).insert(Mesh3d(external.clone()));
        assert!(!swap.rollback(&mut world, 1).unwrap());
        assert!(!swap.rollback(&mut world, 1).unwrap());
        assert!(swap.rollback(&mut world, 1).unwrap());
        assert!(swap.conflicted());
        assert_eq!(world.get::<Mesh3d>(entities[1]).unwrap().0, external);
        assert_eq!(world.get::<Mesh3d>(entities[0]).unwrap().0, old);
        assert_eq!(world.get::<Mesh3d>(entities[2]).unwrap().0, old);
    }

    #[test]
    fn refuses_to_overwrite_bounds_changed_after_recording() {
        let mut world = World::new();
        let meshes = Assets::<Mesh>::default();
        let old = meshes.reserve_handle();
        let next = meshes.reserve_handle();
        let group = world.spawn(Visibility::Hidden).id();
        let original = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
        let external = Aabb::from_min_max(-Vec3::ONE, Vec3::ONE * 2.0);
        let entity = world.spawn((Mesh3d(old.clone()), original, ChildOf(group))).id();
        let mut swap = GeometrySwap::new(group, 1);
        swap.record(&world, entity, next, original).unwrap();
        world.increment_change_tick();
        world.entity_mut(entity).insert(external);

        assert!(swap.apply(&mut world, 1).is_err());
        assert!(swap.conflicted());
        assert_eq!(world.get::<Mesh3d>(entity).unwrap().0, old);
        assert_eq!(*world.get::<Aabb>(entity).unwrap(), external);
    }

    #[test]
    fn dynamic_skinned_bounds_can_update_during_swap_and_rollback() {
        let mut world = World::new();
        let meshes = Assets::<Mesh>::default();
        let old = meshes.reserve_handle();
        let next = meshes.reserve_handle();
        let group = world.spawn(Visibility::Hidden).id();
        let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
        let posed = Aabb::from_min_max(-Vec3::ONE, Vec3::ONE * 2.0);
        let later_pose = Aabb::from_min_max(-Vec3::ONE * 2.0, Vec3::ONE * 3.0);
        let entity = world.spawn((Mesh3d(old.clone()), bounds, SkinnedMesh::default(),
            DynamicSkinnedMeshBounds, ChildOf(group))).id();
        let mut swap = GeometrySwap::new(group, 1);
        swap.record(&world, entity, next.clone(), bounds).unwrap();

        // 模拟 Bevy 在不同帧按骨骼姿态重算 Aabb，不得被误判为图元接管。
        world.increment_change_tick();
        world.entity_mut(entity).insert(posed);
        assert!(swap.apply(&mut world, 1).unwrap());
        assert_eq!(world.get::<Mesh3d>(entity).unwrap().0, next);
        assert_eq!(*world.get::<Aabb>(entity).unwrap(), posed);
        world.increment_change_tick();
        world.entity_mut(entity).insert(later_pose);
        assert!(swap.rollback(&mut world, 1).unwrap());
        assert!(!swap.conflicted());
        assert_eq!(world.get::<Mesh3d>(entity).unwrap().0, old);
        assert_eq!(*world.get::<Aabb>(entity).unwrap(), later_pose);
        assert!(world.get::<NoFrustumCulling>(entity).is_none());
    }

    #[test]
    fn changing_dynamic_bounds_policy_revokes_the_swap() {
        let mut world = World::new();
        let meshes = Assets::<Mesh>::default();
        let old = meshes.reserve_handle();
        let next = meshes.reserve_handle();
        let group = world.spawn(Visibility::Hidden).id();
        let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
        let entity = world.spawn((Mesh3d(old.clone()), bounds, SkinnedMesh::default(),
            DynamicSkinnedMeshBounds, ChildOf(group))).id();
        let mut swap = GeometrySwap::new(group, 1);
        swap.record(&world, entity, next, bounds).unwrap();
        world.entity_mut(entity).remove::<DynamicSkinnedMeshBounds>();

        assert!(swap.apply(&mut world, 1).is_err());
        assert!(swap.conflicted());
        assert_eq!(world.get::<Mesh3d>(entity).unwrap().0, old);
    }

    #[test]
    fn rollback_keeps_external_bounds_and_their_mesh_together() {
        let mut world = World::new();
        let meshes = Assets::<Mesh>::default();
        let old = meshes.reserve_handle();
        let next = meshes.reserve_handle();
        let group = world.spawn(Visibility::Hidden).id();
        let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
        let external = Aabb::from_min_max(-Vec3::ONE, Vec3::ONE * 2.0);
        let changed = world.spawn((Mesh3d(old.clone()), bounds, ChildOf(group))).id();
        let unchanged = world.spawn((Mesh3d(old.clone()), bounds, ChildOf(group))).id();
        let mut swap = GeometrySwap::new(group, 2);
        for entity in [changed, unchanged] { swap.record(&world, entity, next.clone(), bounds).unwrap(); }
        assert!(swap.apply(&mut world, 2).unwrap());
        world.increment_change_tick();
        world.entity_mut(changed).insert(external);

        assert!(swap.rollback(&mut world, 2).unwrap());
        assert!(swap.conflicted());
        assert_eq!(world.get::<Mesh3d>(changed).unwrap().0, next);
        assert_eq!(*world.get::<Aabb>(changed).unwrap(), external);
        assert_eq!(world.get::<Mesh3d>(unchanged).unwrap().0, old);
        assert_eq!(*world.get::<Aabb>(unchanged).unwrap(), bounds);
    }

    #[test]
    fn recalculated_equal_bounds_do_not_block_partial_rollback() {
        let mut world = World::new();
        let meshes = Assets::<Mesh>::default();
        let old = meshes.reserve_handle();
        let next = meshes.reserve_handle();
        let external = meshes.reserve_handle();
        let group = world.spawn(Visibility::Hidden).id();
        let old_bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
        let new_bounds = Aabb::from_min_max(-Vec3::ONE, Vec3::ONE * 2.0);
        let first = world.spawn((Mesh3d(old.clone()), old_bounds, ChildOf(group))).id();
        let second = world.spawn((Mesh3d(old.clone()), old_bounds, ChildOf(group))).id();
        let mut swap = GeometrySwap::new(group, 2);
        for entity in [first, second] { swap.record(&world, entity, next.clone(), new_bounds).unwrap(); }
        assert!(!swap.apply(&mut world, 1).unwrap());

        // 下一帧 Bevy 可根据新网格重写相同 Aabb；另一图元冲突时仍须回滚第一项。
        world.increment_change_tick();
        world.entity_mut(first).insert(new_bounds);
        world.entity_mut(second).insert(Mesh3d(external.clone()));
        assert!(swap.apply(&mut world, 1).is_err());
        assert!(swap.rollback(&mut world, 1).unwrap());
        assert_eq!(world.get::<Mesh3d>(first).unwrap().0, old);
        assert_eq!(*world.get::<Aabb>(first).unwrap(), old_bounds);
        assert_eq!(world.get::<Mesh3d>(second).unwrap().0, external);
    }

    #[test]
    fn rollback_restores_culling_without_removing_an_external_change() {
        let mut world = World::new();
        let meshes = Assets::<Mesh>::default();
        let old = meshes.reserve_handle();
        let next = meshes.reserve_handle();
        let group = world.spawn(Visibility::Hidden).id();
        let absent = world.spawn((Mesh3d(old.clone()), SkinnedMesh::default(), ChildOf(group))).id();
        let present = world.spawn((Mesh3d(old.clone()), SkinnedMesh::default(), NoFrustumCulling, ChildOf(group))).id();
        let externally_replaced = world.spawn((Mesh3d(old), SkinnedMesh::default(), ChildOf(group))).id();
        let mut swap = GeometrySwap::new(group, 3);
        for entity in [absent, present, externally_replaced] {
            swap.record(&world, entity, next.clone(), Aabb::from_min_max(Vec3::ZERO, Vec3::ONE)).unwrap();
        }
        assert!(swap.apply(&mut world, 3).unwrap());
        assert!(world.get::<NoFrustumCulling>(absent).is_some());
        world.increment_change_tick();
        world.entity_mut(externally_replaced).insert(NoFrustumCulling);
        assert!(swap.rollback(&mut world, 3).unwrap());
        assert!(world.get::<NoFrustumCulling>(absent).is_none());
        assert!(world.get::<NoFrustumCulling>(present).is_some());
        assert!(world.get::<NoFrustumCulling>(externally_replaced).is_some());
    }

    #[test]
    fn changed_skin_or_morph_binding_rejects_a_prepared_swap() {
        let mut world = World::new();
        let meshes = Assets::<Mesh>::default();
        let old = meshes.reserve_handle();
        let next = meshes.reserve_handle();
        let group = world.spawn(Visibility::Hidden).id();
        let joint = world.spawn_empty().id();
        let node = world.spawn_empty().id();
        let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
        let skin = world.spawn((Mesh3d(old.clone()), SkinnedMesh::default(), ChildOf(group))).id();
        let morph_group = world.spawn(Visibility::Hidden).id();
        let morph = world.spawn((Mesh3d(old.clone()), MeshMorphWeights::Reference(node), ChildOf(morph_group))).id();
        let mut skin_swap = GeometrySwap::new(group, 1);
        let mut morph_swap = GeometrySwap::new(morph_group, 1);
        skin_swap.record(&world, skin, next.clone(), bounds).unwrap();
        morph_swap.record(&world, morph, next, bounds).unwrap();

        world.increment_change_tick();
        world.entity_mut(skin).get_mut::<SkinnedMesh>().unwrap().joints.push(joint);
        world.entity_mut(morph).remove::<MeshMorphWeights>();
        assert!(skin_swap.apply(&mut world, 1).is_err());
        assert!(morph_swap.apply(&mut world, 1).is_err());
        assert!(skin_swap.conflicted() && morph_swap.conflicted());
        assert_eq!(world.get::<Mesh3d>(skin).unwrap().0, old);
        assert_eq!(world.get::<Mesh3d>(morph).unwrap().0, old);
    }

    #[test]
    fn single_swap_rechecks_applied_primitive_before_revealing() {
        let mut world = World::new();
        let meshes = Assets::<Mesh>::default();
        let old = meshes.reserve_handle();
        let next = meshes.reserve_handle();
        let group = world.spawn(Visibility::Hidden).id();
        let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
        let entity = world.spawn((Mesh3d(old), bounds, ChildOf(group))).id();
        let mut swap = GeometrySwap::new(group, 1);
        swap.record(&world, entity, next.clone(), bounds).unwrap();
        assert!(swap.verify(&world, true).is_err());
        assert!(swap.apply(&mut world, 1).unwrap());
        assert!(swap.verify(&world, true).is_ok());

        // 换代完成后、组显现前仍可能被外部系统原位改写。
        world.increment_change_tick();
        world.entity_mut(entity).get_mut::<Mesh3d>().unwrap().0 = next;
        assert!(swap.verify(&world, true).is_err());
        assert!(swap.conflicted());
    }

    #[test]
    fn swap_cannot_publish_a_partial_or_unwatched_wide_group() {
        let mut world = World::new();
        let meshes = Assets::<Mesh>::default();
        let old = meshes.reserve_handle();
        let next = meshes.reserve_handle();
        let group = world.spawn(Visibility::Hidden).id();
        let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
        let mut swap = GeometrySwap::new(group, 2);
        for _ in 0..2 {
            let entity = world.spawn((Mesh3d(old.clone()), bounds, ChildOf(group))).id();
            swap.record(&world, entity, next.clone(), bounds).unwrap();
        }
        assert!(!swap.apply(&mut world, 1).unwrap());
        assert!(swap.verify(&world, true).is_err());
        assert!(swap.apply(&mut world, 1).unwrap());
        assert!(swap.verify(&world, true).is_err());
    }

    #[test]
    fn single_swap_rejects_changed_dynamic_culling_before_revealing() {
        let mut world = World::new();
        let meshes = Assets::<Mesh>::default();
        let old = meshes.reserve_handle();
        let next = meshes.reserve_handle();
        let group = world.spawn(Visibility::Hidden).id();
        let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
        let entity = world.spawn((Mesh3d(old), bounds, SkinnedMesh::default(), ChildOf(group))).id();
        let mut swap = GeometrySwap::new(group, 1);
        swap.record(&world, entity, next, bounds).unwrap();
        assert!(swap.apply(&mut world, 1).unwrap());
        assert!(swap.verify(&world, true).is_ok());
        world.entity_mut(entity).remove::<NoFrustumCulling>();
        assert!(swap.verify(&world, true).is_err());
        assert!(swap.conflicted());
    }

    #[test]
    fn single_swap_rejects_a_changed_material_before_revealing() {
        let mut world = World::new();
        let meshes = Assets::<Mesh>::default();
        let materials = Assets::<StandardMaterial>::default();
        let group = world.spawn(Visibility::Hidden).id();
        let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
        let material = materials.reserve_handle();
        let entity = world.spawn((Mesh3d(meshes.reserve_handle()), MeshMaterial3d(material.clone()),
            bounds, ChildOf(group))).id();
        let mut swap = GeometrySwap::new(group, 1);
        swap.record(&world, entity, meshes.reserve_handle(), bounds).unwrap();
        assert!(swap.apply(&mut world, 1).unwrap());
        world.increment_change_tick();
        world.entity_mut(entity).get_mut::<MeshMaterial3d<StandardMaterial>>().unwrap().0 = material;
        assert!(swap.verify(&world, true).is_err());
    }

    #[test]
    fn rollback_keeps_mesh_and_bounds_when_a_binding_was_replaced() {
        let mut world = World::new();
        let meshes = Assets::<Mesh>::default();
        let old = meshes.reserve_handle();
        let next = meshes.reserve_handle();
        let group = world.spawn(Visibility::Hidden).id();
        let first_node = world.spawn_empty().id();
        let other_node = world.spawn_empty().id();
        let old_bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
        let new_bounds = Aabb::from_min_max(-Vec3::ONE, Vec3::ONE * 2.0);
        let morph = world.spawn((Mesh3d(old.clone()), old_bounds,
            MeshMorphWeights::Reference(first_node), ChildOf(group))).id();
        let unchanged = world.spawn((Mesh3d(old.clone()), old_bounds, ChildOf(group))).id();
        let mut swap = GeometrySwap::new(group, 2);
        for entity in [morph, unchanged] { swap.record(&world, entity, next.clone(), new_bounds).unwrap(); }
        assert!(swap.apply(&mut world, 2).unwrap());

        world.increment_change_tick();
        world.entity_mut(morph).insert(MeshMorphWeights::Reference(other_node));
        assert!(swap.rollback(&mut world, 2).unwrap());
        assert!(swap.conflicted());
        assert_eq!(world.get::<Mesh3d>(morph).unwrap().0, next);
        assert_eq!(*world.get::<Aabb>(morph).unwrap(), new_bounds);
        assert_eq!(world.get::<Mesh3d>(unchanged).unwrap().0, old);
        assert_eq!(*world.get::<Aabb>(unchanged).unwrap(), old_bounds);
    }

    #[test]
    fn single_swap_compares_material_values_even_when_ticks_match() {
        for after_apply in [false, true] {
            let mut world = World::new();
            let meshes = Assets::<Mesh>::default();
            let materials = Assets::<StandardMaterial>::default();
            let old = meshes.reserve_handle();
            let next = meshes.reserve_handle();
            let group = world.spawn(Visibility::Hidden).id();
            let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
            let entity = world.spawn((Mesh3d(old.clone()), MeshMaterial3d(materials.reserve_handle()),
                bounds, ChildOf(group))).id();
            let mut swap = GeometrySwap::new(group, 1);
            swap.record(&world, entity, next.clone(), bounds).unwrap();
            assert!(swap.verify(&world, false).is_ok());
            if after_apply { assert!(swap.apply(&mut world, 1).unwrap()); }

            let tick = world.entity(entity).get_ref::<MeshMaterial3d<StandardMaterial>>().unwrap().last_changed();
            let mut material = world.get_mut::<MeshMaterial3d<StandardMaterial>>(entity).unwrap();
            material.0 = materials.reserve_handle();
            material.set_last_changed(tick);
            drop(material);
            assert_eq!(world.entity(entity).get_ref::<MeshMaterial3d<StandardMaterial>>().unwrap().last_changed(), tick);
            if after_apply {
                assert!(swap.verify(&world, true).is_err());
                assert!(swap.rollback(&mut world, 1).unwrap());
                assert_eq!(world.get::<Mesh3d>(entity).unwrap().0, next);
            } else {
                assert!(swap.verify(&world, false).is_err());
                assert!(swap.apply(&mut world, 1).is_err());
                assert_eq!(world.get::<Mesh3d>(entity).unwrap().0, old);
            }
            assert!(swap.conflicted());
        }
    }

    #[test]
    fn single_swap_rejects_skin_mutated_after_record_without_manual_tick_change() {
        let mut world = World::new();
        let meshes = Assets::<Mesh>::default();
        let group = world.spawn(Visibility::Inherited).id();
        let joint = world.spawn_empty().id();
        let replacement = world.spawn_empty().id();
        let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
        let entity = world.spawn((Mesh3d(meshes.reserve_handle()),
            SkinnedMesh { joints: vec![joint], ..default() }, ChildOf(group))).id();
        let mut swap = GeometrySwap::new(group, 1);
        swap.record(&world, entity, meshes.reserve_handle(), bounds).unwrap();
        world.get_mut::<SkinnedMesh>(entity).unwrap().joints[0] = replacement;
        assert!(swap.verify(&world, false).is_err());
        assert_eq!(world.get::<SkinnedMesh>(entity).unwrap().joints[0], replacement);
    }

    #[test]
    fn skin_mutated_by_mesh_insert_observer_cannot_be_claimed() {
        let mut world = World::new();
        let meshes = Assets::<Mesh>::default();
        let next = meshes.reserve_handle();
        let group = world.spawn(Visibility::Hidden).id();
        let joint = world.spawn_empty().id();
        let replacement = world.spawn_empty().id();
        let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
        let entity = world.spawn((Mesh3d(meshes.reserve_handle()),
            SkinnedMesh { joints: vec![joint], ..default() }, ChildOf(group))).id();
        let mut swap = GeometrySwap::new(group, 1);
        swap.record(&world, entity, next.clone(), bounds).unwrap();
        world.add_observer(move |event: On<Insert<Mesh3d>>, mut skins: Query<&mut SkinnedMesh>| {
            if event.event_target() == entity { skins.get_mut(entity).unwrap().joints[0] = replacement; }
        }).flush();

        assert!(swap.apply(&mut world, 1).is_err());
        assert!(swap.rollback(&mut world, 1).unwrap());
        assert!(swap.conflicted());
        assert_eq!(world.get::<SkinnedMesh>(entity).unwrap().joints[0], replacement);
        assert_eq!(world.get::<Mesh3d>(entity).unwrap().0, next);
    }

    #[test]
    fn mesh_insert_observer_cannot_make_a_reparented_group_hidden() {
        let mut world = World::new();
        let meshes = Assets::<Mesh>::default();
        let node = world.spawn_empty().id();
        let other = world.spawn_empty().id();
        let group = world.spawn((NodeSurfaceGroup { node }, Transform::IDENTITY, Visibility::Hidden, ChildOf(node))).id();
        let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
        let primitive = world.spawn((Mesh3d(meshes.reserve_handle()), bounds, ChildOf(group))).id();
        let mut swap = GeometrySwap::for_node(group, node, 1);
        swap.record(&world, primitive, meshes.reserve_handle(), bounds).unwrap();
        world.add_observer(move |event: On<Insert<Mesh3d>>, mut commands: Commands| {
            if event.event_target() == primitive {
                commands.entity(group).insert((ChildOf(other), Visibility::Inherited));
            }
        }).flush();

        assert!(swap.apply(&mut world, 1).is_err());
        assert!(swap.conflicted());
        assert_eq!(world.get::<ChildOf>(group).unwrap().parent(), other);
        assert_eq!(world.get::<Visibility>(group), Some(&Visibility::Inherited));
        assert!(swap.rollback(&mut world, 1).is_err());
    }

    #[test]
    fn mesh_insert_observer_can_replace_bounds_without_being_overwritten() {
        for during_rollback in [false, true] {
            let mut world = World::new();
            let meshes = Assets::<Mesh>::default();
            let old = meshes.reserve_handle();
            let next = meshes.reserve_handle();
            let group = world.spawn(Visibility::Hidden).id();
            let original = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
            let updated = Aabb::from_min_max(-Vec3::ONE, Vec3::ONE);
            let external = Aabb::from_min_max(-Vec3::ONE * 2.0, Vec3::ONE * 2.0);
            let entity = world.spawn((Mesh3d(old.clone()), original, ChildOf(group))).id();
            let mut swap = GeometrySwap::new(group, 1);
            swap.record(&world, entity, next.clone(), updated).unwrap();
            if during_rollback { assert!(swap.apply(&mut world, 1).unwrap()); }
            world.add_observer(move |event: On<Insert<Mesh3d>>, mut bounds: Query<&mut Aabb>| {
                if event.event_target() == entity { *bounds.get_mut(entity).unwrap() = external; }
            }).flush();

            if during_rollback {
                assert!(swap.rollback(&mut world, 1).unwrap());
                assert_eq!(world.get::<Mesh3d>(entity).unwrap().0, old);
            } else {
                assert!(swap.apply(&mut world, 1).is_err());
                assert!(swap.rollback(&mut world, 1).unwrap());
                assert_eq!(world.get::<Mesh3d>(entity).unwrap().0, next);
            }
            assert!(swap.conflicted());
            assert_eq!(*world.get::<Aabb>(entity).unwrap(), external);
        }
    }

    #[test]
    fn mesh_insert_observer_can_despawn_during_swap_or_rollback() {
        for during_rollback in [false, true] {
            let mut world = World::new();
            let meshes = Assets::<Mesh>::default();
            let group = world.spawn(Visibility::Hidden).id();
            let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
            let entity = world.spawn((Mesh3d(meshes.reserve_handle()), bounds, ChildOf(group))).id();
            let mut swap = GeometrySwap::new(group, 1);
            swap.record(&world, entity, meshes.reserve_handle(), bounds).unwrap();
            if during_rollback { assert!(swap.apply(&mut world, 1).unwrap()); }
            world.add_observer(move |event: On<Insert<Mesh3d>>, mut commands: Commands| {
                if event.event_target() == entity { commands.entity(entity).despawn(); }
            }).flush();

            if !during_rollback { assert!(swap.apply(&mut world, 1).is_err()); }
            assert!(swap.rollback(&mut world, 1).unwrap());
            assert!(swap.conflicted());
            assert!(world.get_entity(entity).is_err());
        }
    }

    #[test]
    fn same_tick_skin_identity_changes_are_rejected_without_copying_joint_arrays() {
        for change in 0..4 {
            let mut world = World::new();
            let meshes = Assets::<Mesh>::default();
            let poses = Assets::<SkinnedMeshInverseBindposes>::default();
            let group = world.spawn(Visibility::Inherited).id();
            let first = world.spawn_empty().id();
            let last = world.spawn_empty().id();
            let other = world.spawn_empty().id();
            let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
            let entity = world.spawn((Mesh3d(meshes.reserve_handle()),
                SkinnedMesh { inverse_bindposes: poses.reserve_handle(), joints: vec![first, last] }, ChildOf(group))).id();
            let mut swap = GeometrySwap::new(group, 1);
            swap.record(&world, entity, meshes.reserve_handle(), bounds).unwrap();
            let tick = world.entity(entity).get_ref::<SkinnedMesh>().unwrap().last_changed();
            let mut skin = world.get_mut::<SkinnedMesh>(entity).unwrap();
            match change {
                0 => skin.inverse_bindposes = poses.reserve_handle(),
                1 => skin.joints.push(other),
                2 => skin.joints[0] = other,
                _ => skin.joints[1] = other,
            }
            skin.set_last_changed(tick);
            drop(skin);
            assert!(swap.verify(&world, false).is_err());
            assert!(swap.conflicted());
        }
    }

    #[test]
    fn same_tick_morph_reference_and_inline_render_layer_changes_are_rejected() {
        for change_morph in [false, true] {
            let mut world = World::new();
            let meshes = Assets::<Mesh>::default();
            let group = world.spawn(Visibility::Inherited).id();
            let node = world.spawn_empty().id();
            let other = world.spawn_empty().id();
            let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
            let entity = world.spawn((Mesh3d(meshes.reserve_handle()), RenderLayers::layer(14),
                MeshMorphWeights::Reference(node), ChildOf(group))).id();
            let mut swap = GeometrySwap::new(group, 1);
            swap.record(&world, entity, meshes.reserve_handle(), bounds).unwrap();
            if change_morph {
                let tick = world.entity(entity).get_ref::<MeshMorphWeights>().unwrap().last_changed();
                let mut morph = world.get_mut::<MeshMorphWeights>(entity).unwrap();
                *morph = MeshMorphWeights::Reference(other);
                morph.set_last_changed(tick);
            } else {
                let tick = world.entity(entity).get_ref::<RenderLayers>().unwrap().last_changed();
                let mut layers = world.get_mut::<RenderLayers>(entity).unwrap();
                *layers = RenderLayers::layer(15);
                layers.set_last_changed(tick);
            }
            assert!(swap.verify(&world, false).is_err());
            assert!(swap.conflicted());
        }
    }

    #[test]
    fn multi_primitive_conflict_rolls_back_prior_step_and_keeps_new_binding() {
        let mut world = World::new();
        let meshes = Assets::<Mesh>::default();
        let old = meshes.reserve_handle();
        let next = meshes.reserve_handle();
        let group = world.spawn(Visibility::Hidden).id();
        let node = world.spawn_empty().id();
        let other = world.spawn_empty().id();
        let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
        let first = world.spawn((Mesh3d(old.clone()), bounds, ChildOf(group))).id();
        let second = world.spawn((Mesh3d(old.clone()), bounds,
            MeshMorphWeights::Reference(node), ChildOf(group))).id();
        let mut swap = GeometrySwap::new(group, 2);
        for entity in [first, second] { swap.record(&world, entity, next.clone(), bounds).unwrap(); }
        assert!(!swap.apply(&mut world, 1).unwrap());

        // 模拟下一帧以旧 tick 改写待处理图元，取消时只回滚本事务仍拥有的内容。
        let tick = world.entity(second).get_ref::<MeshMorphWeights>().unwrap().last_changed();
        let mut morph = world.get_mut::<MeshMorphWeights>(second).unwrap();
        *morph = MeshMorphWeights::Reference(other);
        morph.set_last_changed(tick);
        drop(morph);
        assert!(swap.apply(&mut world, 1).is_err());
        assert!(swap.rollback(&mut world, 1).unwrap());
        assert!(swap.conflicted());
        assert_eq!(world.get::<Mesh3d>(first).unwrap().0, old);
        assert_eq!(world.get::<Mesh3d>(second).unwrap().0, old);
        assert!(matches!(world.get::<MeshMorphWeights>(second), Some(MeshMorphWeights::Reference(current)) if *current == other));
    }

    #[test]
    fn mesh_insert_observer_cannot_leave_a_partially_swapped_group_visible() {
        for during_rollback in [false, true] {
            let mut world = World::new();
            let meshes = Assets::<Mesh>::default();
            let group = world.spawn(Visibility::Hidden).id();
            let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
            let entity = world.spawn((Mesh3d(meshes.reserve_handle()), bounds, ChildOf(group))).id();
            let mut swap = GeometrySwap::new(group, 1);
            swap.record(&world, entity, meshes.reserve_handle(), bounds).unwrap();
            if during_rollback { assert!(swap.apply(&mut world, 1).unwrap()); }
            world.add_observer(move |event: On<Insert<Mesh3d>>, mut visible: Query<&mut Visibility>| {
                if event.event_target() == entity { *visible.get_mut(group).unwrap() = Visibility::Inherited; }
            }).flush();

            if !during_rollback { assert!(swap.apply(&mut world, 1).is_err()); }
            assert_eq!(world.get::<Visibility>(group), Some(&Visibility::Hidden));
            assert!(swap.rollback(&mut world, 1).unwrap());
            assert_eq!(world.get::<Visibility>(group), Some(&Visibility::Hidden));
            assert!(swap.conflicted());
        }
    }
}
