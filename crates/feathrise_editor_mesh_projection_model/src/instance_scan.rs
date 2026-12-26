//! 场景来源适配：按预算捕获实例中的真实节点与图元，不建立另一套显示组。

use std::collections::{BTreeMap, BTreeSet, LinkedList};
use bevy::{camera::{primitives::Aabb, visibility::{DynamicSkinnedMeshBounds, NoFrustumCulling, RenderLayers}},
    ecs::{change_detection::{DetectChanges, Tick}, component::ComponentId},
    ecs::storage::SparseSetIndex,
    mesh::{morph::MeshMorphWeights, skinning::SkinnedMesh}, prelude::*,
    world_serialization::{InstanceId, WorldAsset, WorldInstanceSpawner}};
use bevy::ecs::entity_disabling::Disabled;
use feathrise_editor_animation_model::types::{EmbeddedNodeIndex, EmbeddedPrimitive};
use feathrise_scene_core::placement::ScenePlacementPrimitiveVisual;
use feathrise_scene_content::SceneMeshMaterials;
use crate::NodeSurfaces;

use super::components::SceneMember;
use feathrise_editor_core::retirement::AuthoringRetirement;
/// 节点地址沿用 SDK 登记的唯一索引，不能用普通节点标签或树中位置推断。
pub fn authored_scene_node(asset: &WorldAsset, node: usize) -> Option<Entity> {
    feathrise_scene_content::gltf_source::EmbeddedSceneRestPose::from_asset(asset)?.source_node(node)
}

/// 同源多个摆放共享源 World，但实例化后的 Scene0 根一定不同。
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct SceneInstance {
    source_world: usize,
    root: Entity,
}

impl SceneInstance {
    pub fn current(world: &World, source: &WorldAsset, id: InstanceId, parent: Entity) -> Option<Self> {
        let spawner = world.get_resource::<WorldInstanceSpawner>()?;
        // 实例目录给出一个真实成员即可确定该次映射的场景根，无须每帧遍历整棵实例树。
        let first = spawner.iter_instance_entities(id).next()?;
        let root = world.get::<SceneMember>(first)?.root;
        let identity = Self { source_world: source.world.id().sparse_set_index(), root };
        identity.source(world, first)?;
        identity.source(world, root)?;
        (world.get::<ChildOf>(root)?.parent() == parent).then_some(identity)
    }

    pub fn source(&self, world: &World, entity: Entity) -> Option<Entity> {
        let member = world.get::<SceneMember>(entity)?;
        (member.source_world == self.source_world && member.root == self.root
            && member.mapped == Some(entity)).then_some(member.source)
    }
}

/// 场景任务创建时确定监听归属。扫描、换代和退役都随同一任务传递，重入事件不能切换写权。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneWatch { Foreground, Background }

/// 场景前台、同源后台、权重预览和独立历史各持有自己的来源票据；写权不能替其他槽豁免。
#[derive(Resource, Default)]
pub struct HierarchyWatch {
    foreground: WatchState,
    background: WatchState,
    weight: Option<(WeightHierarchyTicket, WatchState)>,
    next_weight_ticket: u64,
    model_history: Option<(ModelHierarchyTicket, WatchState)>,
    next_model_history_ticket: u64,
}

/// 权重预览严格串行；旧根恢复完成并释放后，新一代才可认领这个槽。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WeightHierarchyTicket(u64);

/// 独立 GLB 历史同样需要父链证明，但不能抢占权重预览的恢复槽。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelHierarchyTicket(u64);

/// 扫描期间登记当前路径，命中节点后保留其祖先；换父级立即撤销该槽认领。
#[derive(Default)]
pub struct WatchState {
    // 固定大小的树节点分裂随路径推进，逐帧登记不会因哈希表扩容而重排整批实例。
    ancestors: BTreeMap<Entity, usize>,
    primitives: BTreeSet<Entity>,
    primitive_parents: BTreeSet<Entity>,
    // 仅权重槽记录自身被换父/停用的已登记实体；不相干分支仍可逐路径恢复。
    changed: BTreeSet<Entity>,
    invalidated: bool,
    invalidations: u64,
    owned_write: Option<OwnedPrimitiveWrite>,
}

/// 只豁免当前单图元换代实际会写入的组件，各组件最多一次；重入写入仍撤销证明。
struct OwnedPrimitiveWrite {
    entity: Entity,
    insert: [Option<ComponentId>; 3],
    remove: [Option<ComponentId>; 2],
}

impl HierarchyWatch {
    pub fn model_slot(&mut self) -> Option<&mut WatchState> {
        self.model_history.as_mut().map(|(_, state)| state)
    }

    pub fn weight_slot(&mut self) -> Option<&mut WatchState> {
        self.weight.as_mut().map(|(_, state)| state)
    }

    pub fn scene(&self, slot: SceneWatch) -> &WatchState {
        match slot { SceneWatch::Foreground => &self.foreground, SceneWatch::Background => &self.background }
    }

    pub fn scene_mut(&mut self, slot: SceneWatch) -> &mut WatchState {
        match slot { SceneWatch::Foreground => &mut self.foreground, SceneWatch::Background => &mut self.background }
    }

    pub fn begin_weight(&mut self) -> Option<WeightHierarchyTicket> {
        if self.weight.is_some() { return None; }
        self.next_weight_ticket = self.next_weight_ticket.wrapping_add(1).max(1);
        let ticket = WeightHierarchyTicket(self.next_weight_ticket);
        self.weight = Some((ticket, WatchState::default()));
        Some(ticket)
    }

    pub fn begin_model_history(&mut self) -> Option<ModelHierarchyTicket> {
        if self.model_history.is_some() { return None; }
        self.next_model_history_ticket = self.next_model_history_ticket.wrapping_add(1).max(1);
        let ticket = ModelHierarchyTicket(self.next_model_history_ticket);
        self.model_history = Some((ticket, WatchState::default()));
        Some(ticket)
    }

    /// 先登记再读取父级；重复访问说明父链形成环，不能认领该实例。
    pub fn watch_model_ancestor(&mut self, ticket: ModelHierarchyTicket, entity: Entity) -> bool {
        let Some((_, state)) = self.model_history.as_mut().filter(|(current, state)|
            *current == ticket && !state.invalidated && !state.ancestors.contains_key(&entity)) else { return false; };
        state.watch(entity);
        true
    }

    pub fn model_history_current(&self, ticket: ModelHierarchyTicket) -> bool {
        self.model_history.as_ref().is_some_and(|(current, state)| *current == ticket && !state.invalidated)
    }

    pub fn take_model_history(&mut self, ticket: ModelHierarchyTicket) -> Option<WatchState> {
        (self.model_history.as_ref()?.0 == ticket).then(|| self.model_history.take().unwrap().1)
    }

    fn weight_mut(&mut self, ticket: WeightHierarchyTicket) -> Option<&mut WatchState> {
        self.weight.as_mut().filter(|(current, state)| *current == ticket && !state.invalidated)
            .map(|(_, state)| state)
    }

    /// 在读取父链前逐个登记；无效或已换代的票据不能继续认领节点。
    pub fn watch_weight_ancestor(&mut self, ticket: WeightHierarchyTicket, entity: Entity) -> bool {
        let Some(state) = self.weight_mut(ticket) else { return false; };
        state.watch(entity);
        true
    }

    #[cfg(any(test, feature = "test-support"))]
    /// 多个目标共用祖先时按引用次数归还，其他目标仍受保护。
    pub fn unwatch_weight_ancestor(&mut self, ticket: WeightHierarchyTicket, entity: Entity) -> bool {
        let Some(state) = self.weight_mut(ticket) else { return false; };
        state.unwatch(entity);
        true
    }

    /// 图元换父和驻留停放影响来源；权重自身写 Mesh/材质不改变父链证明。
    pub fn watch_weight_primitive(&mut self, ticket: WeightHierarchyTicket, entity: Entity) -> bool {
        let Some(state) = self.weight_mut(ticket) else { return false; };
        state.watch_surface(entity);
        true
    }

    /// O(1) 核对同一代订阅；只证明登记过的层级，没有替代姿态或资产版本。
    pub fn weight_current(&self, ticket: WeightHierarchyTicket) -> bool {
        self.weight.as_ref().is_some_and(|(current, state)| *current == ticket && !state.invalidated)
    }

    /// 失效后仍可读取 revision，分帧验证路径与延迟执行之间的任何新事件都会改变它。
    pub fn weight_revision(&self, ticket: WeightHierarchyTicket) -> Option<u64> {
        self.weight.as_ref().filter(|(current, _)| *current == ticket).map(|(_, state)| state.invalidations)
    }

    /// 仅证明本实体曾被登记且自身未换父/停用；调用方还须逐项核对实际父链直至旧根。
    pub fn weight_node_unchanged(&self, ticket: WeightHierarchyTicket, entity: Entity) -> bool {
        self.weight.as_ref().is_some_and(|(current, state)| *current == ticket
            && (state.ancestors.contains_key(&entity) || state.primitives.contains(&entity))
            && !state.changed.contains(&entity))
    }

    pub fn take_weight(&mut self, ticket: WeightHierarchyTicket) -> Option<WatchState> {
        (self.weight.as_ref()?.0 == ticket).then(|| self.weight.take().unwrap().1)
    }
}

impl WatchState {
    pub fn watches(&self, entity: Entity) -> bool { self.ancestors.contains_key(&entity) }

    #[cfg(feature = "test-support")]
    pub fn writing(&self) -> bool { self.owned_write.is_some() }

    pub fn watch(&mut self, entity: Entity) { *self.ancestors.entry(entity).or_default() += 1; }

    pub fn unwatch(&mut self, entity: Entity) {
        let Some(count) = self.ancestors.get_mut(&entity) else { return; };
        *count -= 1;
        if *count == 0 { self.ancestors.remove(&entity); }
    }

    pub fn watch_primitive(&mut self, entity: Entity) { self.primitives.insert(entity); }

    /// 已认领的图元需持续监视换父，受控包装另走单图元写权。
    pub fn watch_surface(&mut self, entity: Entity) {
        self.watch_primitive(entity);
        self.primitive_parents.insert(entity);
    }

    #[cfg(feature = "test-support")]
    pub fn watched(&self) -> (&BTreeMap<Entity, usize>, &BTreeSet<Entity>) {
        (&self.ancestors, &self.primitives)
    }

    pub fn invalidate(&mut self) {
        self.invalidated = true;
        self.invalidations = self.invalidations.wrapping_add(1);
    }

    pub fn primitive_event(&mut self, entity: Entity, components: &[ComponentId], inserted: bool) {
        if !self.primitives.contains(&entity) { return; }
        let Some(write) = self.owned_write.as_mut().filter(|write| write.entity == entity) else {
            self.invalidate();
            return;
        };
        let remaining = if inserted { &mut write.insert[..] } else { &mut write.remove[..] };
        for component in components {
            let Some(slot) = remaining.iter_mut().find(|slot| **slot == Some(*component)) else {
                self.invalidated = true;
                self.invalidations = self.invalidations.wrapping_add(1);
                return;
            };
            *slot = None;
        }
    }

    pub fn parent_event(&mut self, entity: Entity, components: &[ComponentId], inserted: bool) {
        if self.ancestors.contains_key(&entity) { self.invalidate(); }
        else if self.primitive_parents.contains(&entity) { self.primitive_event(entity, components, inserted); }
    }

    pub fn disabled_event(&mut self, entity: Entity) {
        if self.ancestors.contains_key(&entity) || self.primitives.contains(&entity) { self.invalidate(); }
    }

    pub fn record_weight_change(&mut self, entity: Entity) -> bool {
        if !self.ancestors.contains_key(&entity) && !self.primitives.contains(&entity) { return false; }
        self.changed.insert(entity);
        true
    }

    pub fn invalidated(&self) -> bool { self.invalidated }

    /// 大批索引由调用方交后台析构；不能在输入帧同步清空。
    pub fn retire(&mut self) -> Self { std::mem::take(self) }
}

/// 独占 World 期间界定本次换代写权；调用者仍须在写前后完整复核单图元与资产。
pub fn with_owned_primitive_write<T>(world: &mut World, slot: SceneWatch, entity: Entity,
    write: impl FnOnce(&mut World) -> Result<T, String>) -> Result<T, String> {
    use bevy::camera::primitives::Aabb;
    let mesh = world.register_component::<Mesh3d>();
    let bounds = world.register_component::<Aabb>();
    let culling = world.register_component::<NoFrustumCulling>();
    let allowed = OwnedPrimitiveWrite { entity,
        insert: [Some(mesh), Some(bounds), Some(culling)], remove: [Some(bounds), Some(culling)] };
    with_owned_write(world, slot, allowed, false, write)
}

/// 单图元包装和恢复只允许一次换父；恢复阶段即使已有旧冲突也不能忽略新的重入。
pub fn with_owned_primitive_reparent<T>(world: &mut World, slot: SceneWatch, entity: Entity, restoring: bool,
    write: impl FnOnce(&mut World) -> Result<T, String>) -> Result<T, String> {
    let parent = world.register_component::<ChildOf>();
    let allowed = OwnedPrimitiveWrite { entity,
        insert: [Some(parent), None, None], remove: [Some(parent), None] };
    with_owned_write(world, slot, allowed, restoring, write)
}

fn with_owned_write<T>(world: &mut World, slot: SceneWatch, allowed: OwnedPrimitiveWrite, restoring: bool,
    write: impl FnOnce(&mut World) -> Result<T, String>) -> Result<T, String> {
    let before = {
        let watch = world.resource_mut::<HierarchyWatch>().into_inner().scene_mut(slot);
        if watch.invalidated && !restoring || watch.owned_write.is_some() || !watch.primitives.contains(&allowed.entity) {
            return Err("场景图元写入凭据已失效".into());
        }
        let before = watch.invalidations;
        watch.owned_write = Some(allowed);
        before
    };
    let result = write(world);
    let watch = world.resource_mut::<HierarchyWatch>().into_inner().scene_mut(slot);
    watch.owned_write = None;
    if watch.invalidations != before { return Err("场景图元在换代期间被其他操作修改".into()); }
    result
}

/// 前台和后台共用一组生命周期观察器，最后一个槽释放后才卸载。
#[derive(Resource)]
pub struct PrimitiveWatchOwners {
    pub users: usize,
    observers: Option<[Entity; 4]>,
    install: fn(&mut World) -> [Entity; 4],
}

impl PrimitiveWatchOwners {
    #[cfg(feature = "test-support")]
    pub fn observers(&self) -> Option<[Entity; 4]> { self.observers }

    pub fn new(install: fn(&mut World) -> [Entity; 4]) -> Self {
        Self { users: 0, observers: None, install }
    }
}

pub fn acquire_primitive_watch(world: &mut World) {
    world.resource_scope(|world, mut owners: Mut<PrimitiveWatchOwners>| {
        if owners.users == 0 { owners.observers = Some((owners.install)(world)); }
        owners.users += 1;
    });
}

pub fn release_primitive_watch(world: &mut World) {
    world.resource_scope(|world, mut owners: Mut<PrimitiveWatchOwners>| {
        owners.users = owners.users.saturating_sub(1);
        if owners.users == 0 && let Some(observers) = owners.observers.take() {
            for entity in observers { world.despawn(entity); }
        }
    });
}

/// 权重预览与场景工作槽共用观察器；旧根仍在恢复时不能让新一代抢占其父链票据。
pub fn begin_weight_hierarchy_watch(world: &mut World) -> Option<WeightHierarchyTicket> {
    let ticket = world.resource_mut::<HierarchyWatch>().begin_weight()?;
    acquire_primitive_watch(world);
    Some(ticket)
}

/// 恢复完成后才释放观察器，变长祖先索引交既有后台退休队列，迟到票据不能关闭新一代。
pub fn end_weight_hierarchy_watch(world: &mut World, ticket: WeightHierarchyTicket) -> bool {
    let Some(watch) = world.resource_mut::<HierarchyWatch>().take_weight(ticket) else { return false; };
    release_primitive_watch(world);
    world.resource_mut::<AuthoringRetirement>().push(watch);
    true
}

/// 历史重验只登记原节点父链；观察器与场景、权重共用并按引用次数释放。
pub fn begin_model_hierarchy_watch(world: &mut World) -> Option<ModelHierarchyTicket> {
    let ticket = world.get_resource_mut::<HierarchyWatch>()?.begin_model_history()?;
    acquire_primitive_watch(world);
    Some(ticket)
}

pub fn end_model_hierarchy_watch(world: &mut World, ticket: ModelHierarchyTicket) -> bool {
    let Some(watch) = world.resource_mut::<HierarchyWatch>().take_model_history(ticket) else { return false; };
    release_primitive_watch(world);
    world.resource_mut::<AuthoringRetirement>().push(watch);
    true
}

/// 只有已完整发布的多图元作者预览会登记这个地址。正式实例和独立图元仍直接挂在源节点下。
#[derive(Component, Clone, Copy)]
pub struct PublishedMeshGroup(pub Entity);

impl PublishedMeshGroup {
    pub fn parent(world: &World, node: Entity) -> Option<Entity> {
        let Some(&Self(group)) = world.get::<Self>(node) else { return Some(node); };
        (world.get::<crate::NodeSurfaceGroup>(group).is_some_and(|owner| owner.node == node)
            && world.get::<ChildOf>(group).map(ChildOf::parent) == Some(node)
            && world.get::<Transform>(group) == Some(&Transform::IDENTITY)
            && world.get::<Disabled>(group).is_none()).then_some(group)
    }
}

#[derive(Clone, Copy)]
pub enum NodeKind {
    Embedded,
    // 主场景运行时以摆放根承载源节点姿态，直接子图元不携带 EmbeddedNodeIndex。
    Direct { node: usize, primitive: usize },
    DirectMesh { node: usize },
}

#[derive(Clone, Copy)]
pub enum PrimitiveMarker {
    Embedded(Tick),
    Direct(Tick),
    DirectMesh { visual: Tick, embedded: Tick },
}

/// 这里只冻结实例映射；来源版本、材质、骨架及显示权仍由采用者另行核验。
#[derive(Clone)]
pub struct CapturedPrimitive {
    pub entity: Entity,
    pub index: usize,
    pub material_index: Option<usize>,
    pub inverted: bool,
    pub mesh: Handle<Mesh>,
    pub material: Handle<StandardMaterial>,
    pub mesh_tick: Tick,
    pub material_tick: Tick,
    marker: PrimitiveMarker,
    parent_tick: Tick,
    transform: Option<Transform>,
    visibility: Option<Visibility>,
    layers: Option<RenderLayers>,
    bounds: Option<Aabb>,
    transform_tick: Option<Tick>,
    visibility_tick: Option<Tick>,
    layers_tick: Option<Tick>,
    no_culling_tick: Option<Tick>,
    dynamic_bounds_tick: Option<Tick>,
    no_shadow_tick: Option<Tick>,
    no_receive_tick: Option<Tick>,
}

pub struct CapturedNode {
    pub root: Entity,
    pub entity: Entity,
    pub world: Mat4,
    pub primitives: BTreeMap<usize, CapturedPrimitive>,
    pub source_primitive_count: usize,
    pub kind: NodeKind,
    pub children_tick: Option<Tick>,
}

impl CapturedNode {
    /// 认领前重新核对节点与姿态；图元和根证据各自按预算校验。
    pub fn matches(&self, world: &World, target: usize) -> bool {
        let Ok(entity) = world.get_entity(self.entity) else { return false; };
        self.matches_pose(world, target)
            && entity.get_ref::<Children>().map(|children| children.last_changed()) == self.children_tick
    }

    pub fn matches_pose(&self, world: &World, target: usize) -> bool {
        world.get::<Disabled>(self.entity).is_none() && (match self.kind {
            NodeKind::Embedded => world.get::<EmbeddedNodeIndex>(self.entity).is_some_and(|node| node.0 == target),
            NodeKind::Direct { node, .. } | NodeKind::DirectMesh { node } => self.entity == self.root && node == target,
        })
            && world.get::<GlobalTransform>(self.entity).is_some_and(|transform| transform.to_matrix() == self.world)
    }

    pub fn direct_primitive(&self) -> Option<(Entity, usize)> {
        let NodeKind::Direct { primitive, .. } = self.kind else { return None; };
        self.primitives.get(&primitive).map(|value| (value.entity, primitive))
    }
}

impl CapturedPrimitive {
    /// 抓取一次实体快照，后续几何比较和回交按同一字段集合核验。
    pub fn capture(entity: EntityRef, index: usize, material_index: Option<usize>, inverted: bool,
        marker: PrimitiveMarker) -> Result<Self, String> {
        let mesh = entity.get_ref::<Mesh3d>().ok_or("实例图元缺少网格")?;
        let material = entity.get_ref::<MeshMaterial3d<StandardMaterial>>().ok_or("实例图元缺少材质")?;
        let parent = entity.get_ref::<ChildOf>().ok_or("实例图元缺少父节点")?;
        Ok(Self { entity: entity.id(), index,
            material_index, inverted,
            mesh: mesh.0.clone(), material: material.0.clone(), mesh_tick: mesh.last_changed(),
            material_tick: material.last_changed(), marker, parent_tick: parent.last_changed(),
            transform: entity.get::<Transform>().copied(),
            visibility: entity.get::<Visibility>().copied(),
            layers: entity.get::<RenderLayers>().cloned(),
            bounds: entity.get::<Aabb>().copied(),
            transform_tick: entity.get_ref::<Transform>().map(|value| value.last_changed()),
            visibility_tick: entity.get_ref::<Visibility>().map(|value| value.last_changed()),
            layers_tick: entity.get_ref::<RenderLayers>().map(|value| value.last_changed()),
            no_culling_tick: entity.get_ref::<NoFrustumCulling>().map(|value| value.last_changed()),
            dynamic_bounds_tick: entity.get_ref::<DynamicSkinnedMeshBounds>().map(|value| value.last_changed()),
            no_shadow_tick: entity.get_ref::<bevy::light::NotShadowCaster>().map(|value| value.last_changed()),
            no_receive_tick: entity.get_ref::<bevy::light::NotShadowReceiver>().map(|value| value.last_changed()) })
    }

    /// 几何由公共换代事务写回后，同一真实图元继续提供来源凭据；材质和姿态仍沿用原捕获。
    pub fn accept_written_mesh(&mut self, world: &World, mesh: &Handle<Mesh>, bounds: Aabb) -> Result<(), String> {
        let entity = world.get_entity(self.entity).map_err(|_| "场景图元在写回后已失效")?;
        let current = entity.get_ref::<Mesh3d>().ok_or("场景图元在写回后缺少网格")?;
        if current.0 != *mesh || entity.get::<Aabb>() != Some(&bounds) {
            return Err("场景图元在写回后已被其他操作修改".into());
        }
        self.mesh = mesh.clone();
        self.mesh_tick = current.last_changed();
        self.bounds = Some(bounds);
        Ok(())
    }

    pub fn matches(&self, world: &World, node: Entity) -> bool {
        let parent = if matches!(self.marker, PrimitiveMarker::DirectMesh { .. }) {
            let Some(parent) = PublishedMeshGroup::parent(world, node) else { return false; };
            parent
        } else { node };
        self.matches_parent(world, parent, true, None)
    }

    /// 加载材质时 Bevy 可能重新标记原 Mesh3d，包围盒也可能晚于图元生成。
    /// 仅允许重新扫描，绝不凭更新后的时间戳直接发布旧比较结果。
    pub fn can_recapture(&self, world: &World, node: Entity) -> bool {
        let Ok(entity) = world.get_entity(self.entity) else { return false; };
        let Some(mesh) = entity.get_ref::<Mesh3d>() else { return false; };
        let Some(material) = entity.get_ref::<MeshMaterial3d<StandardMaterial>>() else { return false; };
        let mut refreshed = self.clone();
        refreshed.mesh_tick = mesh.last_changed();
        refreshed.material_tick = material.last_changed();
        if refreshed.bounds.is_none() { refreshed.bounds = entity.get::<Aabb>().copied(); }
        refreshed.matches(world, node)
    }

    pub fn matches_wrapped(&self, world: &World, surfaces: &NodeSurfaces) -> bool {
        surfaces.primitive_group(world, self.entity)
            .is_some_and(|parent| self.matches_parent(world, parent, false, Some(surfaces)))
    }

    fn matches_parent(&self, world: &World, parent: Entity, original: bool, surfaces: Option<&NodeSurfaces>) -> bool {
        let Ok(entity) = world.get_entity(self.entity) else { return false; };
        if entity.contains::<Disabled>() { return false; }
        // 原本 Visible 的图元由公共表面组持有临时写权，比较时还原来源状态及代次。
        let visibility = if let Some(surfaces) = surfaces {
            let Some(visibility) = surfaces.source_visibility(world, self.entity) else { return false; };
            visibility
        } else {
            (entity.get::<Visibility>().copied(), entity.get_ref::<Visibility>().map(|value| value.last_changed()))
        };
        entity.get_ref::<ChildOf>().is_some_and(|value| value.parent() == parent && (!original || value.last_changed() == self.parent_tick))
            && match self.marker {
                PrimitiveMarker::Embedded(tick) => entity.get_ref::<EmbeddedPrimitive>().is_some_and(|marker|
                    marker.last_changed() == tick && marker.index == self.index
                        && marker.material == self.material_index && marker.inverted == self.inverted),
                PrimitiveMarker::Direct(tick) => entity.get_ref::<ScenePlacementPrimitiveVisual>()
                    .is_some_and(|marker| marker.last_changed() == tick),
                PrimitiveMarker::DirectMesh { visual, embedded } =>
                    entity.get_ref::<ScenePlacementPrimitiveVisual>().is_some_and(|marker| marker.last_changed() == visual)
                        && entity.get_ref::<EmbeddedPrimitive>().is_some_and(|marker|
                            marker.last_changed() == embedded && marker.index == self.index
                                && marker.material == self.material_index && marker.inverted == self.inverted),
            }
            && entity.get_ref::<Mesh3d>().is_some_and(|mesh| mesh.0 == self.mesh && mesh.last_changed() == self.mesh_tick)
            && entity.get_ref::<MeshMaterial3d<StandardMaterial>>().is_some_and(|material|
                material.0 == self.material && material.last_changed() == self.material_tick)
            // 同一 tick 内的观察器也能原位修改组件，必须连同实际值一起核对。
            && entity.get::<Transform>() == self.transform.as_ref()
            && visibility.0 == self.visibility
            && entity.get::<RenderLayers>() == self.layers.as_ref()
            && entity.get::<Aabb>() == self.bounds.as_ref()
            && entity.get_ref::<Transform>().map(|value| value.last_changed()) == self.transform_tick
            && visibility.1 == self.visibility_tick
            && entity.get_ref::<RenderLayers>().map(|value| value.last_changed()) == self.layers_tick
            && entity.get_ref::<NoFrustumCulling>().map(|value| value.last_changed()) == self.no_culling_tick
            && entity.get_ref::<DynamicSkinnedMeshBounds>().map(|value| value.last_changed()) == self.dynamic_bounds_tick
            && entity.get_ref::<bevy::light::NotShadowCaster>().map(|value| value.last_changed()) == self.no_shadow_tick
            && entity.get_ref::<bevy::light::NotShadowReceiver>().map(|value| value.last_changed()) == self.no_receive_tick
            && !entity.contains::<SkinnedMesh>() && !entity.contains::<MeshMorphWeights>()
    }
}

pub struct Frame {
    pub entity: Entity,
    pub visited: bool,
    pub next_child: usize,
    pub children_tick: Option<Tick>,
    // 命中前已在栈上的帧才是目标祖先；后续访问的兄弟和图元无需长期登记。
    pub may_be_ancestor: bool,
}

/// 图元是源节点的直接子级；深层节点使用可暂停的栈，每次只检查有限实体。
pub struct InstanceNodeScan {
    pub watch: SceneWatch,
    pub root: Entity,
    pub target: usize,
    pub expected_primitives: usize,
    pub kind: NodeKind,
    pub direct_materials: Option<SceneMeshMaterials>,
    pub stack: LinkedList<Frame>,
    pub node: Option<(Entity, Mat4, Option<Tick>)>,
    pub primitives: BTreeMap<usize, CapturedPrimitive>,
}

impl InstanceNodeScan {
    pub fn advance(&mut self, world: &mut World, budget: usize) -> Result<Option<CapturedNode>, String> {
        (world.resource::<crate::MeshProjection>().scan)(self, world, budget)
    }

    pub fn new(watch: SceneWatch, root: Entity, target: usize, expected_primitives: usize) -> Self {
        Self::new_with(watch, root, target, expected_primitives, NodeKind::Embedded)
    }

    /// 直接图元的源节点与索引由主场景的不可变索引提供；扫描仍复用同一有界遍历。
    pub fn new_direct(watch: SceneWatch, root: Entity, target: usize, primitive: usize, expected_primitives: usize) -> Self {
        Self::new_with(watch, root, target, expected_primitives, NodeKind::Direct { node: target, primitive })
    }

    /// 主场景完整 Mesh 挂在摆放根或其已发布组下，图元索引和材质均来自正式实例标记。
    pub fn new_direct_mesh(watch: SceneWatch, root: Entity, target: usize, expected_primitives: usize,
        materials: SceneMeshMaterials) -> Self {
        let mut scan = Self::new_with(watch, root, target, expected_primitives, NodeKind::DirectMesh { node: target });
        scan.direct_materials = Some(materials);
        scan
    }

    fn new_with(watch: SceneWatch, root: Entity, target: usize, expected_primitives: usize, kind: NodeKind) -> Self {
        let mut stack = LinkedList::new();
        stack.push_back(Frame { entity: root, visited: false, next_child: 0, children_tick: None,
            may_be_ancestor: true });
        Self { watch, root, target, expected_primitives, kind, direct_materials: None, stack, node: None, primitives: BTreeMap::new() }
    }
}
