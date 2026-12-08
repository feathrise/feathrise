//! 一个节点实例的公共几何换代；来源、历史和显示票据由调用方负责。

use super::{GeometrySwap, NodeSurfaceCandidate, NodeSurfaceGroup, NodeSurfaces, PrimitiveCopy, candidate_asset::MeshCandidateAsset};
use bevy::{camera::primitives::Aabb, mesh::morph::{MAX_MORPH_WEIGHTS, MorphWeights}, prelude::*};

/// 【功能设计】候选逐图元准备，原组隐藏时分帧换代；失败只回滚仍由本次操作拥有的实体。
pub(crate) struct InstanceTransition {
    node: usize,
    entity: Entity,
    cursor: usize,
    group: Option<Entity>,
    primitive: Option<PrimitiveCopy>,
    first: Option<(Handle<Mesh>, Handle<Mesh>)>,
    swap: Option<GeometrySwap>,
    minimum: Vec3,
    maximum: Vec3,
    ready: bool,
    revealed: bool,
    patched: bool,
    rolled_back: bool,
}

impl InstanceTransition {
    pub(crate) fn new(node: usize, entity: Entity) -> Self {
        Self { node, entity, cursor: 0, group: None, primitive: None, first: None, swap: None,
            minimum: Vec3::splat(f32::INFINITY), maximum: Vec3::splat(f32::NEG_INFINITY),
            ready: false, revealed: false, patched: false, rolled_back: false }
    }

    pub(crate) fn ready(&self) -> bool { self.ready }
    pub(crate) fn revealed(&self) -> bool { self.revealed }
    pub(crate) fn patched(&self) -> bool { self.patched }
    pub(crate) fn rolled_back(&self) -> bool { self.rolled_back }
    pub(crate) fn group(&self) -> Option<Entity> { self.group }
    pub(crate) fn take_group(&mut self) -> Option<Entity> { self.group.take() }
    pub(crate) fn bounds(&self) -> (Vec3, Vec3) { (self.minimum, self.maximum) }
    pub(crate) fn conflicted(&self) -> bool { self.swap.as_ref().is_some_and(GeometrySwap::conflicted) }
    pub(crate) fn abandon_missing_node(&mut self) { self.revealed = false; }

    fn owns_original(&self, world: &World, group: Entity) -> bool {
        world.get::<NodeSurfaceGroup>(group).is_some_and(|marker| marker.node == self.entity)
            && world.get::<ChildOf>(group).map(ChildOf::parent) == Some(self.entity)
            && world.get::<Transform>(group) == Some(&Transform::IDENTITY)
    }

    fn owns_candidate(&self, world: &World, group: Entity) -> bool {
        world.get::<NodeSurfaceCandidate>(group).is_some_and(|marker| marker.node == self.entity)
            && world.get::<ChildOf>(group).map(ChildOf::parent) == Some(self.entity)
            && world.get::<Transform>(group) == Some(&Transform::IDENTITY)
    }

    /// 相同候选可供多个场景实例复用；每帧按预算只复制少量绑定和图元。
    pub(crate) fn prepare(&mut self, world: &mut World, base: &NodeSurfaces,
        full: &MeshCandidateAsset, static_asset: Option<&MeshCandidateAsset>, bounds: &[Aabb],
        static_view: bool, budget: usize) -> Result<(), String> {
        if !self.owns_original(world, base.group) { return Err("原表面组已被接管".into()); }
        if self.ready { return Ok(()); }
        let Some((count, _)) = full.primitive(world, self.node, 0)? else { return Ok(()); };
        if !base.accepts_primitive_count(count) || count != bounds.len() {
            return Err("候选图元数量与原节点不一致".into());
        }
        let group = *self.group.get_or_insert_with(|| world.spawn((Name::new("网格历史候选表面"),
            NodeSurfaceCandidate { node: self.entity }, Transform::IDENTITY, Visibility::Hidden,
            ChildOf(self.entity))).id());
        if !self.owns_candidate(world, group) { return Err("候选表面组已被接管".into()); }
        if self.swap.is_none() { self.swap = Some(GeometrySwap::for_node(base.group, self.entity, base.originals.len())); }
        let mut remaining = budget;
        while remaining > 0 && self.cursor < base.originals.len() {
            let index = base.primitive_index(self.cursor).ok_or("原图元索引不连续")?;
            let source = *base.originals.get(&index).ok_or("原节点图元身份不连续")?;
            if self.primitive.is_none() {
                let Some((_, full_mesh)) = full.primitive(world, self.node, index)? else { return Ok(()); };
                let display_mesh = if let Some(asset) = static_asset {
                    let Some((static_count, mesh)) = asset.primitive(world, self.node, index)? else { return Ok(()); };
                    if static_count != count { return Err("基础姿态候选图元数量不一致".into()); }
                    mesh
                } else { full_mesh.clone() };
                let old = world.get::<Mesh3d>(source).ok_or("原图元缺少网格")?.0.clone();
                if self.cursor == 0 { self.first = Some((old, full_mesh.clone())); }
                let bounds = bounds[index];
                self.swap.as_mut().unwrap().record(world, source, full_mesh, bounds)?;
                let transform = world.get::<Transform>(source).copied().unwrap_or(Transform::IDENTITY);
                super::super::model::include_transformed_aabb(&mut self.minimum, &mut self.maximum,
                    &GlobalTransform::from(transform), &bounds);
                self.primitive = Some(PrimitiveCopy::new(world, source, display_mesh, bounds, !static_view)?);
                remaining -= 1;
            }
            if !self.primitive.as_mut().unwrap().advance(world, &mut remaining)? { return Ok(()); }
            self.primitive.take().unwrap().spawn(world, group)?;
            self.cursor += 1;
        }
        self.ready = self.cursor == base.originals.len();
        Ok(())
    }

    /// 同一节点只翻转两个父组，调用方需在同帧核对实例/来源并隐藏旧临时组。
    pub(crate) fn reveal(&mut self, world: &mut World, original: Entity) -> Result<(), String> {
        let group = self.group.ok_or("候选表面已失效")?;
        if !self.ready || !self.owns_original(world, original) || !self.owns_candidate(world, group)
            || world.get::<Visibility>(original).is_none()
            || world.get::<Visibility>(group) != Some(&Visibility::Hidden) {
            return Err("原表面或候选表面尚未就绪".into());
        }
        // 单图元可在显示切换前复核完整来源，避免准备期间外部修改被旧候选遮住。
        if self.swap.as_ref().is_some_and(GeometrySwap::is_single) {
            self.swap.as_mut().unwrap().verify_original_single(world)?;
        }
        *world.get_mut::<Visibility>(original).unwrap() = Visibility::Hidden;
        *world.get_mut::<Visibility>(group).unwrap() = Visibility::Inherited;
        self.revealed = true;
        Ok(())
    }

    pub(crate) fn apply(&mut self, world: &mut World, budget: usize) -> Result<(), String> {
        let group = self.group.ok_or("候选表面已失效")?;
        if !self.owns_candidate(world, group) || world.get::<Visibility>(group) != Some(&Visibility::Inherited) {
            return Err("候选表面在换代期间已被接管".into());
        }
        self.patched = self.swap.as_mut().ok_or("换代事务已失效")?.apply(world, budget)?;
        Ok(())
    }

    pub(crate) fn verify_applied_single(&mut self, world: &World) -> Result<(), String> {
        self.swap.as_mut().ok_or("换代事务已失效")?.verify_applied_single(world)
    }

    pub(crate) fn rollback(&mut self, world: &mut World, budget: usize) -> Result<(), String> {
        self.rolled_back = self.swap.as_mut().ok_or("换代事务已失效")?.rollback(world, budget)?;
        Ok(())
    }

    pub(crate) fn hide_candidate(&mut self, world: &mut World) {
        if let Some(group) = self.group && self.owns_candidate(world, group)
            && let Some(mut visible) = world.get_mut::<Visibility>(group) {
            *visible = Visibility::Hidden;
        }
        self.revealed = false;
    }

    /// 原组已完全换代后保留动态形态权重，再按编辑姿态决定最终可见组。
    pub(crate) fn finish(&mut self, world: &mut World, original: Entity, static_view: bool) -> Result<(), String> {
        let group = self.group.ok_or("候选表面已失效")?;
        if !self.patched || !self.owns_original(world, original) || !self.owns_candidate(world, group)
            || world.get::<Visibility>(original) != Some(&Visibility::Hidden)
            || world.get::<Visibility>(group) != Some(&Visibility::Inherited) {
            return Err("换代尚未完成或表面已失效".into());
        }
        // 单图元在发布帧可完整复核，避免 apply 与 finish 之间被其他系统接管。
        if self.swap.as_ref().is_some_and(GeometrySwap::is_single) {
            self.verify_applied_single(world)?;
        }
        let (old, new) = self.first.as_ref().ok_or("候选没有可用图元")?;
        rebind_morph(world, self.entity, old, new)?;
        *world.get_mut::<Visibility>(original).unwrap() = if static_view { Visibility::Hidden } else { Visibility::Inherited };
        *world.get_mut::<Visibility>(group).unwrap() = if static_view { Visibility::Inherited } else { Visibility::Hidden };
        Ok(())
    }
}

/// 保留当前动态权重，只更新形态键查名所需的首图元身份。
pub(super) fn rebind_morph(world: &mut World, node: Entity, old: &Handle<Mesh>, new: &Handle<Mesh>) -> Result<(), String> {
    let Some(mut weights) = world.get_mut::<MorphWeights>(node) else { return Ok(()); };
    if weights.first_mesh().is_some_and(|mesh| mesh != old) { return Err("形态键网格绑定已改变".into()); }
    // 正常 GLB 由 Bevy 构造并限制权重数量；反射可绕过构造，必须在复制前检查同一上限。
    if weights.weights().len() > MAX_MORPH_WEIGHTS {
        return Err(format!("形态权重数量超过 Bevy 上限 {MAX_MORPH_WEIGHTS}"));
    }
    let replacement = MorphWeights::new(weights.weights().to_vec(), Some(new.clone())).map_err(|error| error.to_string())?;
    // 原位替换仍记录组件变更，但不会触发插入或丢弃观察器破坏正在交接的表面组。
    *weights = replacement;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reflected_excess_morph_weights_are_rejected_before_copying() {
        use bevy::reflect::prelude::Struct;

        let mut world = World::new();
        let meshes = Assets::<Mesh>::default();
        let old = meshes.reserve_handle();
        let new = meshes.reserve_handle();
        let node = world.spawn(MorphWeights::new(vec![0.5], Some(old.clone())).unwrap()).id();
        let mut weights = world.get_mut::<MorphWeights>(node).unwrap();
        weights.field_mut("weights").unwrap().try_downcast_mut::<Vec<f32>>().unwrap()
            .resize(MAX_MORPH_WEIGHTS + 1, 0.5);
        drop(weights);

        assert!(rebind_morph(&mut world, node, &old, &new).is_err());
        let weights = world.get::<MorphWeights>(node).unwrap();
        assert_eq!(weights.weights().len(), MAX_MORPH_WEIGHTS + 1);
        assert!(weights.weights().iter().all(|weight| *weight == 0.5));
        assert_eq!(weights.first_mesh(), Some(&old));
    }

    #[test]
    fn morph_rebind_preserves_live_weights_without_lifecycle_reentry() {
        #[derive(Resource, Default)]
        struct LifecycleCalls(usize);

        let mut world = World::new();
        let meshes = Assets::<Mesh>::default();
        let old = meshes.reserve_handle();
        let new = meshes.reserve_handle();
        let node = world.spawn(MorphWeights::new(vec![0.0, 0.0], Some(old.clone())).unwrap()).id();
        world.init_resource::<LifecycleCalls>();
        world.add_observer(|_: On<Insert<MorphWeights>>, mut calls: ResMut<LifecycleCalls>| calls.0 += 1).flush();
        world.add_observer(|_: On<Discard<MorphWeights>>, mut calls: ResMut<LifecycleCalls>| calls.0 += 1).flush();
        world.get_mut::<MorphWeights>(node).unwrap().weights_mut().copy_from_slice(&[0.25, 0.75]);
        let previous = world.entity(node).get_ref::<MorphWeights>().unwrap().last_changed();
        world.increment_change_tick();

        rebind_morph(&mut world, node, &old, &new).unwrap();
        let weights = world.entity(node).get_ref::<MorphWeights>().unwrap();
        assert_eq!(weights.weights(), &[0.25, 0.75]);
        assert_eq!(weights.first_mesh(), Some(&new));
        assert_ne!(weights.last_changed(), previous);
        assert_eq!(world.resource::<LifecycleCalls>().0, 0);

        // 确认观察器确实已经安装：普通 insert 替换会触发丢弃及插入事件。
        world.entity_mut(node).insert(MorphWeights::new(vec![0.5], Some(new)).unwrap());
        assert_eq!(world.resource::<LifecycleCalls>().0, 2);
    }

    #[test]
    fn single_candidate_keeps_old_surface_visible_if_source_changed_before_reveal() {
        let mut world = World::new();
        let meshes = Assets::<Mesh>::default();
        let node = world.spawn_empty().id();
        let original = world.spawn((NodeSurfaceGroup { node }, Transform::IDENTITY, Visibility::Inherited, ChildOf(node))).id();
        let candidate = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY, Visibility::Hidden, ChildOf(node))).id();
        let source = world.spawn((Mesh3d(meshes.reserve_handle()), Transform::IDENTITY,
            Visibility::Inherited, ChildOf(original))).id();
        let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
        let mut swap = GeometrySwap::new(original, 1);
        swap.record(&world, source, meshes.reserve_handle(), bounds).unwrap();
        let mut transition = InstanceTransition::new(0, node);
        transition.group = Some(candidate);
        transition.swap = Some(swap);
        transition.ready = true;

        world.get_mut::<Transform>(source).unwrap().translation.x = 2.0;
        assert!(transition.reveal(&mut world, original).is_err());
        assert_eq!(world.get::<Visibility>(original), Some(&Visibility::Inherited));
        assert_eq!(world.get::<Visibility>(candidate), Some(&Visibility::Hidden));
        assert!(!transition.revealed());
    }

    #[test]
    fn history_does_not_reveal_or_hide_a_reparented_surface() {
        for reparent_candidate in [false, true] {
            let mut world = World::new();
            let meshes = Assets::<Mesh>::default();
            let node = world.spawn_empty().id();
            let other = world.spawn_empty().id();
            let original = world.spawn((NodeSurfaceGroup { node }, Transform::IDENTITY, Visibility::Inherited, ChildOf(node))).id();
            let candidate = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY, Visibility::Hidden, ChildOf(node))).id();
            let source = world.spawn((Mesh3d(meshes.reserve_handle()), ChildOf(original))).id();
            let mut swap = GeometrySwap::for_node(original, node, 1);
            swap.record(&world, source, meshes.reserve_handle(), Aabb::from_min_max(Vec3::ZERO, Vec3::ONE)).unwrap();
            let mut transition = InstanceTransition::new(0, node);
            transition.group = Some(candidate);
            transition.swap = Some(swap);
            transition.ready = true;
            let changed = if reparent_candidate { candidate } else { original };
            world.entity_mut(changed).insert(ChildOf(other));

            assert!(transition.reveal(&mut world, original).is_err());
            assert_eq!(world.get::<Visibility>(original), Some(&Visibility::Inherited));
            assert_eq!(world.get::<Visibility>(candidate), Some(&Visibility::Hidden));
            if reparent_candidate {
                world.entity_mut(candidate).insert(Visibility::Inherited);
                transition.hide_candidate(&mut world);
                assert_eq!(world.get::<Visibility>(candidate), Some(&Visibility::Inherited));
            }
        }
    }
}
