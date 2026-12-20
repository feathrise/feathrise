//! 场景来源适配：按预算捕获实例中的真实节点与图元，不建立另一套显示组。

use std::collections::{BTreeMap, BTreeSet, LinkedList};
use bevy::{asset::LoadContext, camera::{primitives::Aabb, visibility::{DynamicSkinnedMeshBounds, NoFrustumCulling, RenderLayers}},
    ecs::{change_detection::{DetectChanges, Tick}, component::ComponentId},
    ecs::storage::SparseSetIndex,
    gltf::{extensions::{ErasedGltfExtensionHandler, GltfExtensionHandler, GltfExtensionHandlers}, gltf},
    mesh::{morph::MeshMorphWeights, skinning::SkinnedMesh}, prelude::*,
    world_serialization::{InstanceId, WorldAsset, WorldInstanceSpawner}};
use bevy::ecs::entity_disabling::Disabled;
use feathrise_editor_animation_model::types::{EmbeddedNodeIndex, EmbeddedPrimitive};
use feathrise_scene::ScenePlacementPrimitiveVisual;
use feathrise_scene_content::SceneMeshMaterials;
use crate::ui::mesh_projection::NodeSurfaces;

use super::components::SceneMember;
use crate::authoring::AuthoringRetirement;

/// 标准 Bevy 只公开实例成员迭代器。在加载线程登记源实体，实例化时由 WorldAsset 的真实映射填写目标。
struct RecordSceneMembers;

impl GltfExtensionHandler for RecordSceneMembers {
    fn dyn_clone(&self) -> Box<dyn ErasedGltfExtensionHandler> { Box::new(Self) }

    fn on_scene_completed(&mut self, _: &mut LoadContext<'_>, scene: &gltf::Scene, root: Entity, world: &mut World) {
        if scene.index() != 0 { return; }
        let source_world = world.id().sparse_set_index();
        let entities = world.query::<Entity>().iter(world).collect::<Vec<_>>();
        world.insert_batch(entities.into_iter().map(|source| (source, SceneMember {
            source_world, source, root, mapped: None,
        })));
    }
}

impl Plugin for RecordSceneMembers {
    fn build(&self, app: &mut App) {
        app.init_resource::<GltfExtensionHandlers>().register_type::<SceneMember>();
        app.world().resource::<GltfExtensionHandlers>().0.try_write()
            .expect("加载前登记 GLB 实例来源").push(Box::new(RecordSceneMembers));
    }
}

pub(crate) fn install_instance_origins(app: &mut App) {
    if !app.is_plugin_added::<RecordSceneMembers>() { app.add_plugins(RecordSceneMembers); }
}

/// 节点地址沿用 SDK 登记的唯一索引，不能用普通节点标签或树中位置推断。
pub(crate) fn authored_scene_node(asset: &WorldAsset, node: usize) -> Option<Entity> {
    feathrise_scene_content::gltf_source::EmbeddedSceneRestPose::from_asset(asset)?.source_node(node)
}

/// 同源多个摆放共享源 World，但实例化后的 Scene0 根一定不同。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct SceneInstance {
    source_world: usize,
    root: Entity,
}

impl SceneInstance {
    pub(crate) fn current(world: &World, source: &WorldAsset, id: InstanceId, parent: Entity) -> Option<Self> {
        let spawner = world.get_resource::<WorldInstanceSpawner>()?;
        // 实例目录给出一个真实成员即可确定该次映射的场景根，无须每帧遍历整棵实例树。
        let first = spawner.iter_instance_entities(id).next()?;
        let root = world.get::<SceneMember>(first)?.root;
        let identity = Self { source_world: source.world.id().sparse_set_index(), root };
        identity.source(world, first)?;
        identity.source(world, root)?;
        (world.get::<ChildOf>(root)?.parent() == parent).then_some(identity)
    }

    pub(crate) fn source(&self, world: &World, entity: Entity) -> Option<Entity> {
        let member = world.get::<SceneMember>(entity)?;
        (member.source_world == self.source_world && member.root == self.root
            && member.mapped == Some(entity)).then_some(member.source)
    }
}

/// 场景任务创建时确定监听归属。扫描、换代和退役都随同一任务传递，重入事件不能切换写权。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum SceneWatch { Foreground, Background }

/// 场景前台、同源后台、权重预览和独立历史各持有自己的来源票据；写权不能替其他槽豁免。
#[derive(Resource, Default)]
pub(crate) struct HierarchyWatch {
    foreground: WatchState,
    background: WatchState,
    weight: Option<(WeightHierarchyTicket, WatchState)>,
    next_weight_ticket: u64,
    model_history: Option<(ModelHierarchyTicket, WatchState)>,
    next_model_history_ticket: u64,
}

/// 权重预览严格串行；旧根恢复完成并释放后，新一代才可认领这个槽。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WeightHierarchyTicket(u64);

/// 独立 GLB 历史同样需要父链证明，但不能抢占权重预览的恢复槽。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ModelHierarchyTicket(u64);

/// 扫描期间登记当前路径，命中节点后保留其祖先；换父级立即撤销该槽认领。
#[derive(Default)]
pub(crate) struct WatchState {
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
    pub(in crate::ui) fn scene(&self, slot: SceneWatch) -> &WatchState {
        match slot { SceneWatch::Foreground => &self.foreground, SceneWatch::Background => &self.background }
    }

    pub(in crate::ui) fn scene_mut(&mut self, slot: SceneWatch) -> &mut WatchState {
        match slot { SceneWatch::Foreground => &mut self.foreground, SceneWatch::Background => &mut self.background }
    }

    fn begin_weight(&mut self) -> Option<WeightHierarchyTicket> {
        if self.weight.is_some() { return None; }
        self.next_weight_ticket = self.next_weight_ticket.wrapping_add(1).max(1);
        let ticket = WeightHierarchyTicket(self.next_weight_ticket);
        self.weight = Some((ticket, WatchState::default()));
        Some(ticket)
    }

    fn begin_model_history(&mut self) -> Option<ModelHierarchyTicket> {
        if self.model_history.is_some() { return None; }
        self.next_model_history_ticket = self.next_model_history_ticket.wrapping_add(1).max(1);
        let ticket = ModelHierarchyTicket(self.next_model_history_ticket);
        self.model_history = Some((ticket, WatchState::default()));
        Some(ticket)
    }

    /// 先登记再读取父级；重复访问说明父链形成环，不能认领该实例。
    pub(crate) fn watch_model_ancestor(&mut self, ticket: ModelHierarchyTicket, entity: Entity) -> bool {
        let Some((_, state)) = self.model_history.as_mut().filter(|(current, state)|
            *current == ticket && !state.invalidated && !state.ancestors.contains_key(&entity)) else { return false; };
        state.watch(entity);
        true
    }

    pub(crate) fn model_history_current(&self, ticket: ModelHierarchyTicket) -> bool {
        self.model_history.as_ref().is_some_and(|(current, state)| *current == ticket && !state.invalidated)
    }

    fn take_model_history(&mut self, ticket: ModelHierarchyTicket) -> Option<WatchState> {
        (self.model_history.as_ref()?.0 == ticket).then(|| self.model_history.take().unwrap().1)
    }

    fn weight_mut(&mut self, ticket: WeightHierarchyTicket) -> Option<&mut WatchState> {
        self.weight.as_mut().filter(|(current, state)| *current == ticket && !state.invalidated)
            .map(|(_, state)| state)
    }

    /// 在读取父链前逐个登记；无效或已换代的票据不能继续认领节点。
    pub(crate) fn watch_weight_ancestor(&mut self, ticket: WeightHierarchyTicket, entity: Entity) -> bool {
        let Some(state) = self.weight_mut(ticket) else { return false; };
        state.watch(entity);
        true
    }

    #[cfg(test)]
    /// 多个目标共用祖先时按引用次数归还，其他目标仍受保护。
    pub(crate) fn unwatch_weight_ancestor(&mut self, ticket: WeightHierarchyTicket, entity: Entity) -> bool {
        let Some(state) = self.weight_mut(ticket) else { return false; };
        state.unwatch(entity);
        true
    }

    /// 图元换父和驻留停放影响来源；权重自身写 Mesh/材质不改变父链证明。
    pub(crate) fn watch_weight_primitive(&mut self, ticket: WeightHierarchyTicket, entity: Entity) -> bool {
        let Some(state) = self.weight_mut(ticket) else { return false; };
        state.watch_primitive(entity);
        state.primitive_parents.insert(entity);
        true
    }

    /// O(1) 核对同一代订阅；只证明登记过的层级，没有替代姿态或资产版本。
    pub(crate) fn weight_current(&self, ticket: WeightHierarchyTicket) -> bool {
        self.weight.as_ref().is_some_and(|(current, state)| *current == ticket && !state.invalidated)
    }

    /// 失效后仍可读取 revision，分帧验证路径与延迟执行之间的任何新事件都会改变它。
    pub(crate) fn weight_revision(&self, ticket: WeightHierarchyTicket) -> Option<u64> {
        self.weight.as_ref().filter(|(current, _)| *current == ticket).map(|(_, state)| state.invalidations)
    }

    /// 仅证明本实体曾被登记且自身未换父/停用；调用方还须逐项核对实际父链直至旧根。
    pub(crate) fn weight_node_unchanged(&self, ticket: WeightHierarchyTicket, entity: Entity) -> bool {
        self.weight.as_ref().is_some_and(|(current, state)| *current == ticket
            && (state.ancestors.contains_key(&entity) || state.primitives.contains(&entity))
            && !state.changed.contains(&entity))
    }

    fn take_weight(&mut self, ticket: WeightHierarchyTicket) -> Option<WatchState> {
        (self.weight.as_ref()?.0 == ticket).then(|| self.weight.take().unwrap().1)
    }
}

impl WatchState {
    fn watch(&mut self, entity: Entity) { *self.ancestors.entry(entity).or_default() += 1; }

    fn unwatch(&mut self, entity: Entity) {
        let Some(count) = self.ancestors.get_mut(&entity) else { return; };
        *count -= 1;
        if *count == 0 { self.ancestors.remove(&entity); }
    }

    fn watch_primitive(&mut self, entity: Entity) { self.primitives.insert(entity); }

    fn invalidate(&mut self) {
        self.invalidated = true;
        self.invalidations = self.invalidations.wrapping_add(1);
    }

    fn primitive_event(&mut self, entity: Entity, components: &[ComponentId], inserted: bool) {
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

    fn parent_event(&mut self, entity: Entity, components: &[ComponentId], inserted: bool) {
        if self.ancestors.contains_key(&entity) { self.invalidate(); }
        else if self.primitive_parents.contains(&entity) { self.primitive_event(entity, components, inserted); }
    }

    fn disabled_event(&mut self, entity: Entity) {
        if self.ancestors.contains_key(&entity) || self.primitives.contains(&entity) { self.invalidate(); }
    }

    fn record_weight_change(&mut self, entity: Entity) -> bool {
        if !self.ancestors.contains_key(&entity) && !self.primitives.contains(&entity) { return false; }
        self.changed.insert(entity);
        true
    }

    pub fn invalidated(&self) -> bool { self.invalidated }

    /// 大批索引由调用方交后台析构；不能在输入帧同步清空。
    pub fn retire(&mut self) -> Self { std::mem::take(self) }
}

fn observe_parent_insert(event: On<Insert<ChildOf>>,
    parents: Query<&ChildOf, bevy::ecs::query::Allow<Disabled>>, mut watch: ResMut<HierarchyWatch>) {
    let watch = &mut *watch;
    for slot in [&mut watch.foreground, &mut watch.background] {
        slot.parent_event(event.entity, event.trigger().components, true);
    }
    if let Some((_, slot)) = &mut watch.model_history {
        slot.parent_event(event.entity, event.trigger().components, true);
    }
    if let Some((_, slot)) = &mut watch.weight {
        // 权重槽不持有场景写权，同一换父仍会使它失效。
        slot.record_weight_change(event.entity);
        slot.parent_event(event.entity, event.trigger().components, true);
        if parents.get(event.entity).ok().is_some_and(|parent| slot.ancestors.contains_key(&parent.parent())) {
            slot.invalidate(); // 尚未访问的新子节点也会改变已扫描父节点的完整性。
        }
    }
}

/// 替换 ChildOf 只保证触发 Discard 和 Insert；旧父必须在值被覆盖前读取。
fn observe_weight_parent_discard(event: On<Discard<ChildOf>>,
    parents: Query<&ChildOf, bevy::ecs::query::Allow<Disabled>>, mut watch: ResMut<HierarchyWatch>) {
    if let Some((_, slot)) = &mut watch.model_history && slot.ancestors.contains_key(&event.entity) {
        slot.invalidate();
    }
    if let Some((_, slot)) = &mut watch.weight {
        if slot.record_weight_change(event.entity) { slot.invalidate(); }
        if parents.get(event.entity).ok().is_some_and(|parent| slot.ancestors.contains_key(&parent.parent())) {
            slot.invalidate();
        }
    }
}

fn observe_parent_remove(event: On<Remove<ChildOf>>, mut watch: ResMut<HierarchyWatch>) {
    let watch = &mut *watch;
    for slot in [&mut watch.foreground, &mut watch.background] {
        slot.parent_event(event.entity, event.trigger().components, false);
    }
    if let Some((_, slot)) = &mut watch.model_history {
        slot.parent_event(event.entity, event.trigger().components, false);
    }
    if let Some((_, slot)) = &mut watch.weight {
        slot.record_weight_change(event.entity);
        slot.parent_event(event.entity, event.trigger().components, false);
    }
}

// Bevy 的生命周期组件组按 OR 匹配，两个观察器即可覆盖原图元的完整显示身份。
type PrimitiveDisplay = (Mesh3d, MeshMaterial3d<StandardMaterial>, Transform, Visibility, RenderLayers,
    bevy::camera::primitives::Aabb, NoFrustumCulling, DynamicSkinnedMeshBounds,
    SkinnedMesh, MeshMorphWeights, EmbeddedPrimitive, ScenePlacementPrimitiveVisual,
    bevy::light::NotShadowCaster, bevy::light::NotShadowReceiver);

/// 已核对的早期实例仍在等待其他实例时，其显示组件被替换必须撤销整批证明。
fn observe_primitive_insert(event: On<Insert<PrimitiveDisplay>>, mut watch: ResMut<HierarchyWatch>) {
    watch.foreground.primitive_event(event.entity, event.trigger().components, true);
    watch.background.primitive_event(event.entity, event.trigger().components, true);
}

fn observe_primitive_remove(event: On<Remove<PrimitiveDisplay>>, mut watch: ResMut<HierarchyWatch>) {
    watch.foreground.primitive_event(event.entity, event.trigger().components, false);
    watch.background.primitive_event(event.entity, event.trigger().components, false);
}

/// 驻留系统先原位隐藏实体、再插入 Disabled；失效边沿必须覆盖已捕获的祖先与全部图元。
fn invalidate_disabled(watch: &mut HierarchyWatch, entity: Entity) {
    for slot in [&mut watch.foreground, &mut watch.background] {
        slot.disabled_event(entity);
    }
    if let Some((_, slot)) = &mut watch.model_history { slot.disabled_event(entity); }
    if let Some((_, slot)) = &mut watch.weight {
        slot.record_weight_change(entity);
        slot.disabled_event(entity);
    }
}

fn observe_disabled_insert(event: On<Insert<Disabled>>, mut watch: ResMut<HierarchyWatch>) {
    invalidate_disabled(&mut watch, event.entity);
}

fn observe_disabled_remove(event: On<Remove<Disabled>>, mut watch: ResMut<HierarchyWatch>) {
    invalidate_disabled(&mut watch, event.entity);
}

/// 独占 World 期间界定本次换代写权；调用者仍须在写前后完整复核单图元与资产。
pub(in crate::ui) fn with_owned_primitive_write<T>(world: &mut World, slot: SceneWatch, entity: Entity,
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
pub(in crate::ui) fn with_owned_primitive_reparent<T>(world: &mut World, slot: SceneWatch, entity: Entity, restoring: bool,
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

/// 只在场景交接期间安装观察器，普通加载和运行时不承担逐组件监听。
fn install_primitive_watch(world: &mut World) -> [Entity; 4] {
    [world.add_observer(observe_primitive_insert).id(), world.add_observer(observe_primitive_remove).id(),
        world.add_observer(observe_disabled_insert).id(), world.add_observer(observe_disabled_remove).id()]
}

/// 前台和后台共用一组生命周期观察器，最后一个槽释放后才卸载。
#[derive(Resource, Default)]
pub(in crate::ui) struct PrimitiveWatchOwners {
    pub(in crate::ui) users: usize,
    pub(in crate::ui) observers: Option<[Entity; 4]>,
}

/// 场景与权重预览使用同一份监听资源和父链观察器。
pub(crate) fn install_hierarchy_watch(world: &mut World) {
    world.init_resource::<AuthoringRetirement>();
    world.init_resource::<HierarchyWatch>();
    world.init_resource::<PrimitiveWatchOwners>();
    world.add_observer(observe_parent_insert);
    world.add_observer(observe_parent_remove);
    world.add_observer(observe_weight_parent_discard);
}

pub(in crate::ui) fn acquire_primitive_watch(world: &mut World) {
    world.resource_scope(|world, mut owners: Mut<PrimitiveWatchOwners>| {
        if owners.users == 0 { owners.observers = Some(install_primitive_watch(world)); }
        owners.users += 1;
    });
}

pub(in crate::ui) fn release_primitive_watch(world: &mut World) {
    world.resource_scope(|world, mut owners: Mut<PrimitiveWatchOwners>| {
        owners.users = owners.users.saturating_sub(1);
        if owners.users == 0 && let Some(observers) = owners.observers.take() {
            for entity in observers { world.despawn(entity); }
        }
    });
}

/// 权重预览与场景工作槽共用观察器；旧根仍在恢复时不能让新一代抢占其父链票据。
pub(crate) fn begin_weight_hierarchy_watch(world: &mut World) -> Option<WeightHierarchyTicket> {
    let ticket = world.resource_mut::<HierarchyWatch>().begin_weight()?;
    acquire_primitive_watch(world);
    Some(ticket)
}

/// 恢复完成后才释放观察器，变长祖先索引交既有后台退休队列，迟到票据不能关闭新一代。
pub(crate) fn end_weight_hierarchy_watch(world: &mut World, ticket: WeightHierarchyTicket) -> bool {
    let Some(watch) = world.resource_mut::<HierarchyWatch>().take_weight(ticket) else { return false; };
    release_primitive_watch(world);
    world.resource_mut::<AuthoringRetirement>().push(watch);
    true
}

/// 历史重验只登记原节点父链；观察器与场景、权重共用并按引用次数释放。
pub(crate) fn begin_model_hierarchy_watch(world: &mut World) -> Option<ModelHierarchyTicket> {
    let ticket = world.get_resource_mut::<HierarchyWatch>()?.begin_model_history()?;
    acquire_primitive_watch(world);
    Some(ticket)
}

pub(crate) fn end_model_hierarchy_watch(world: &mut World, ticket: ModelHierarchyTicket) -> bool {
    let Some(watch) = world.resource_mut::<HierarchyWatch>().take_model_history(ticket) else { return false; };
    release_primitive_watch(world);
    world.resource_mut::<AuthoringRetirement>().push(watch);
    true
}

#[derive(Clone, Copy)]
enum NodeKind {
    Embedded,
    // 主场景运行时以摆放根承载源节点姿态，直接子图元不携带 EmbeddedNodeIndex。
    Direct { node: usize, primitive: usize },
    DirectMesh { node: usize },
}

#[derive(Clone, Copy)]
enum PrimitiveMarker {
    Embedded(Tick),
    Direct(Tick),
    DirectMesh { visual: Tick, embedded: Tick },
}

/// 这里只冻结实例映射；来源版本、材质、骨架及显示权仍由采用者另行核验。
#[derive(Clone)]
pub(in crate::ui) struct CapturedPrimitive {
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

pub(in crate::ui) struct CapturedNode {
    pub root: Entity,
    pub entity: Entity,
    pub world: Mat4,
    pub primitives: BTreeMap<usize, CapturedPrimitive>,
    pub source_primitive_count: usize,
    kind: NodeKind,
    children_tick: Option<Tick>,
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
        self.matches_parent(world, node, true, None)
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

struct Frame {
    entity: Entity,
    visited: bool,
    next_child: usize,
    children_tick: Option<Tick>,
    // 命中前已在栈上的帧才是目标祖先；后续访问的兄弟和图元无需长期登记。
    may_be_ancestor: bool,
}

/// 图元是源节点的直接子级；深层节点使用可暂停的栈，每次只检查有限实体。
pub(in crate::ui) struct InstanceNodeScan {
    pub watch: SceneWatch,
    root: Entity,
    target: usize,
    expected_primitives: usize,
    kind: NodeKind,
    direct_materials: Option<SceneMeshMaterials>,
    stack: LinkedList<Frame>,
    node: Option<(Entity, Mat4, Option<Tick>)>,
    primitives: BTreeMap<usize, CapturedPrimitive>,
}

impl InstanceNodeScan {
    pub fn new(watch: SceneWatch, root: Entity, target: usize, expected_primitives: usize) -> Self {
        Self::new_with(watch, root, target, expected_primitives, NodeKind::Embedded)
    }

    /// 直接图元的源节点与索引由主场景的不可变索引提供；扫描仍复用同一有界遍历。
    pub fn new_direct(watch: SceneWatch, root: Entity, target: usize, primitive: usize, expected_primitives: usize) -> Self {
        Self::new_with(watch, root, target, expected_primitives, NodeKind::Direct { node: target, primitive })
    }

    /// 主场景的完整 Mesh 直接挂在摆放根下，图元索引和材质均来自正式实例标记。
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

    /// 返回 None 表示等待下一帧；在途层级改变或身份不完整时不发布捕获。
    pub fn advance(&mut self, world: &mut World, budget: usize) -> Result<Option<CapturedNode>, String> {
        for _ in 0..budget {
            if world.resource::<HierarchyWatch>().scene(self.watch).invalidated() { return Err("场景实例祖先在扫描后换绑".into()); }
            let Some(frame) = self.stack.back_mut() else {
                let (entity, transform, children_tick) = self.node.ok_or("实例缺少选中的源节点")?;
                let expected = match self.kind {
                    NodeKind::Embedded | NodeKind::DirectMesh { .. } => self.expected_primitives,
                    NodeKind::Direct { primitive, .. } if primitive < self.expected_primitives => 1,
                    NodeKind::Direct { .. } => return Err("直接图元索引不属于来源网格".into()),
                };
                if self.primitives.len() != expected {
                    return Err("实例图元数量与来源不一致".into());
                }
                let captured = CapturedNode { root: self.root, entity, world: transform,
                    primitives: std::mem::take(&mut self.primitives), source_primitive_count: self.expected_primitives,
                    kind: self.kind, children_tick };
                if !captured.matches(world, self.target) { return Err("源节点在扫描后发生变化".into()); }
                return Ok(Some(captured));
            };
            if !frame.visited { world.resource_mut::<HierarchyWatch>().scene_mut(self.watch).watch(frame.entity); }
            let entity = world.get_entity(frame.entity).map_err(|_| "实例层级在扫描时已失效")?;
            if !frame.visited {
                if entity.contains::<Disabled>() {
                    let disabled = frame.entity;
                    self.stack.pop_back();
                    world.resource_mut::<HierarchyWatch>().scene_mut(self.watch).unwatch(disabled);
                    continue; // 只跳过已停用的子树；其他同源兄弟不应使当前实例失败。
                }
                frame.visited = true;
                frame.children_tick = entity.get_ref::<Children>().map(|children| children.last_changed());
                let is_node = match self.kind {
                    NodeKind::Embedded => entity.get::<EmbeddedNodeIndex>().is_some_and(|node| node.0 == self.target),
                    NodeKind::Direct { .. } | NodeKind::DirectMesh { .. } => frame.entity == self.root,
                };
                if is_node {
                    if self.node.is_some() { return Err("实例包含重复的源节点索引".into()); }
                    let transform = entity.get::<GlobalTransform>().ok_or("源节点缺少世界姿态")?.to_matrix();
                    if !transform.is_finite() || !transform.inverse().is_finite() { return Err("源节点世界姿态无效".into()); }
                    self.node = Some((frame.entity, transform, frame.children_tick));
                }
                let marker = match self.kind {
                    NodeKind::Embedded => entity.get_ref::<EmbeddedPrimitive>().map(|marker|
                        (marker.index, marker.material, marker.inverted, PrimitiveMarker::Embedded(marker.last_changed()))),
                    NodeKind::Direct { primitive, .. } => entity.get_ref::<ScenePlacementPrimitiveVisual>()
                        .map(|marker| (primitive, None, false, PrimitiveMarker::Direct(marker.last_changed()))),
                    NodeKind::DirectMesh { .. } => match (entity.get_ref::<ScenePlacementPrimitiveVisual>(), entity.get_ref::<EmbeddedPrimitive>()) {
                        (Some(visual), Some(marker)) => Some((marker.index, marker.material, marker.inverted,
                            PrimitiveMarker::DirectMesh { visual: visual.last_changed(), embedded: marker.last_changed() })),
                        (None, None) => None,
                        _ if self.node.is_some_and(|(node, _, _)| entity.get::<ChildOf>().is_some_and(|parent| parent.parent() == node)) =>
                            return Err("主场景图元的来源标记不完整".into()),
                        _ => None,
                    },
                };
                if let Some((index, material_index, inverted, marker)) = marker
                    && self.node.is_some_and(|(node, _, _)| entity.get::<ChildOf>().is_some_and(|parent| parent.parent() == node)) {
                    if index >= self.expected_primitives || self.primitives.contains_key(&index) {
                        return Err("实例图元索引无效或重复".into());
                    }
                    if let Some(materials) = &self.direct_materials
                        && (materials.as_slice().len() != self.expected_primitives
                            || materials.as_slice().get(index).copied().flatten().map(|value| value as usize) != material_index
                            || inverted)
                    { return Err("主场景图元材质或方向与来源不一致".into()); }
                    if entity.contains::<SkinnedMesh>() || entity.contains::<MeshMorphWeights>() {
                        return Err(crate::ui::mesh_projection::mesh_equivalence::DYNAMIC_MESH_GUIDANCE.into());
                    }
                    let mesh = entity.get_ref::<Mesh3d>().ok_or("实例图元缺少网格")?;
                    let material = entity.get_ref::<MeshMaterial3d<StandardMaterial>>().ok_or("实例图元缺少材质")?;
                    let parent = entity.get_ref::<ChildOf>().ok_or("实例图元缺少父节点")?;
                    self.primitives.insert(index, CapturedPrimitive { entity: frame.entity, index,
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
                        no_receive_tick: entity.get_ref::<bevy::light::NotShadowReceiver>().map(|value| value.last_changed()) });
                    let watch = world.resource_mut::<HierarchyWatch>().into_inner().scene_mut(self.watch);
                    watch.watch_primitive(frame.entity);
                    // 所有已认领图元都要持续监视换父；公共表面自己的换父有单图元写权。
                    watch.primitive_parents.insert(frame.entity);
                }
                continue;
            }
            let children = entity.get_ref::<Children>();
            if children.as_ref().map(DetectChanges::last_changed) != frame.children_tick {
                return Err("实例子级在扫描时发生变化".into());
            }
            let child = children.as_ref().and_then(|children| children.get(frame.next_child)).copied();
            if let Some(child) = child {
                frame.next_child += 1;
                self.stack.push_back(Frame { entity: child, visited: false, next_child: 0, children_tick: None,
                    may_be_ancestor: self.node.is_none() });
            } else {
                let frame = self.stack.pop_back().expect("当前扫描帧仍在栈中");
                if self.node.is_none() || !frame.may_be_ancestor {
                    world.resource_mut::<HierarchyWatch>().scene_mut(self.watch).unwatch(frame.entity);
                }
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
#[path = "instance_scan_weight_tests.rs"]
mod weight_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn watched_world() -> World {
        let mut world = World::new();
        world.init_resource::<HierarchyWatch>();
        world.add_observer(observe_parent_insert);
        world.add_observer(observe_parent_remove);
        world
    }

    #[test]
    fn foreground_and_background_watches_are_independent() {
        let mut world = watched_world();
        let root_a = world.spawn_empty().id();
        let root_b = world.spawn_empty().id();
        let other = world.spawn_empty().id();
        {
            let mut watch = world.resource_mut::<HierarchyWatch>();
            watch.scene_mut(SceneWatch::Foreground).watch(root_a);
            watch.scene_mut(SceneWatch::Background).watch(root_b);
        }
        world.entity_mut(root_b).insert(ChildOf(other));
        let mut watch = world.resource_mut::<HierarchyWatch>();
        assert!(!watch.scene(SceneWatch::Foreground).invalidated(), "后台实例换父不能取消前台编辑");
        assert!(watch.scene(SceneWatch::Background).invalidated(), "后台实例的变更必须撤销自己的扫描凭据");
        let retired = watch.scene_mut(SceneWatch::Background).retire();
        assert!(retired.invalidated);
        assert!(watch.scene(SceneWatch::Foreground).ancestors.contains_key(&root_a));
    }

    #[test]
    fn residency_parking_invalidates_only_its_captured_surface() {
        let mut world = watched_world();
        world.add_observer(observe_disabled_insert);
        world.add_observer(observe_disabled_remove);
        let mut primitives = Vec::new();
        let mut roots = Vec::new();
        for _ in 0..2 {
            let root = world.spawn_empty().id();
            let node = world.spawn((EmbeddedNodeIndex(5), GlobalTransform::IDENTITY, ChildOf(root))).id();
            let primitive = world.spawn((EmbeddedPrimitive { index: 0, material: None, inverted: false },
                Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(),
                Visibility::Inherited, ChildOf(node))).id();
            roots.push(root);
            primitives.push(primitive);
        }
        let mut foreground = InstanceNodeScan::new(SceneWatch::Foreground, roots[0], 5, 1);
        let mut background = InstanceNodeScan::new(SceneWatch::Background, roots[1], 5, 1);
        // 每次只推进一个节点，前后台交错执行也只能登记到创建时的监听槽。
        loop {
            let a = foreground.advance(&mut world, 1).unwrap();
            let b = background.advance(&mut world, 1).unwrap();
            assert_eq!(a.is_some(), b.is_some());
            if a.is_some() { break; }
        }
        // 与驻留系统一致：先原位隐藏，再插入 Disabled；只撤销对应实例的证明。
        *world.get_mut::<Visibility>(primitives[0]).unwrap() = Visibility::Hidden;
        world.entity_mut(primitives[0]).insert(Disabled);
        let watch = world.resource::<HierarchyWatch>();
        assert!(watch.scene(SceneWatch::Foreground).invalidated());
        assert!(!watch.scene(SceneWatch::Background).invalidated());
        world.entity_mut(primitives[1]).insert(Disabled);
        assert!(world.resource::<HierarchyWatch>().scene(SceneWatch::Background).invalidated());
    }

    #[test]
    fn already_disabled_unrelated_subtree_does_not_block_the_selected_instance() {
        let mut world = watched_world();
        let root = world.spawn_empty().id();
        world.spawn((Disabled, ChildOf(root)));
        let node = world.spawn((EmbeddedNodeIndex(7), GlobalTransform::IDENTITY, ChildOf(root))).id();
        world.spawn((EmbeddedPrimitive { index: 0, material: None, inverted: false },
            Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), ChildOf(node)));
        let mut scan = InstanceNodeScan::new(SceneWatch::Foreground, root, 7, 1);
        let captured = loop { if let Some(result) = scan.advance(&mut world, 4).unwrap() { break result; } };
        assert_eq!(captured.entity, node);
        assert!(!world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());
    }

    #[test]
    fn captures_wide_instance_in_bounded_steps_and_checks_primitive_identity() {
        let mut world = watched_world();
        let root = world.spawn_empty().id();
        for _ in 0..300 { world.spawn(ChildOf(root)); }
        let node = world.spawn((EmbeddedNodeIndex(9), GlobalTransform::IDENTITY, ChildOf(root))).id();
        let primitive = world.spawn((EmbeddedPrimitive { index: 0, material: Some(1), inverted: false },
            Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), ChildOf(node))).id();
        let mut scan = InstanceNodeScan::new(SceneWatch::Foreground, root, 9, 1);
        let mut steps = 0;
        let result = loop { steps += 1; if let Some(result) = scan.advance(&mut world, 10).unwrap() { break result; } };
        assert!(steps > 60);
        assert_eq!((result.root, result.entity), (root, node));
        assert_eq!(result.primitives.get(&0).unwrap().entity, primitive);
    }

    #[test]
    fn rejects_hierarchy_changes_and_duplicate_primitive_indices() {
        let mut world = watched_world();
        let root = world.spawn_empty().id();
        let node = world.spawn((EmbeddedNodeIndex(1), GlobalTransform::IDENTITY, ChildOf(root))).id();
        for _ in 0..2 {
            world.spawn((EmbeddedPrimitive { index: 0, material: None, inverted: false },
                Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), ChildOf(node)));
        }
        let mut scan = InstanceNodeScan::new(SceneWatch::Foreground, root, 1, 2);
        assert!(scan.advance(&mut world, 100).is_err());
        let mut scan = InstanceNodeScan::new(SceneWatch::Foreground, root, 1, 2);
        assert!(scan.advance(&mut world, 1).unwrap().is_none());
        world.increment_change_tick();
        world.spawn(ChildOf(root));
        assert!(scan.advance(&mut world, 1).is_err());
    }

    #[test]
    fn captured_instance_revokes_identity_when_primitive_or_pose_changes() {
        let mut world = watched_world();
        let root = world.spawn_empty().id();
        let node = world.spawn((EmbeddedNodeIndex(7), GlobalTransform::IDENTITY, ChildOf(root))).id();
        let primitive = world.spawn((EmbeddedPrimitive { index: 0, material: Some(2), inverted: false },
            Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), Transform::IDENTITY,
            Visibility::Inherited, ChildOf(node))).id();
        let mut scan = InstanceNodeScan::new(SceneWatch::Foreground, root, 7, 1);
        let captured = loop { if let Some(result) = scan.advance(&mut world, 10).unwrap() { break result; } };
        assert!(captured.matches(&world, 7));
        let visual = captured.primitives.get(&0).unwrap();
        assert!(visual.matches(&world, node));

        // 仍是原句柄时可以重验整批。实际变换改变后必须拒绝重认领。
        world.increment_change_tick();
        world.get_mut::<Mesh3d>(primitive).unwrap().set_changed();
        assert!(!visual.matches(&world, node));
        assert!(visual.can_recapture(&world, node));
        world.entity_mut(primitive).insert(Transform::from_xyz(1.0, 0.0, 0.0));
        assert!(!visual.can_recapture(&world, node));
        world.entity_mut(node).insert(GlobalTransform::from(Transform::from_translation(Vec3::X)));
        assert!(!captured.matches_pose(&world, 7));
    }

    #[test]
    fn shared_surface_preserves_source_primitive_identity_and_restores_it() {
        use crate::ui::mesh_projection::NodeSurfaces;
        let mut world = watched_world();
        let root = world.spawn_empty().id();
        let node = world.spawn((EmbeddedNodeIndex(3), GlobalTransform::IDENTITY, ChildOf(root))).id();
        let primitive = world.spawn((EmbeddedPrimitive { index: 0, material: None, inverted: false },
            Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), ChildOf(node))).id();
        let mut scan = InstanceNodeScan::new(SceneWatch::Foreground, root, 3, 1);
        let captured = loop { if let Some(result) = scan.advance(&mut world, 10).unwrap() { break result; } };
        let visual = captured.primitives.get(&0).unwrap();
        let mut surfaces = NodeSurfaces::begin(&mut world, node).unwrap();
        while !surfaces.wrap_step_with(&mut world, |world, child, wrap|
            with_owned_primitive_reparent(world, SceneWatch::Foreground, child, false, wrap)).unwrap() {}
        assert!(!world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated(), "公共表面移动图元不应撤销节点祖先身份");
        assert_eq!(surfaces.originals.get(&0), Some(&primitive));
        assert!(visual.matches_wrapped(&world, &surfaces));
        assert!(!visual.matches(&world, node));
        while !surfaces.unwrap_step_with(&mut world, |world, child, parent|
            with_owned_primitive_reparent(world, SceneWatch::Foreground, child, true, |world| {
                world.entity_mut(child).insert(ChildOf(parent));
                Ok(())
            })) {}
        assert!(!world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());
        assert!(surfaces.restore_valid());
        assert_eq!(world.get::<ChildOf>(primitive).unwrap().parent(), node);
    }

    #[test]
    fn wrapped_primitive_reparented_by_another_system_revokes_the_batch() {
        use crate::ui::mesh_projection::NodeSurfaces;
        let mut world = watched_world();
        let root = world.spawn_empty().id();
        let other = world.spawn_empty().id();
        let node = world.spawn((EmbeddedNodeIndex(3), GlobalTransform::IDENTITY, ChildOf(root))).id();
        let primitive = world.spawn((EmbeddedPrimitive { index: 0, material: None, inverted: false },
            Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), ChildOf(node))).id();
        let mut scan = InstanceNodeScan::new(SceneWatch::Foreground, root, 3, 1);
        while scan.advance(&mut world, 10).unwrap().is_none() {}
        let mut surfaces = NodeSurfaces::begin(&mut world, node).unwrap();
        while !surfaces.wrap_step_with(&mut world, |world, child, wrap|
            with_owned_primitive_reparent(world, SceneWatch::Foreground, child, false, wrap)).unwrap() {}
        assert!(!world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());

        // 已完成核验的图元即使世界姿态不变，外部换父也必须撤销整批凭据。
        world.entity_mut(primitive).insert(ChildOf(other));
        assert!(world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());
    }

    #[test]
    fn direct_surface_reparent_is_owned_but_external_reparent_revokes_capture() {
        use crate::ui::mesh_projection::NodeSurfaces;
        let mut world = watched_world();
        let node = world.spawn(GlobalTransform::IDENTITY).id();
        let other = world.spawn_empty().id();
        let primitive = world.spawn((ScenePlacementPrimitiveVisual, Mesh3d::default(),
            MeshMaterial3d::<StandardMaterial>::default(), ChildOf(node))).id();
        let mut scan = InstanceNodeScan::new_direct(SceneWatch::Foreground, node, 0, 0, 1);
        while scan.advance(&mut world, 16).unwrap().is_none() {}
        let mut surfaces = NodeSurfaces::begin_direct(&mut world, node, primitive, 0).unwrap();
        while !with_owned_primitive_reparent(&mut world, SceneWatch::Foreground, primitive, false,
            |world| surfaces.wrap_step(world)).unwrap() {}
        assert!(!world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());
        while !with_owned_primitive_reparent(&mut world, SceneWatch::Foreground, primitive, true,
            |world| Ok(surfaces.unwrap_step(world))).unwrap() {}
        assert!(!world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());
        world.entity_mut(primitive).insert(ChildOf(other));
        assert!(world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());
    }

    #[test]
    fn same_tick_in_place_display_change_revokes_primitive_proof() {
        let mut world = watched_world();
        let node = world.spawn(GlobalTransform::IDENTITY).id();
        let primitive = world.spawn((ScenePlacementPrimitiveVisual, Mesh3d::default(),
            MeshMaterial3d::<StandardMaterial>::default(), Transform::IDENTITY,
            Visibility::Inherited, ChildOf(node))).id();
        let mut scan = InstanceNodeScan::new_direct(SceneWatch::Foreground, node, 0, 0, 1);
        let captured = loop { if let Some(result) = scan.advance(&mut world, 16).unwrap() { break result; } };
        let visual = captured.primitives.get(&0).unwrap();
        assert!(visual.matches(&world, node));

        // 组件内原位赋值不触发生命周期事件，同一个 tick 也不能靠变更代次区分。
        world.entity_mut(primitive).get_mut::<Transform>().unwrap().translation = Vec3::X;
        assert!(!world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());
        assert!(!visual.matches(&world, node));
    }

    #[test]
    fn wrapped_visible_primitive_keeps_capture_until_ownership_changes() {
        let mut world = watched_world();
        let node = world.spawn(GlobalTransform::IDENTITY).id();
        let primitive = world.spawn((ScenePlacementPrimitiveVisual, Mesh3d::default(),
            MeshMaterial3d::<StandardMaterial>::default(), Transform::IDENTITY,
            Visibility::Visible, ChildOf(node))).id();
        let mut scan = InstanceNodeScan::new_direct(SceneWatch::Foreground, node, 0, 0, 1);
        let captured = loop { if let Some(result) = scan.advance(&mut world, 16).unwrap() { break result; } };
        let visual = captured.primitives.get(&0).unwrap();
        let mut surfaces = NodeSurfaces::begin_direct(&mut world, node, primitive, 0).unwrap();
        while !surfaces.wrap_step_with(&mut world, |world, child, wrap|
            with_owned_primitive_reparent(world, SceneWatch::Foreground, child, false, wrap)).unwrap() {}
        assert_eq!(surfaces.display_visibility(), Visibility::Visible);
        assert!(visual.matches_wrapped(&world, &surfaces));

        world.increment_change_tick();
        *world.get_mut::<Visibility>(primitive).unwrap() = Visibility::Hidden;
        assert!(!visual.matches_wrapped(&world, &surfaces));
    }

    #[test]
    fn reparented_ancestor_revokes_a_captured_node_even_with_unchanged_world_pose() {
        let mut world = watched_world();
        let root = world.spawn_empty().id();
        let other_root = world.spawn_empty().id();
        let sibling = world.spawn(ChildOf(root)).id();
        let folder = world.spawn(ChildOf(root)).id();
        let node = world.spawn((EmbeddedNodeIndex(5), GlobalTransform::IDENTITY, ChildOf(folder))).id();
        world.spawn((EmbeddedPrimitive { index: 0, material: None, inverted: false },
            Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), ChildOf(node)));
        let mut scan = InstanceNodeScan::new(SceneWatch::Foreground, root, 5, 1);
        let captured = loop { if let Some(result) = scan.advance(&mut world, 2).unwrap() { break result; } };

        // 不相关的兄弟完成扫描后不再监听，避免其他对象操作打断本实例。
        world.entity_mut(sibling).insert(ChildOf(other_root));
        assert!(!world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());
        world.entity_mut(folder).insert(ChildOf(other_root));
        assert!(captured.matches_pose(&world, 5), "世界姿态未变，原姿态检查无法发现换父级");
        assert!(world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());
    }

    #[test]
    fn reparent_during_bounded_scan_aborts_the_old_request() {
        let mut world = watched_world();
        let root = world.spawn_empty().id();
        let other_root = world.spawn_empty().id();
        let folder = world.spawn(ChildOf(root)).id();
        let node = world.spawn((EmbeddedNodeIndex(5), GlobalTransform::IDENTITY, ChildOf(folder))).id();
        world.spawn((EmbeddedPrimitive { index: 0, material: None, inverted: false },
            Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), ChildOf(node)));
        let mut scan = InstanceNodeScan::new(SceneWatch::Foreground, root, 5, 1);
        assert!(scan.advance(&mut world, 3).unwrap().is_none());
        world.entity_mut(folder).insert(ChildOf(other_root));
        assert!(scan.advance(&mut world, 1).is_err());
    }

    #[test]
    fn removing_an_ancestor_revokes_the_batch_and_retirement_resets_the_watch() {
        let mut world = watched_world();
        let root = world.spawn_empty().id();
        let folder = world.spawn(ChildOf(root)).id();
        let node = world.spawn((EmbeddedNodeIndex(5), GlobalTransform::IDENTITY, ChildOf(folder))).id();
        world.spawn((EmbeddedPrimitive { index: 0, material: None, inverted: false },
            Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), ChildOf(node)));
        let mut scan = InstanceNodeScan::new(SceneWatch::Foreground, root, 5, 1);
        while scan.advance(&mut world, 4).unwrap().is_none() {}
        world.entity_mut(folder).remove::<ChildOf>();
        assert!(world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());

        let retired = world.resource_mut::<HierarchyWatch>().scene_mut(SceneWatch::Foreground).retire();
        assert!(retired.invalidated && retired.ancestors.contains_key(&folder));
        assert!(world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).ancestors.is_empty());
        world.entity_mut(folder).insert(ChildOf(root));
        assert!(!world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());
    }

    #[test]
    fn an_earlier_instance_stays_watched_while_the_next_instance_is_scanned() {
        let mut world = watched_world();
        let root_a = world.spawn_empty().id();
        let root_b = world.spawn_empty().id();
        let other = world.spawn_empty().id();
        let folder = world.spawn(ChildOf(root_a)).id();
        for parent in [folder, root_b] {
            let node = world.spawn((EmbeddedNodeIndex(5), GlobalTransform::IDENTITY, ChildOf(parent))).id();
            world.spawn((EmbeddedPrimitive { index: 0, material: None, inverted: false },
                Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), ChildOf(node)));
        }
        let mut first = InstanceNodeScan::new(SceneWatch::Foreground, root_a, 5, 1);
        while first.advance(&mut world, 4).unwrap().is_none() {}
        let mut second = InstanceNodeScan::new(SceneWatch::Foreground, root_b, 5, 1);
        assert!(second.advance(&mut world, 1).unwrap().is_none());
        world.entity_mut(folder).insert(ChildOf(other));
        assert!(second.advance(&mut world, 1).is_err());
    }

    #[test]
    fn replacing_an_earlier_primitive_revokes_the_whole_batch_without_waiting_for_a_tick() {
        let mut world = watched_world();
        world.add_observer(observe_primitive_insert);
        let first_root = world.spawn_empty().id();
        let next_root = world.spawn_empty().id();
        let first_node = world.spawn((EmbeddedNodeIndex(5), GlobalTransform::IDENTITY, ChildOf(first_root))).id();
        let first_primitive = world.spawn((EmbeddedPrimitive { index: 0, material: None, inverted: false },
            Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), ChildOf(first_node))).id();
        let next_node = world.spawn((EmbeddedNodeIndex(5), GlobalTransform::IDENTITY, ChildOf(next_root))).id();
        world.spawn((EmbeddedPrimitive { index: 0, material: None, inverted: false },
            Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), ChildOf(next_node)));
        let unrelated = world.spawn(Mesh3d::default()).id();
        let mut first = InstanceNodeScan::new(SceneWatch::Foreground, first_root, 5, 1);
        while first.advance(&mut world, 4).unwrap().is_none() {}
        let mut next = InstanceNodeScan::new(SceneWatch::Foreground, next_root, 5, 1);
        assert!(next.advance(&mut world, 1).unwrap().is_none());

        world.entity_mut(unrelated).insert(Mesh3d::default());
        assert!(!world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());
        // 即使替换发生在同一 change tick，生命周期事件也不能让旧网格继续冒充已验证结果。
        world.entity_mut(first_primitive).insert(Mesh3d::default());
        assert!(world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());
        assert!(next.advance(&mut world, 1).is_err());
    }

    #[test]
    fn owned_single_write_allows_only_its_expected_component_events() {
        let mut world = watched_world();
        world.add_observer(observe_primitive_insert);
        world.add_observer(observe_primitive_remove);
        let primitive = world.spawn(Mesh3d::default()).id();
        world.resource_mut::<HierarchyWatch>().scene_mut(SceneWatch::Foreground).watch_primitive(primitive);

        with_owned_primitive_write(&mut world, SceneWatch::Foreground, primitive, |world| {
            world.entity_mut(primitive).insert(Mesh3d::default());
            world.entity_mut(primitive).insert(bevy::camera::primitives::Aabb::from_min_max(Vec3::ZERO, Vec3::ONE));
            Ok(())
        }).unwrap();
        assert!(!world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());

        // 写权结束后，即使是完全相同的组件替换也不能沿用旧证明。
        world.entity_mut(primitive).insert(Mesh3d::default());
        assert!(world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());
    }

    #[test]
    fn controlled_writes_exempt_only_the_requesting_scene_watch() {
        use SceneWatch::{Background, Foreground};
        for (owner, other) in [(Foreground, Background), (Background, Foreground)] {
            let mut world = watched_world();
            world.add_observer(observe_primitive_insert);
            let primitive = world.spawn(Mesh3d::default()).id();
            for slot in [owner, other] {
                world.resource_mut::<HierarchyWatch>().scene_mut(slot).watch_primitive(primitive);
            }
            with_owned_primitive_write(&mut world, owner, primitive, |world| {
                world.entity_mut(primitive).insert(Mesh3d::default());
                Ok(())
            }).unwrap();
            let watch = world.resource::<HierarchyWatch>();
            assert!(!watch.scene(owner).invalidated());
            assert!(watch.scene(other).invalidated(), "第三方写入必须撤销本槽的旧证明");
            assert!(watch.scene(owner).owned_write.is_none());
        }
    }

    #[test]
    fn reentrant_replacement_during_owned_write_revokes_the_proof() {
        #[derive(Resource, Default)]
        struct Replaced(bool);
        fn replace_once(event: On<Insert<Mesh3d>>, mut replaced: ResMut<Replaced>, mut commands: Commands) {
            if !replaced.0 {
                replaced.0 = true;
                commands.entity(event.entity).insert(Mesh3d::default());
            }
        }

        let mut world = watched_world();
        let primitive = world.spawn(Mesh3d::default()).id();
        world.init_resource::<Replaced>();
        world.add_observer(observe_primitive_insert);
        world.add_observer(replace_once);
        world.resource_mut::<HierarchyWatch>().scene_mut(SceneWatch::Foreground).watch_primitive(primitive);

        let result = with_owned_primitive_write(&mut world, SceneWatch::Foreground, primitive, |world| {
            world.entity_mut(primitive).insert(Mesh3d::default());
            Ok(())
        });
        assert!(result.is_err());
        assert!(world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());
    }

    #[test]
    fn public_single_geometry_swap_does_not_invalidate_its_own_capture() {
        use crate::ui::mesh_projection::GeometrySwap;
        use bevy::camera::primitives::Aabb;

        let mut world = watched_world();
        world.add_observer(observe_primitive_insert);
        world.add_observer(observe_primitive_remove);
        let meshes = Assets::<Mesh>::default();
        let previous = meshes.reserve_handle();
        let next = meshes.reserve_handle();
        let group = world.spawn(Visibility::Hidden).id();
        let old_bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
        let new_bounds = Aabb::from_min_max(-Vec3::ONE, Vec3::ONE);
        let primitive = world.spawn((Mesh3d(previous), old_bounds, ChildOf(group))).id();
        world.resource_mut::<HierarchyWatch>().scene_mut(SceneWatch::Foreground).watch_primitive(primitive);
        let mut transition = GeometrySwap::new(group, 1);
        transition.record(&world, primitive, next.clone(), new_bounds).unwrap();

        assert!(with_owned_primitive_write(&mut world, SceneWatch::Foreground, primitive, |world|
            transition.apply(world, 1)).unwrap());
        transition.verify(&world, true).unwrap();
        assert!(!world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());
        assert_eq!(world.get::<Mesh3d>(primitive).unwrap().0, next);
        assert_eq!(*world.get::<Aabb>(primitive).unwrap(), new_bounds);
    }

    #[test]
    fn adding_a_skin_after_capture_revokes_the_static_primitive_proof() {
        let mut world = watched_world();
        world.add_observer(observe_primitive_insert);
        let root = world.spawn_empty().id();
        let node = world.spawn((EmbeddedNodeIndex(1), GlobalTransform::IDENTITY, ChildOf(root))).id();
        let primitive = world.spawn((EmbeddedPrimitive { index: 0, material: None, inverted: false },
            Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), ChildOf(node))).id();
        let mut scan = InstanceNodeScan::new(SceneWatch::Foreground, root, 1, 1);
        while scan.advance(&mut world, 4).unwrap().is_none() {}

        world.entity_mut(primitive).insert(SkinnedMesh::default());
        assert!(world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());
        let retired = world.resource_mut::<HierarchyWatch>().scene_mut(SceneWatch::Foreground).retire();
        assert!(retired.primitives.contains(&primitive));
        assert!(world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).primitives.is_empty());
    }

    #[test]
    fn direct_primitive_uses_the_same_scan_and_keeps_the_original_index() {
        let mut world = watched_world();
        let root = world.spawn(GlobalTransform::IDENTITY).id();
        for _ in 0..150 { world.spawn(ChildOf(root)); }
        let primitive = world.spawn((ScenePlacementPrimitiveVisual, Mesh3d::default(),
            MeshMaterial3d::<StandardMaterial>::default(), ChildOf(root))).id();
        let mut scan = InstanceNodeScan::new_direct(SceneWatch::Foreground, root, 8, 3, 4);
        let mut steps = 0;
        let captured = loop {
            steps += 1;
            if let Some(value) = scan.advance(&mut world, 8).unwrap() { break value; }
        };
        assert!(steps > 20);
        assert_eq!((captured.entity, captured.source_primitive_count), (root, 4));
        assert_eq!(captured.direct_primitive(), Some((primitive, 3)));
        assert!(captured.matches(&world, 8));
        assert!(!captured.matches_pose(&world, 9));
        assert!(captured.primitives.get(&3).unwrap().matches(&world, root));
        world.increment_change_tick();
        world.entity_mut(primitive).remove::<ScenePlacementPrimitiveVisual>();
        assert!(!captured.primitives.get(&3).unwrap().matches(&world, root));
    }

    #[test]
    fn direct_mesh_captures_all_original_indices_and_checks_both_markers() {
        let mut world = watched_world();
        let root = world.spawn(GlobalTransform::IDENTITY).id();
        let materials = SceneMeshMaterials::from(vec![None, Some(3), None]);
        let mut visuals = Vec::new();
        for (index, material) in [None, Some(3), None].into_iter().enumerate() {
            visuals.push(world.spawn((ScenePlacementPrimitiveVisual,
                EmbeddedPrimitive { index, material, inverted: false },
                Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), ChildOf(root))).id());
        }
        let mut scan = InstanceNodeScan::new_direct_mesh(SceneWatch::Foreground, root, 4, 3, materials);
        let mut steps = 0;
        let captured = loop {
            steps += 1;
            if let Some(value) = scan.advance(&mut world, 2).unwrap() { break value; }
        };
        assert!(steps > 1);
        assert_eq!((captured.root, captured.entity, captured.source_primitive_count), (root, root, 3));
        assert!(captured.matches(&world, 4));
        for (index, entity) in visuals.into_iter().enumerate() {
            assert_eq!(captured.primitives[&index].entity, entity);
            assert!(captured.primitives[&index].matches(&world, root));
        }
        let entity = captured.primitives[&1].entity;
        world.entity_mut(entity).remove::<ScenePlacementPrimitiveVisual>();
        assert!(!captured.primitives[&1].matches(&world, root));
    }

    #[test]
    fn direct_mesh_rejects_wrong_material_or_incomplete_source_marker() {
        for missing in [false, true] {
            let mut world = watched_world();
            let root = world.spawn(GlobalTransform::IDENTITY).id();
            let mut visual = world.spawn((ScenePlacementPrimitiveVisual,
                EmbeddedPrimitive { index: 0, material: Some(7), inverted: false },
                Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), ChildOf(root)));
            if missing { visual.remove::<EmbeddedPrimitive>(); }
            let mut scan = InstanceNodeScan::new_direct_mesh(SceneWatch::Foreground, root, 4, 1, SceneMeshMaterials::from(vec![Some(2)]));
            assert!(scan.advance(&mut world, 20).is_err());
        }
    }

    #[test]
    fn direct_scan_rejects_duplicate_visuals_and_out_of_range_indices() {
        let mut world = watched_world();
        let root = world.spawn(GlobalTransform::IDENTITY).id();
        for _ in 0..2 {
            world.spawn((ScenePlacementPrimitiveVisual, Mesh3d::default(),
                MeshMaterial3d::<StandardMaterial>::default(), ChildOf(root)));
        }
        let mut duplicate = InstanceNodeScan::new_direct(SceneWatch::Foreground, root, 1, 0, 1);
        assert!(duplicate.advance(&mut world, 100).is_err());
        let other = world.spawn(GlobalTransform::IDENTITY).id();
        let mut invalid = InstanceNodeScan::new_direct(SceneWatch::Foreground, other, 1, 2, 2);
        assert!(invalid.advance(&mut world, 100).is_err());
    }
}
