//! 场景来源适配：按预算捕获实例中的真实节点与图元，不建立另一套显示组。

use std::collections::{BTreeMap, HashMap, HashSet, LinkedList};
use bevy::{camera::{primitives::Aabb, visibility::{DynamicSkinnedMeshBounds, NoFrustumCulling, RenderLayers}},
    ecs::{change_detection::{DetectChanges, Tick}, component::ComponentId},
    mesh::{morph::MeshMorphWeights, skinning::SkinnedMesh}, prelude::*};
use feathrise_editor_animation_model::types::{EmbeddedNodeIndex, EmbeddedPrimitive};
use feathrise_scene::ScenePlacementPrimitiveVisual;
use feathrise_scene_content::SceneMeshMaterials;

/// 【功能设计】扫描期间登记当前路径，命中节点后保留其祖先；换父级立即撤销整批认领。
/// 只监听当前在途实例，不在每帧遍历场景，也不依赖世界矩阵碰巧变化。
#[derive(Resource, Default)]
pub(super) struct HierarchyWatch {
    ancestors: HashMap<Entity, usize>,
    primitives: HashSet<Entity>,
    primitive_parents: HashSet<Entity>,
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

    pub fn invalidated(&self) -> bool { self.invalidated }

    /// 大批索引由调用方交后台析构；不能在输入帧同步清空。
    pub fn retire(&mut self) -> Self { std::mem::take(self) }
}

pub(super) fn observe_parent_insert(event: On<Insert<ChildOf>>, mut watch: ResMut<HierarchyWatch>) {
    if watch.ancestors.contains_key(&event.entity) { watch.invalidate(); }
    else if watch.primitive_parents.contains(&event.entity) {
        watch.primitive_event(event.entity, event.trigger().components, true);
    }
}

pub(super) fn observe_parent_remove(event: On<Remove<ChildOf>>, mut watch: ResMut<HierarchyWatch>) {
    if watch.ancestors.contains_key(&event.entity) { watch.invalidate(); }
    else if watch.primitive_parents.contains(&event.entity) {
        watch.primitive_event(event.entity, event.trigger().components, false);
    }
}

// Bevy 的生命周期组件组按 OR 匹配，两个观察器即可覆盖原图元的完整显示身份。
type PrimitiveDisplay = (Mesh3d, MeshMaterial3d<StandardMaterial>, Transform, Visibility, RenderLayers,
    bevy::camera::primitives::Aabb, NoFrustumCulling, DynamicSkinnedMeshBounds,
    SkinnedMesh, MeshMorphWeights, EmbeddedPrimitive, ScenePlacementPrimitiveVisual,
    bevy::light::NotShadowCaster, bevy::light::NotShadowReceiver);

/// 已核对的早期实例仍在等待其他实例时，其显示组件被替换必须撤销整批证明。
fn observe_primitive_insert(event: On<Insert<PrimitiveDisplay>>, mut watch: ResMut<HierarchyWatch>) {
    watch.primitive_event(event.entity, event.trigger().components, true);
}

fn observe_primitive_remove(event: On<Remove<PrimitiveDisplay>>, mut watch: ResMut<HierarchyWatch>) {
    watch.primitive_event(event.entity, event.trigger().components, false);
}

/// 独占 World 期间界定本次换代写权；调用者仍须在写前后完整复核单图元与资产。
pub(super) fn with_owned_primitive_write<T>(world: &mut World, entity: Entity,
    write: impl FnOnce(&mut World) -> Result<T, String>) -> Result<T, String> {
    use bevy::camera::primitives::Aabb;
    let mesh = world.register_component::<Mesh3d>();
    let bounds = world.register_component::<Aabb>();
    let culling = world.register_component::<NoFrustumCulling>();
    let allowed = OwnedPrimitiveWrite { entity,
        insert: [Some(mesh), Some(bounds), Some(culling)], remove: [Some(bounds), Some(culling)] };
    with_owned_write(world, allowed, false, write)
}

/// 单图元包装和恢复只允许一次换父；恢复阶段即使已有旧冲突也不能忽略新的重入。
pub(super) fn with_owned_primitive_reparent<T>(world: &mut World, entity: Entity, restoring: bool,
    write: impl FnOnce(&mut World) -> Result<T, String>) -> Result<T, String> {
    let parent = world.register_component::<ChildOf>();
    let allowed = OwnedPrimitiveWrite { entity,
        insert: [Some(parent), None, None], remove: [Some(parent), None] };
    with_owned_write(world, allowed, restoring, write)
}

fn with_owned_write<T>(world: &mut World, allowed: OwnedPrimitiveWrite, restoring: bool,
    write: impl FnOnce(&mut World) -> Result<T, String>) -> Result<T, String> {
    let before = {
        let mut watch = world.resource_mut::<HierarchyWatch>();
        if watch.invalidated && !restoring || watch.owned_write.is_some() || !watch.primitives.contains(&allowed.entity) {
            return Err("场景图元写入凭据已失效".into());
        }
        let before = watch.invalidations;
        watch.owned_write = Some(allowed);
        before
    };
    let result = write(world);
    let mut watch = world.resource_mut::<HierarchyWatch>();
    watch.owned_write = None;
    if watch.invalidations != before { return Err("场景图元在换代期间被其他操作修改".into()); }
    result
}

/// 只在场景交接期间安装观察器，普通加载和运行时不承担逐组件监听。
pub(super) fn install_primitive_watch(world: &mut World) -> [Entity; 2] {
    [world.add_observer(observe_primitive_insert).id(), world.add_observer(observe_primitive_remove).id()]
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
pub(super) struct CapturedPrimitive {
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

pub(super) struct CapturedNode {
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
        (match self.kind {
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
    pub fn matches(&self, world: &World, node: Entity) -> bool {
        self.matches_parent(world, node, true)
    }

    pub fn matches_wrapped(&self, world: &World, group: Entity) -> bool {
        self.matches_parent(world, group, false)
    }

    fn matches_parent(&self, world: &World, parent: Entity, original: bool) -> bool {
        let Ok(entity) = world.get_entity(self.entity) else { return false; };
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
            && entity.get::<Visibility>() == self.visibility.as_ref()
            && entity.get::<RenderLayers>() == self.layers.as_ref()
            && entity.get::<Aabb>() == self.bounds.as_ref()
            && entity.get_ref::<Transform>().map(|value| value.last_changed()) == self.transform_tick
            && entity.get_ref::<Visibility>().map(|value| value.last_changed()) == self.visibility_tick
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
pub(super) struct InstanceNodeScan {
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
    pub fn new(root: Entity, target: usize, expected_primitives: usize) -> Self {
        Self::new_with(root, target, expected_primitives, NodeKind::Embedded)
    }

    /// 直接图元的源节点与索引由主场景的不可变索引提供；扫描仍复用同一有界遍历。
    pub fn new_direct(root: Entity, target: usize, primitive: usize, expected_primitives: usize) -> Self {
        Self::new_with(root, target, expected_primitives, NodeKind::Direct { node: target, primitive })
    }

    /// 主场景的完整 Mesh 直接挂在摆放根下，图元索引和材质均来自正式实例标记。
    pub fn new_direct_mesh(root: Entity, target: usize, expected_primitives: usize,
        materials: SceneMeshMaterials) -> Self {
        let mut scan = Self::new_with(root, target, expected_primitives, NodeKind::DirectMesh { node: target });
        scan.direct_materials = Some(materials);
        scan
    }

    fn new_with(root: Entity, target: usize, expected_primitives: usize, kind: NodeKind) -> Self {
        let mut stack = LinkedList::new();
        stack.push_back(Frame { entity: root, visited: false, next_child: 0, children_tick: None,
            may_be_ancestor: true });
        Self { root, target, expected_primitives, kind, direct_materials: None, stack, node: None, primitives: BTreeMap::new() }
    }

    /// 返回 None 表示等待下一帧；在途层级改变或身份不完整时不发布捕获。
    pub fn advance(&mut self, world: &mut World, budget: usize) -> Result<Option<CapturedNode>, String> {
        for _ in 0..budget {
            if world.resource::<HierarchyWatch>().invalidated() { return Err("场景实例祖先在扫描后换绑".into()); }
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
            if !frame.visited { world.resource_mut::<HierarchyWatch>().watch(frame.entity); }
            let entity = world.get_entity(frame.entity).map_err(|_| "实例层级在扫描时已失效")?;
            if !frame.visited {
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
                        return Err("实例的骨架或形态尚未完成同版认领".into());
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
                    let mut watch = world.resource_mut::<HierarchyWatch>();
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
                    world.resource_mut::<HierarchyWatch>().unwatch(frame.entity);
                }
            }
        }
        Ok(None)
    }
}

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
    fn captures_wide_instance_in_bounded_steps_and_checks_primitive_identity() {
        let mut world = watched_world();
        let root = world.spawn_empty().id();
        for _ in 0..300 { world.spawn(ChildOf(root)); }
        let node = world.spawn((EmbeddedNodeIndex(9), GlobalTransform::IDENTITY, ChildOf(root))).id();
        let primitive = world.spawn((EmbeddedPrimitive { index: 0, material: Some(1), inverted: false },
            Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), ChildOf(node))).id();
        let mut scan = InstanceNodeScan::new(root, 9, 1);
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
        let mut scan = InstanceNodeScan::new(root, 1, 2);
        assert!(scan.advance(&mut world, 100).is_err());
        let mut scan = InstanceNodeScan::new(root, 1, 2);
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
        let mut scan = InstanceNodeScan::new(root, 7, 1);
        let captured = loop { if let Some(result) = scan.advance(&mut world, 10).unwrap() { break result; } };
        assert!(captured.matches(&world, 7));
        let visual = captured.primitives.get(&0).unwrap();
        assert!(visual.matches(&world, node));

        // 候选准备后发生的合法可视变化必须撤销旧认领，不能继续显示旧材质或位置。
        world.increment_change_tick();
        world.entity_mut(primitive).insert(Transform::from_xyz(1.0, 0.0, 0.0));
        assert!(!visual.matches(&world, node));
        world.entity_mut(node).insert(GlobalTransform::from(Transform::from_translation(Vec3::X)));
        assert!(!captured.matches_pose(&world, 7));
    }

    #[test]
    fn shared_surface_preserves_source_primitive_identity_and_restores_it() {
        use crate::ui::asset_preview::surface_projection::NodeSurfaces;
        let mut world = watched_world();
        let root = world.spawn_empty().id();
        let node = world.spawn((EmbeddedNodeIndex(3), GlobalTransform::IDENTITY, ChildOf(root))).id();
        let primitive = world.spawn((EmbeddedPrimitive { index: 0, material: None, inverted: false },
            Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), ChildOf(node))).id();
        let mut scan = InstanceNodeScan::new(root, 3, 1);
        let captured = loop { if let Some(result) = scan.advance(&mut world, 10).unwrap() { break result; } };
        let visual = captured.primitives.get(&0).unwrap();
        let mut surfaces = NodeSurfaces::begin(&mut world, node).unwrap();
        while !surfaces.wrap_step_with(&mut world, |world, child, wrap|
            with_owned_primitive_reparent(world, child, false, wrap)).unwrap() {}
        assert!(!world.resource::<HierarchyWatch>().invalidated(), "公共表面移动图元不应撤销节点祖先身份");
        assert_eq!(surfaces.originals.get(&0), Some(&primitive));
        assert!(visual.matches_wrapped(&world, surfaces.group));
        assert!(!visual.matches(&world, node));
        while !surfaces.unwrap_step_with(&mut world, |world, child, parent|
            with_owned_primitive_reparent(world, child, true, |world| {
                world.entity_mut(child).insert(ChildOf(parent));
                Ok(())
            })) {}
        assert!(!world.resource::<HierarchyWatch>().invalidated());
        assert!(surfaces.restore_valid());
        assert_eq!(world.get::<ChildOf>(primitive).unwrap().parent(), node);
    }

    #[test]
    fn wrapped_primitive_reparented_by_another_system_revokes_the_batch() {
        use crate::ui::asset_preview::surface_projection::NodeSurfaces;
        let mut world = watched_world();
        let root = world.spawn_empty().id();
        let other = world.spawn_empty().id();
        let node = world.spawn((EmbeddedNodeIndex(3), GlobalTransform::IDENTITY, ChildOf(root))).id();
        let primitive = world.spawn((EmbeddedPrimitive { index: 0, material: None, inverted: false },
            Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), ChildOf(node))).id();
        let mut scan = InstanceNodeScan::new(root, 3, 1);
        while scan.advance(&mut world, 10).unwrap().is_none() {}
        let mut surfaces = NodeSurfaces::begin(&mut world, node).unwrap();
        while !surfaces.wrap_step_with(&mut world, |world, child, wrap|
            with_owned_primitive_reparent(world, child, false, wrap)).unwrap() {}
        assert!(!world.resource::<HierarchyWatch>().invalidated());

        // 已完成核验的图元即使世界姿态不变，外部换父也必须撤销整批凭据。
        world.entity_mut(primitive).insert(ChildOf(other));
        assert!(world.resource::<HierarchyWatch>().invalidated());
    }

    #[test]
    fn direct_surface_reparent_is_owned_but_external_reparent_revokes_capture() {
        use crate::ui::asset_preview::surface_projection::NodeSurfaces;
        let mut world = watched_world();
        let node = world.spawn(GlobalTransform::IDENTITY).id();
        let other = world.spawn_empty().id();
        let primitive = world.spawn((ScenePlacementPrimitiveVisual, Mesh3d::default(),
            MeshMaterial3d::<StandardMaterial>::default(), ChildOf(node))).id();
        let mut scan = InstanceNodeScan::new_direct(node, 0, 0, 1);
        while scan.advance(&mut world, 16).unwrap().is_none() {}
        let mut surfaces = NodeSurfaces::begin_direct(&mut world, node, primitive, 0).unwrap();
        while !with_owned_primitive_reparent(&mut world, primitive, false,
            |world| surfaces.wrap_step(world)).unwrap() {}
        assert!(!world.resource::<HierarchyWatch>().invalidated());
        while !with_owned_primitive_reparent(&mut world, primitive, true,
            |world| Ok(surfaces.unwrap_step(world))).unwrap() {}
        assert!(!world.resource::<HierarchyWatch>().invalidated());
        world.entity_mut(primitive).insert(ChildOf(other));
        assert!(world.resource::<HierarchyWatch>().invalidated());
    }

    #[test]
    fn same_tick_in_place_display_change_revokes_primitive_proof() {
        let mut world = watched_world();
        let node = world.spawn(GlobalTransform::IDENTITY).id();
        let primitive = world.spawn((ScenePlacementPrimitiveVisual, Mesh3d::default(),
            MeshMaterial3d::<StandardMaterial>::default(), Transform::IDENTITY,
            Visibility::Inherited, ChildOf(node))).id();
        let mut scan = InstanceNodeScan::new_direct(node, 0, 0, 1);
        let captured = loop { if let Some(result) = scan.advance(&mut world, 16).unwrap() { break result; } };
        let visual = captured.primitives.get(&0).unwrap();
        assert!(visual.matches(&world, node));

        // 组件内原位赋值不触发生命周期事件，同一个 tick 也不能靠变更代次区分。
        world.entity_mut(primitive).get_mut::<Transform>().unwrap().translation = Vec3::X;
        assert!(!world.resource::<HierarchyWatch>().invalidated());
        assert!(!visual.matches(&world, node));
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
        let mut scan = InstanceNodeScan::new(root, 5, 1);
        let captured = loop { if let Some(result) = scan.advance(&mut world, 2).unwrap() { break result; } };

        // 不相关的兄弟完成扫描后不再监听，避免其他对象操作打断本实例。
        world.entity_mut(sibling).insert(ChildOf(other_root));
        assert!(!world.resource::<HierarchyWatch>().invalidated());
        world.entity_mut(folder).insert(ChildOf(other_root));
        assert!(captured.matches_pose(&world, 5), "世界姿态未变，原姿态检查无法发现换父级");
        assert!(world.resource::<HierarchyWatch>().invalidated());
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
        let mut scan = InstanceNodeScan::new(root, 5, 1);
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
        let mut scan = InstanceNodeScan::new(root, 5, 1);
        while scan.advance(&mut world, 4).unwrap().is_none() {}
        world.entity_mut(folder).remove::<ChildOf>();
        assert!(world.resource::<HierarchyWatch>().invalidated());

        let retired = world.resource_mut::<HierarchyWatch>().retire();
        assert!(retired.invalidated && retired.ancestors.contains_key(&folder));
        assert!(world.resource::<HierarchyWatch>().ancestors.is_empty());
        world.entity_mut(folder).insert(ChildOf(root));
        assert!(!world.resource::<HierarchyWatch>().invalidated());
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
        let mut first = InstanceNodeScan::new(root_a, 5, 1);
        while first.advance(&mut world, 4).unwrap().is_none() {}
        let mut second = InstanceNodeScan::new(root_b, 5, 1);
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
        let mut first = InstanceNodeScan::new(first_root, 5, 1);
        while first.advance(&mut world, 4).unwrap().is_none() {}
        let mut next = InstanceNodeScan::new(next_root, 5, 1);
        assert!(next.advance(&mut world, 1).unwrap().is_none());

        world.entity_mut(unrelated).insert(Mesh3d::default());
        assert!(!world.resource::<HierarchyWatch>().invalidated());
        // 即使替换发生在同一 change tick，生命周期事件也不能让旧网格继续冒充已验证结果。
        world.entity_mut(first_primitive).insert(Mesh3d::default());
        assert!(world.resource::<HierarchyWatch>().invalidated());
        assert!(next.advance(&mut world, 1).is_err());
    }

    #[test]
    fn owned_single_write_allows_only_its_expected_component_events() {
        let mut world = watched_world();
        world.add_observer(observe_primitive_insert);
        world.add_observer(observe_primitive_remove);
        let primitive = world.spawn(Mesh3d::default()).id();
        world.resource_mut::<HierarchyWatch>().watch_primitive(primitive);

        with_owned_primitive_write(&mut world, primitive, |world| {
            world.entity_mut(primitive).insert(Mesh3d::default());
            world.entity_mut(primitive).insert(bevy::camera::primitives::Aabb::from_min_max(Vec3::ZERO, Vec3::ONE));
            Ok(())
        }).unwrap();
        assert!(!world.resource::<HierarchyWatch>().invalidated());

        // 写权结束后，即使是完全相同的组件替换也不能沿用旧证明。
        world.entity_mut(primitive).insert(Mesh3d::default());
        assert!(world.resource::<HierarchyWatch>().invalidated());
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
        world.resource_mut::<HierarchyWatch>().watch_primitive(primitive);

        let result = with_owned_primitive_write(&mut world, primitive, |world| {
            world.entity_mut(primitive).insert(Mesh3d::default());
            Ok(())
        });
        assert!(result.is_err());
        assert!(world.resource::<HierarchyWatch>().invalidated());
    }

    #[test]
    fn public_single_geometry_swap_does_not_invalidate_its_own_capture() {
        use crate::ui::asset_preview::surface_projection::GeometrySwap;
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
        world.resource_mut::<HierarchyWatch>().watch_primitive(primitive);
        let mut transition = GeometrySwap::new(group, 1);
        transition.record(&world, primitive, next.clone(), new_bounds).unwrap();

        assert!(with_owned_primitive_write(&mut world, primitive, |world|
            transition.apply(world, 1)).unwrap());
        transition.verify_applied_single(&world).unwrap();
        assert!(!world.resource::<HierarchyWatch>().invalidated());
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
        let mut scan = InstanceNodeScan::new(root, 1, 1);
        while scan.advance(&mut world, 4).unwrap().is_none() {}

        world.entity_mut(primitive).insert(SkinnedMesh::default());
        assert!(world.resource::<HierarchyWatch>().invalidated());
        let retired = world.resource_mut::<HierarchyWatch>().retire();
        assert!(retired.primitives.contains(&primitive));
        assert!(world.resource::<HierarchyWatch>().primitives.is_empty());
    }

    #[test]
    fn direct_primitive_uses_the_same_scan_and_keeps_the_original_index() {
        let mut world = watched_world();
        let root = world.spawn(GlobalTransform::IDENTITY).id();
        for _ in 0..150 { world.spawn(ChildOf(root)); }
        let primitive = world.spawn((ScenePlacementPrimitiveVisual, Mesh3d::default(),
            MeshMaterial3d::<StandardMaterial>::default(), ChildOf(root))).id();
        let mut scan = InstanceNodeScan::new_direct(root, 8, 3, 4);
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
        let mut scan = InstanceNodeScan::new_direct_mesh(root, 4, 3, materials);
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
            let mut scan = InstanceNodeScan::new_direct_mesh(root, 4, 1, SceneMeshMaterials::from(vec![Some(2)]));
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
        let mut duplicate = InstanceNodeScan::new_direct(root, 1, 0, 1);
        assert!(duplicate.advance(&mut world, 100).is_err());
        let other = world.spawn(GlobalTransform::IDENTITY).id();
        let mut invalid = InstanceNodeScan::new_direct(other, 1, 2, 2);
        assert!(invalid.advance(&mut world, 100).is_err());
    }
}
