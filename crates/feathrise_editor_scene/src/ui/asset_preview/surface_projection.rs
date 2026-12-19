//! 手势表面沿用 GLB 资源加载器，只在原节点准备另一组图元，不重建完整 Scene0。

mod primitive_copy;
mod geometry_swap;
pub(crate) mod group_watch;
#[cfg(test)]
mod mesh_snapshot;
#[cfg(test)]
mod palette_render;
#[cfg(test)]
mod palette_phase;
#[cfg(test)]
pub(crate) mod palette_texture_probe;
#[cfg(test)]
mod render_lease_probe;
#[cfg(test)]
mod native_vertex_attribute_slots_probe;
#[cfg(test)]
mod test_glb;
pub(crate) mod candidate_lifecycle;
pub(crate) mod instance_transition;
pub(crate) mod candidate_asset;
pub(crate) mod mesh_equivalence;
pub(crate) use feathrise_scene_core::mesh_asset_versions;
mod history;

use std::{collections::{BTreeMap, LinkedList}, sync::{Arc, atomic::{AtomicBool, Ordering}}};

use bevy::{
    asset::io::embedded::EmbeddedAssetRegistry,
    camera::{primitives::Aabb, visibility::VisibilitySystems},
    ecs::change_detection::{DetectChanges, Tick},
    mesh::{morph::{MeshMorphWeights, MorphWeights}, skinning::SkinnedMesh},
    prelude::*,
    tasks::{AsyncComputeTaskPool, IoTaskPool, Task, futures::check_ready},
    transform::TransformSystems,
};
use feathrise_editor_animation_model::{
    data::AnimationDocument,
    media::{AssetPreviewState, DisplayedModelDocument, DisplayedModelGesture, DisplayedModelingBase, FailedModelingBase, ModelGestureReceipt, ModelGestureStatus},
    resources::AnimationEditorState,
    types::EmbeddedPrimitive,
};

use crate::authoring::mesh_edit::MeshEditState;
use super::{draft_projection, subassets};
pub(crate) use feathrise_editor_animation_model::surface::{CandidateSource, NodeSurfaceCandidate, NodeSurfaceGroup};
use feathrise_editor_animation_model::surface::SurfaceChange;
pub(crate) use primitive_copy::PrimitiveCopy;
pub(crate) use geometry_swap::GeometrySwap;
use candidate_asset::{MeshCandidateAsset, RetiredMeshCandidate};
use candidate_lifecycle::{CandidateLifecycle, CandidateProgress, CandidateSlot, GestureUpdate, SurfaceProof};
pub(crate) use candidate_lifecycle::confirmed_status;

const BUDGET: usize = 128;

/// 文件或场景适配只需提供冻结来源、原节点和票据；表面本身不依赖标签或相机。
#[derive(Clone)]
struct Identity {
    document: Arc<AnimationDocument>,
    node: usize,
    entity: Entity,
    world: Mat4,
    ticket: u64,
    tab: u64,
    root: Entity,
    generation: u64,
}

impl PartialEq for Identity {
    fn eq(&self, other: &Self) -> bool {
        self.same_target(other) && self.ticket == other.ticket
    }
}

impl Identity {
    fn same_target(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.document, &other.document) && self.node == other.node
            && self.entity == other.entity && self.world == other.world && self.root == other.root
            && self.generation == other.generation && self.tab == other.tab
    }
}

/// 原图元以恒等父节点分组，仍保留原材质、蒙皮引用和所有实体身份。
pub(crate) struct NodeSurfaces {
    node: Entity,
    // 主场景直接图元没有 EmbeddedPrimitive；来源适配器须先证明其真实实体与图元索引。
    direct: Option<(Entity, usize)>,
    pub(crate) group: Entity,
    group_index: usize,
    group_search: usize,
    cursor: usize,
    restore: LinkedList<(usize, Entity, Entity)>, // 原位置、被交换的兄弟和本次实际收集的图元。
    restore_invalid: bool,
    single_visibility: Option<SingleVisibility>,
    forced_group: Option<ForcedOriginalGroup>,
    forced_visibility: BTreeMap<Entity, SingleVisibility>,
    pub(crate) originals: BTreeMap<usize, Entity>,
    pub(crate) requires_unskinned: bool,
}

/// 单图元原本无条件可见时，由表面组暂代该语义；退出时只恢复仍由本次认领的值。
struct SingleVisibility {
    source: Entity,
    original_tick: Tick,
    owned_tick: Tick,
}

/// 强制可见图元必须与继承祖先的图元分组，两个组在同一帧切换。
#[derive(Component, Clone, Copy)]
struct VisibilityPair { forced: Entity }

struct ForcedOriginalGroup { entity: Entity, index: usize, search: usize }

pub(crate) fn paired_group_owned(world: &World, group: Entity) -> bool {
    let Some(pair) = world.get::<VisibilityPair>(group) else { return true; };
    if pair.forced == group { return false; }
    let Some(parent) = world.get::<ChildOf>(group).map(ChildOf::parent) else { return false; };
    let original = world.get::<NodeSurfaceGroup>(group);
    let candidate = world.get::<NodeSurfaceCandidate>(group);
    let same_kind = match (original, candidate) {
        (Some(owner), None) => world.get::<NodeSurfaceGroup>(pair.forced)
            .is_some_and(|forced| forced.node == owner.node) && world.get::<NodeSurfaceCandidate>(pair.forced).is_none(),
        (None, Some(owner)) => world.get::<NodeSurfaceCandidate>(pair.forced)
            .is_some_and(|forced| forced.node == owner.node) && world.get::<NodeSurfaceGroup>(pair.forced).is_none(),
        _ => false,
    };
    same_kind && world.get::<ChildOf>(pair.forced).map(ChildOf::parent) == Some(parent)
        && world.get::<Transform>(pair.forced) == Some(&Transform::IDENTITY)
}

pub(crate) fn paired_visibility_matches(world: &World, group: Entity, expected: Visibility) -> bool {
    paired_group_owned(world, group) && world.get::<Visibility>(group) == Some(&expected)
        && world.get::<VisibilityPair>(group).is_none_or(|pair| world.get::<Visibility>(pair.forced)
            == Some(&if expected == Visibility::Hidden { Visibility::Hidden } else { Visibility::Visible }))
}

pub(crate) fn set_paired_visibility(world: &mut World, group: Entity, visibility: Visibility) -> bool {
    if !paired_group_owned(world, group) || world.get::<Visibility>(group).is_none() { return false; }
    let forced = world.get::<VisibilityPair>(group).map(|pair| pair.forced);
    if forced.is_some_and(|entity| world.get::<Visibility>(entity).is_none()) { return false; }
    *world.get_mut::<Visibility>(group).unwrap() = visibility;
    if let Some(forced) = forced {
        *world.get_mut::<Visibility>(forced).unwrap() = if visibility == Visibility::Hidden {
            Visibility::Hidden
        } else { Visibility::Visible };
    }
    true
}

/// 手势候选与历史换代共享图元分组，不能各自实现可见性语义。
fn candidate_parent_for_source(world: &mut World, node: Entity, group: Entity,
    forced_group: &mut Option<Entity>, base: &NodeSurfaces, source: Entity) -> Result<Entity, String> {
    let parent = base.primitive_group(world, source).ok_or("候选来源图元已被其他操作接管")?;
    if parent == base.group { return Ok(group); }
    if forced_group.is_none() {
        let forced = world.spawn((Name::new("网格编辑强制可见候选表面"),
            NodeSurfaceCandidate { node }, Transform::IDENTITY, Visibility::Hidden, ChildOf(node))).id();
        *forced_group = Some(forced);
        world.entity_mut(group).insert(VisibilityPair { forced });
    }
    if world.get::<VisibilityPair>(group).map(|pair| pair.forced) != *forced_group
        || !paired_visibility_matches(world, group, Visibility::Hidden)
    { return Err("候选表面组已被其他操作接管".into()); }
    Ok(forced_group.unwrap())
}

impl NodeSurfaces {
    /// 外部改动兄弟顺序时不能继续沿用原层级凭据。
    pub(crate) fn restore_valid(&self) -> bool { !self.restore_invalid }

    pub(crate) fn intact(&self, world: &World) -> bool {
        self.owns_group(world) && world.get::<Transform>(self.group) == Some(&Transform::IDENTITY)
            && group_watch::current(world, self.group, self.originals.len())
    }

    pub(crate) fn swap(&self) -> GeometrySwap {
        GeometrySwap::for_node_pair(self.group, self.forced_group.as_ref().map(|group| group.entity),
            self.node, self.originals.len())
    }

    pub(crate) fn display_visibility(&self) -> Visibility {
        if self.single_visibility.is_some() { Visibility::Visible } else { Visibility::Inherited }
    }

    /// 将受控的单图元改写还原为来源快照；外部接管后不能继续使用旧凭据。
    pub(crate) fn source_visibility(&self, world: &World, entity: Entity) -> Option<(Option<Visibility>, Option<Tick>)> {
        let source = world.get_entity(entity).ok()?;
        let visibility = source.get_ref::<Visibility>();
        if let Some(owned) = self.single_visibility.as_ref().filter(|owned| owned.source == entity)
            .or_else(|| self.forced_visibility.get(&entity)) {
            let current = visibility?;
            return (*current == Visibility::Inherited && current.last_changed() == owned.owned_tick)
                .then_some((Some(Visibility::Visible), Some(owned.original_tick)));
        }
        Some((visibility.as_deref().copied(), visibility.as_ref().map(DetectChanges::last_changed)))
    }

    fn claim_single_visibility(&mut self, world: &mut World) -> Result<(), String> {
        if self.forced_group.is_some() { return Ok(()); }
        if let Some(owned) = &self.single_visibility {
            return self.source_visibility(world, owned.source).map(|_| ())
                .ok_or_else(|| "原图元的显示状态已被其他操作接管".into());
        }
        if self.originals.len() != 1 { return Ok(()); }
        let source = *self.originals.values().next().expect("已核对单图元");
        let Ok(entity) = world.get_entity(source) else { return Err("原图元已失效".into()); };
        let Some(visibility) = entity.get_ref::<Visibility>() else { return Ok(()); };
        if *visibility != Visibility::Visible { return Ok(()); }
        if !self.owns_group(world) || world.get::<Visibility>(self.group) != Some(&Visibility::Inherited)
            || world.get::<ChildOf>(source).map(ChildOf::parent) != Some(self.group)
        { return Err("原表面组的显示权已变化".into()); }
        let original_tick = visibility.last_changed();
        *world.get_mut::<Visibility>(source).unwrap() = Visibility::Inherited;
        let owned_tick = world.entity(source).get_ref::<Visibility>().unwrap().last_changed();
        *world.get_mut::<Visibility>(self.group).unwrap() = Visibility::Visible;
        self.single_visibility = Some(SingleVisibility { source, original_tick, owned_tick });
        Ok(())
    }

    fn owns_group(&self, world: &World) -> bool {
        world.get::<NodeSurfaceGroup>(self.group).is_some_and(|marker| marker.node == self.node)
            && world.get::<ChildOf>(self.group).map(ChildOf::parent) == Some(self.node)
            && world.get::<VisibilityPair>(self.group).map(|pair| pair.forced)
                == self.forced_group.as_ref().map(|group| group.entity)
            && paired_group_owned(world, self.group)
    }

    /// 图元仍须属于自己认领的原组，不能仅凭记录中的实体地址判断归属。
    pub(crate) fn primitive_group(&self, world: &World, primitive: Entity) -> Option<Entity> {
        if !self.owns_group(world) { return None; }
        let group = if self.forced_visibility.contains_key(&primitive) {
            self.forced_group.as_ref()?.entity
        } else { self.group };
        (primitive == group || world.get::<ChildOf>(primitive).map(ChildOf::parent) == Some(group)).then_some(group)
    }

    pub(crate) fn begin(world: &mut World, node: Entity) -> Option<Self> {
        Self::begin_with(world, node, None)
    }

    /// 直接图元与 GLB 节点共用同一套分组和恢复；调用者负责核验来源及实例代次。
    pub(crate) fn begin_direct(world: &mut World, node: Entity, primitive: Entity, index: usize) -> Option<Self> {
        if world.get::<ChildOf>(primitive).map(ChildOf::parent) != Some(node)
            || world.get::<Mesh3d>(primitive).is_none() { return None; }
        Self::begin_with(world, node, Some((primitive, index)))
    }

    fn begin_with(world: &mut World, node: Entity, direct: Option<(Entity, usize)>) -> Option<Self> {
        let cursor = world.get::<Children>(node).map_or(0, |children| children.len());
        world.get_entity(node).ok()?;
        let group = world.spawn((Name::new("网格编辑原始表面"), NodeSurfaceGroup { node }, Transform::IDENTITY,
            Visibility::Inherited, ChildOf(node))).id();
        Some(Self { node, direct, group, group_index: cursor, group_search: 0, cursor,
            restore: LinkedList::new(), restore_invalid: false, single_visibility: None,
            forced_group: None, forced_visibility: BTreeMap::new(),
            originals: BTreeMap::new(), requires_unskinned: false })
    }

    /// 直接摆放只代表源网格中的一个图元，其他来源仍须完整覆盖节点全部图元。
    pub(super) fn accepts_primitive_count(&self, count: usize) -> bool {
        match self.direct {
            Some((entity, index)) => index < count && self.originals.len() == 1
                && self.originals.get(&index) == Some(&entity),
            None => count == self.originals.len(),
        }
    }

    pub(crate) fn primitive_index(&self, cursor: usize) -> Option<usize> {
        match self.direct {
            Some((_, index)) => (cursor == 0).then_some(index),
            None => (cursor < self.originals.len()).then_some(cursor),
        }
    }

    fn wrapped(&self) -> Result<bool, String> {
        if self.cursor != 0 { return Ok(false); }
        if let Some((entity, index)) = self.direct && self.originals.get(&index) != Some(&entity) {
            return Err("直接图元在准备公共表面时已变化".into());
        }
        Ok(true)
    }

    /// 倒序分帧移动原图元；移动中仍显示同一批原实体，不产生混合版本。
    pub(crate) fn wrap_step(&mut self, world: &mut World) -> Result<bool, String> {
        self.wrap_step_with(world, |world, _, wrap| wrap(world))
    }

    /// 场景适配为完整的单图元包装授予写权；拒绝时不得提前登记或更改兄弟顺序。
    pub(crate) fn wrap_step_with(&mut self, world: &mut World,
        mut guarded: impl FnMut(&mut World, Entity, &mut dyn FnMut(&mut World) -> Result<(), String>) -> Result<(), String>) -> Result<bool, String> {
        if !self.owns_group(world) { return Err("原表面组已被其他操作接管".into()); }
        if self.in_place() { return Ok(true); }
        let children = world.get::<Children>(self.group);
        let forced_children = self.forced_group.as_ref().and_then(|group| world.get::<Children>(group.entity));
        let expected = self.restore.back().map(|entry| entry.2);
        let expected_parent = expected.map(|child| if self.forced_visibility.contains_key(&child) {
            self.forced_group.as_ref().expect("强制可见图元必须有对应组").entity
        } else { self.group });
        if children.map_or(0, |children| children.len()) + forced_children.map_or(0, |children| children.len()) != self.restore.len()
            || expected.is_some_and(|child| expected_parent.and_then(|parent| world.get::<Children>(parent))
                .and_then(|children| children.last()).copied() != Some(child))
        { return Err("原表面组中的图元已变化".into()); }
        for _ in 0..BUDGET {
            if self.cursor == 0 {
                let wrapped = self.wrapped()?;
                if wrapped { self.claim_single_visibility(world)?; }
                return Ok(wrapped);
            }
            self.cursor -= 1;
            let child = world.get::<Children>(self.node).and_then(|children| children.get(self.cursor))
                .copied().ok_or("原节点层级在准备表面时变化")?;
            if world.get::<ChildOf>(child).map(ChildOf::parent) != Some(self.node) {
                return Err("原节点子实体已被其他操作接管".into());
            }
            // 内置模型的图元还持有碰撞。直接把原实体认领为单图元表面组，不移动层级或复制碰撞。
            if self.direct.is_none() && world.get::<feathrise_scene::ScenePlacementPrimitiveVisual>(child).is_some()
                && world.get::<feathrise_scene::ScenePlacementInstance>(self.node).is_some_and(|p| p.asset_target().is_builtin_mesh()) {
                if !self.originals.is_empty() || world.get::<Mesh3d>(child).is_none()
                    || world.get::<Visibility>(child) != Some(&Visibility::Inherited)
                    || world.get::<Transform>(child) != Some(&Transform::IDENTITY) || world.get::<NodeSurfaceGroup>(child).is_some() {
                    return Err("内置网格的原始表面已变化".into());
                }
                world.despawn(self.group);
                self.group = child;
                world.entity_mut(child).insert(NodeSurfaceGroup { node: self.node });
                self.originals.insert(0, child);
                self.direct = Some((child, 0));
                self.cursor = 0;
                return Ok(true);
            }
            let index = if let Some((direct, index)) = self.direct {
                if child != direct { continue; }
                index
            } else {
                let Some(primitive) = world.get::<EmbeddedPrimitive>(child) else { continue; };
                primitive.index
            };
            if world.get::<Mesh3d>(child).is_none() || self.originals.contains_key(&index) {
                return Err("原节点图元身份不完整或重复".into());
            }
            let has_skin_attributes = world.get::<Mesh3d>(child).and_then(|handle|
                world.get_resource::<Assets<Mesh>>().and_then(|meshes| meshes.get(&handle.0)))
                .is_some_and(|mesh| mesh.attribute(Mesh::ATTRIBUTE_JOINT_INDEX).is_some()
                    || mesh.attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT).is_some());
            let requires_unskinned = world.get::<SkinnedMesh>(child).is_some() || has_skin_attributes;
            let forced_tick = if self.direct.is_none() {
                world.entity(child).get_ref::<Visibility>()
                    .and_then(|visibility| (*visibility == Visibility::Visible).then_some(visibility.last_changed()))
            } else { None };
            let mut started = false;
            let result = {
                let mut wrap = |world: &mut World| {
                    if started { return Err("单图元包装不能重复执行".into()); }
                    started = true;
                    let parent = if let Some(original_tick) = forced_tick {
                        if world.entity(child).get_ref::<Visibility>().is_none_or(|visibility|
                            *visibility != Visibility::Visible || visibility.last_changed() != original_tick)
                        { return Err("原图元的显示状态已变化".into()); }
                        if self.forced_group.is_none() {
                            let index = world.get::<Children>(self.node).map_or(0, |children| children.len());
                            let forced = world.spawn((Name::new("网格编辑强制可见原表面"),
                                NodeSurfaceGroup { node: self.node }, Transform::IDENTITY, Visibility::Visible,
                                ChildOf(self.node))).id();
                            self.forced_group = Some(ForcedOriginalGroup { entity: forced, index, search: 0 });
                            world.entity_mut(self.group).insert(VisibilityPair { forced });
                            if !self.owns_group(world) { return Err("强制可见原表面已被接管".into()); }
                        }
                        self.forced_group.as_ref().unwrap().entity
                    } else { self.group };
                    self.originals.insert(index, child);
                    self.requires_unskinned |= requires_unskinned;
                    // Children 是 Vec：交换到末尾后重挂，避免逐图元线性移除。
                    let mut children = world.get_mut::<Children>(self.node).ok_or("原节点层级已失效")?;
                    let last = children.len() - 1;
                    let displaced = children[last];
                    if displaced == self.group { self.group_index = self.cursor; }
                    if let Some(forced) = self.forced_group.as_mut().filter(|forced| forced.entity == displaced) {
                        forced.index = self.cursor;
                    }
                    children.swap(self.cursor, last);
                    self.restore.push_back((self.cursor, displaced, child));
                    world.entity_mut(child).insert(ChildOf(parent));
                    if let Some(original_tick) = forced_tick {
                        if world.get::<ChildOf>(child).map(ChildOf::parent) != Some(parent)
                            || world.entity(child).get_ref::<Visibility>().is_none_or(|visibility|
                                *visibility != Visibility::Visible || visibility.last_changed() != original_tick)
                        { return Err("原图元在包装期间被其他操作接管".into()); }
                        *world.get_mut::<Visibility>(child).unwrap() = Visibility::Inherited;
                        let owned_tick = world.entity(child).get_ref::<Visibility>().unwrap().last_changed();
                        self.forced_visibility.insert(child, SingleVisibility { source: child, original_tick, owned_tick });
                    }
                    notify_primitive(world, child);
                    Ok(())
                };
                guarded(world, child, &mut wrap)
            };
            if let Err(error) = result {
                // 已执行后发生重入时归属不再明确，保留现有层级而非夺回实体。
                self.restore_invalid |= started;
                return Err(error);
            }
            if !started { return Err("单图元写权未执行包装".into()); }
            // 第二个图元出现时开始组监听。单图元继续直接核对，宽节点不重复扫描前面的图元。
            if self.originals.len() == 2 {
                group_watch::track(world, self.group, self.restore.front().unwrap().2);
            }
            if self.originals.len() >= 2 { group_watch::track(world, self.group, child); }
        }
        let wrapped = self.wrapped()?;
        if wrapped { self.claim_single_visibility(world)?; }
        Ok(wrapped)
    }

    /// 退出时只移动原始实体并保持可见；候选已先整体隐藏。
    fn in_place(&self) -> bool {
        self.direct.is_some_and(|(entity, _)| entity == self.group)
    }

    pub(crate) fn unwrap_step(&mut self, world: &mut World) -> bool {
        if self.in_place() {
            if self.owns_group(world) { world.entity_mut(self.group).remove::<NodeSurfaceGroup>(); }
            return true;
        }
        self.unwrap_step_with(world, |world, child, parent| {
            world.entity_mut(child).insert(ChildOf(parent));
            Ok(())
        })
    }

    /// 恢复同样逐图元授予写权；外部重入时保留当前层级，不继续覆盖其他实体。
    pub(crate) fn unwrap_step_with(&mut self, world: &mut World,
        mut reparent: impl FnMut(&mut World, Entity, Entity) -> Result<(), String>) -> bool {
        if self.restore_invalid { return true; }
        if world.get_entity(self.node).is_err() || world.get_entity(self.group).is_err() {
            self.restore_invalid |= !self.restore.is_empty() || self.forced_group.is_some();
            return true;
        }
        if !self.owns_group(world) { self.restore_invalid = true; return true; }
        for _ in 0..BUDGET {
            let Some((index, displaced, child)) = self.restore.back().copied() else {
                if world.get::<Children>(self.group).is_some_and(|children| !children.is_empty())
                    || self.forced_group.as_ref().is_some_and(|forced| world.get::<Children>(forced.entity)
                        .is_some_and(|children| !children.is_empty()))
                { self.restore_invalid = true; return true; }
                if let Some(forced) = self.forced_group.as_mut() {
                    let Some(mut children) = world.get_mut::<Children>(self.node) else { self.restore_invalid = true; return true; };
                    if children.get(forced.index) != Some(&forced.entity) {
                        let end = (forced.search + BUDGET).min(children.len());
                        let Some(offset) = children[forced.search.min(end)..end].iter().position(|child| *child == forced.entity) else {
                            if end == children.len() { self.restore_invalid = true; return true; }
                            forced.search = end;
                            return false;
                        };
                        forced.index = forced.search + offset;
                    }
                    let last = children.len() - 1;
                    if children[last] == self.group { self.group_index = forced.index; }
                    children.swap(forced.index, last);
                    let entity = forced.entity;
                    drop(children);
                    world.entity_mut(self.group).remove::<VisibilityPair>();
                    world.despawn(entity);
                    self.forced_group = None;
                    continue;
                }
                let Some(mut children) = world.get_mut::<Children>(self.node) else { self.restore_invalid = true; return true; };
                if children.get(self.group_index) != Some(&self.group) {
                    // 外部更改过兄弟列表时，分帧重新定位自己的组，不扫描整棵节点。
                    let end = (self.group_search + BUDGET).min(children.len());
                    let Some(offset) = children[self.group_search.min(end)..end].iter().position(|child| *child == self.group) else {
                        if end == children.len() { self.restore_invalid = true; return true; }
                        self.group_search = end;
                        return false;
                    };
                    self.group_index = self.group_search + offset;
                }
                let last = children.len() - 1;
                children.swap(self.group_index, last);
                drop(children);
                world.despawn(self.group);
                return true;
            };
            // 只能恢复本次按倒序收集的图元；外来子实体连同组一起保留。
            let Some(parent) = self.primitive_group(world, child) else { self.restore_invalid = true; return true; };
            if world.get::<Children>(parent).and_then(|children| children.last()).copied() != Some(child) {
                self.restore_invalid = true; return true;
            }
            if self.single_visibility.as_ref().is_some_and(|owned| owned.source == child) {
                if self.source_visibility(world, child).is_none()
                    || world.get::<Visibility>(self.group) != Some(&Visibility::Visible)
                { self.restore_invalid = true; return true; }
                *world.get_mut::<Visibility>(child).unwrap() = Visibility::Visible;
                self.single_visibility = None;
            }
            if self.forced_visibility.contains_key(&child) {
                if self.source_visibility(world, child).is_none()
                    || world.get::<Visibility>(parent) != Some(&Visibility::Visible)
                { self.restore_invalid = true; return true; }
                *world.get_mut::<Visibility>(child).unwrap() = Visibility::Visible;
            }
            group_watch::untrack(world, child);
            if reparent(world, child, self.node).is_err() { self.restore_invalid = true; return true; }
            self.forced_visibility.remove(&child);
            notify_primitive(world, child);
            self.restore.pop_back();
            let Some(mut children) = world.get_mut::<Children>(self.node) else { self.restore_invalid = true; return true; };
            if children.get(index) != Some(&displaced) {
                // 外部同时更改层级时先保住实体，不能把无关节点交换到错误位置。
                self.restore_invalid = true;
                return true;
            }
            let last = children.len() - 1;
            if displaced == self.group { self.group_index = last; }
            if let Some(forced) = self.forced_group.as_mut().filter(|forced| forced.entity == displaced) {
                forced.index = last;
            }
            children.swap(index, last);
        }
        false
    }
}

/// 【功能设计】文件和场景来源可共用候选图元准备；来源身份与回执由各自适配器提供。
pub(crate) struct CandidateSurface {
    pub(crate) group: Entity,
    forced_group: Option<Entity>,
    node: Entity,
    cursor: usize,
    bounds: Arc<Vec<Aabb>>,
    primitive: Option<PrimitiveCopy>,
    prepared: bool,
    proof: SurfaceProof,
    display_visibility: Visibility,
}

impl CandidateSurface {
    pub(crate) fn new(world: &mut World, entity: Entity, bounds: Vec<Aabb>) -> Self {
        Self::with_shared_bounds(world, entity, Arc::new(bounds))
    }

    /// 相同草稿可交给多个实例，图元边界只创建一次并共享。
    pub(crate) fn with_shared_bounds(world: &mut World, entity: Entity, bounds: Arc<Vec<Aabb>>) -> Self {
        let group = world.spawn((Name::new("网格编辑候选表面"), NodeSurfaceCandidate { node: entity },
            Transform::IDENTITY, Visibility::Hidden, ChildOf(entity))).id();
        Self { group, forced_group: None, node: entity, cursor: 0, bounds, primitive: None, prepared: false, proof: default(),
            display_visibility: Visibility::Inherited }
    }

    fn from_visible_pair(group: Entity, forced_group: Option<Entity>, node: Entity, display_visibility: Visibility) -> Self {
        Self { group, forced_group, node, cursor: 0, bounds: Arc::new(Vec::new()), primitive: None, prepared: true, proof: default(),
            display_visibility }
    }

    pub(crate) fn ready(&self) -> bool { self.prepared }

    fn owns_group(&self, world: &World) -> bool {
        world.get::<NodeSurfaceCandidate>(self.group).is_some_and(|marker| marker.node == self.node)
            && world.get::<ChildOf>(self.group).map(ChildOf::parent) == Some(self.node)
            && world.get::<Transform>(self.group) == Some(&Transform::IDENTITY)
            && world.get::<VisibilityPair>(self.group).map(|pair| pair.forced) == self.forced_group
            && paired_group_owned(world, self.group)
    }

    fn owns_hidden_group(&self, world: &World) -> bool {
        self.owns_group(world) && paired_visibility_matches(world, self.group, Visibility::Hidden)
    }

    fn group_for_source(&mut self, world: &mut World, base: &NodeSurfaces, source: Entity) -> Result<Entity, String> {
        candidate_parent_for_source(world, self.node, self.group, &mut self.forced_group, base, source)
    }

    /// 图元及骨骼绑定按预算准备，直接图元也使用来源真实索引而非假定从零开始。
    pub(crate) fn prepare(&mut self, world: &mut World, base: &NodeSurfaces,
        asset: &MeshCandidateAsset, node: usize, entity: Entity, expected_morph: Option<&[f32]>,
        budget: usize) -> Result<(), String> {
        if self.node != entity || !self.owns_hidden_group(world) || !base.owns_group(world) {
            return Err("候选或原表面组已被其他操作接管".into());
        }
        if self.cursor == 0 && self.primitive.is_none() {
            self.display_visibility = base.display_visibility();
        } else if self.display_visibility != base.display_visibility() {
            return Err("候选来源的显示权已变化".into());
        }
        let count = world.get::<Children>(self.group).map_or(0, |children| children.len())
            + self.forced_group.and_then(|group| world.get::<Children>(group)).map_or(0, |children| children.len());
        if count != self.cursor {
            return Err("候选表面组包含外部实体或已有图元被移走".into());
        }
        if self.prepared { return Ok(()); }
        let Some((count, _)) = asset.primitive(world, node, base.primitive_index(0).ok_or("原节点没有图元")?)? else { return Ok(()); };
        if !base.accepts_primitive_count(count) || count != self.bounds.len() {
            return Err("候选图元数量与原节点不一致".into());
        }
        let mut remaining = budget;
        while remaining > 0 {
            if self.cursor == base.originals.len() { self.prepared = true; return Ok(()); }
            let weights = world.get::<MorphWeights>(entity);
            let matches = match expected_morph {
                Some(expected) => default_morph_matches(Some(expected), weights),
                None => weights.is_none_or(|weights| weights.weights().iter().all(|weight| *weight == 0.0)),
            };
            if !matches {
                return Err("形态姿态与文件静置权重不一致，请重新进入编辑".into());
            }
            if self.primitive.is_none() {
                let index = base.primitive_index(self.cursor).ok_or("原图元索引不连续")?;
                let Some((_, mesh)) = asset.primitive(world, node, index)? else { return Ok(()); };
                let source = *base.originals.get(&index).ok_or("候选图元没有对应原实体")?;
                if let Some(MeshMorphWeights::Reference(parent)) = world.get::<MeshMorphWeights>(source)
                    && *parent != entity { return Err("图元的形态绑定不是当前节点，请先恢复基础形态".into()); }
                let bounds = *self.bounds.get(index).ok_or("候选图元缺少范围")?;
                if base.primitive_group(world, source).is_none() {
                    return Err("候选来源图元已被其他操作接管".into());
                }
                let copy = PrimitiveCopy::new(world, source, mesh.clone(), bounds, false)?;
                let source_mesh = world.get::<Mesh3d>(source).ok_or("原图元网格已失效")?.0.clone();
                if !self.proof.record(world, base, index, source_mesh, mesh, bounds)? { return Ok(()); }
                self.primitive = Some(copy);
                remaining -= 1;
            }
            let index = base.primitive_index(self.cursor).ok_or("候选图元索引不连续")?;
            if let Some(single) = self.proof.items.get(&index) {
                let Some((_, current)) = asset.primitive(world, node, single.index)? else { return Ok(()); };
                if current.id() != single.mesh.id() { return Err("等待中的候选网格已变化".into()); }
                if world.get::<Mesh3d>(single.source).is_none_or(|mesh| mesh.0.id() != single.source_mesh.id()) {
                    return Err("等待中的原图元网格句柄已变化".into());
                }
                let Some(meshes) = world.get_resource_ref::<Assets<Mesh>>() else { return Ok(()); };
                let versions = world.resource::<mesh_asset_versions::MeshAssetVersions>();
                if !versions.caught_up(meshes.last_changed()) { return Ok(()); }
                let current = versions.pair(single.source_mesh.id(), single.mesh.id()).ok_or("原图元或候选网格监听已失效")?;
                if current != single.versions {
                    return Err("原图元或候选网格在准备期间发生变化".into());
                }
            }
            if !self.primitive.as_mut().expect("已准备图元").advance(world, &mut remaining)? { return Ok(()); }
            let source = base.primitive_index(self.cursor).and_then(|index| base.originals.get(&index)).copied()
                .ok_or("候选来源图元已失效")?;
            if !self.owns_hidden_group(world) || !base.owns_group(world)
                || base.primitive_group(world, source).is_none()
            {
                return Err("候选或原表面组在准备期间被接管".into());
            }
            let parent = self.group_for_source(world, base, source)?;
            let child = self.primitive.take().expect("已准备图元").spawn(world, parent)?;
            self.proof.items.get_mut(&index).unwrap().child = Some(child);
            if base.originals.len() > 1 { group_watch::track(world, self.group, child); }
            // 创建回调也可能重挂组或图元；失败时交给有界退休流程保留外部对象。
            if !self.owns_hidden_group(world) || !base.owns_group(world)
                || base.primitive_group(world, source).is_none()
                || world.get::<ChildOf>(child).map(ChildOf::parent) != Some(parent)
                || world.get::<primitive_copy::CandidatePrimitive>(child).is_none_or(|marker| marker.group != parent)
                || world.get::<CandidateSource>(child).is_none_or(|marker| marker.group != parent || marker.original != source)
            { return Err("候选图元在创建期间被其他操作接管".into()); }
            self.cursor += 1;
        }
        Ok(())
    }
}

type PreviewCandidate = CandidateLifecycle<Option<(Identity, bool)>, Option<Arc<AnimationDocument>>>;
type Visible = PreviewCandidate;
type PreviewSlot = CandidateSlot<Option<(Identity, bool)>, Option<Arc<AnimationDocument>>>;

struct FailedVersion {
    document: Arc<AnimationDocument>,
    root: Option<Entity>,
    generation: Option<u64>,
    recovery: Option<history::RecoverySource>,
}

impl FailedVersion {
    fn matches(&self, document: &Arc<AnimationDocument>, root: Option<Entity>, generation: Option<u64>) -> bool {
        Arc::ptr_eq(&self.document, document) && self.root == root && self.generation == generation
    }
}

#[derive(Default)]
struct Retired {
    base: Option<NodeSurfaces>,
    identity: Option<Identity>,
    asset: Option<RetiredMeshCandidate>,
    history: Option<history::History>,
    prepared: Option<history::Prepared>,
    displayed: Option<DisplayedModelDocument>,
}

#[derive(Resource, Default)]
pub(crate) struct SurfaceProjection {
    base: Option<NodeSurfaces>,
    identity: Option<Identity>,
    slot: PreviewSlot,
    baseline: Option<Visible>,
    baseline_failed: bool,
    retired: Option<Retired>,
    retire_task: Option<Task<()>>,
    history: Option<history::History>,
    history_asset: Option<MeshCandidateAsset>,
    failed_document: Option<FailedVersion>,
}

impl SurfaceProjection {
    pub(crate) fn prepared_placement(&self, document: &Arc<AnimationDocument>, node: usize, entity: Entity, world: Mat4,
        ticket: u64) -> Option<Arc<AnimationDocument>> {
        let visible = self.slot.visible()?;
        let (identity, false) = visible.identity().as_ref()? else { return None; };
        if !self.base.as_ref()?.in_place() || !Arc::ptr_eq(&identity.document, document)
            || identity.node != node || identity.entity != entity || identity.world != world
            || identity.ticket != ticket || visible.is_position_preview() { return None; }
        visible.metadata()?.clone()
    }

    /// 只有同一标签、来源、实例和手势已显示的正式文档能进入历史。临时顶点组没有文档。
    pub(crate) fn prepared_gesture(&self, document: &Arc<AnimationDocument>, node: usize, entity: Entity, world: Mat4,
        ticket: u64, owner: &feathrise_editor_animation_model::resources::MeshGeometryTarget) -> Option<Arc<AnimationDocument>> {
        let visible = self.slot.visible()?;
        let (identity, false) = visible.identity().as_ref()? else { return None; };
        if !Arc::ptr_eq(&identity.document, document) || identity.node != node || identity.entity != entity
            || identity.world != world || identity.ticket != ticket || identity.root != owner.root
            || identity.tab != owner.tab || identity.generation != owner.generation || visible.is_position_preview()
        { return None; }
        visible.metadata()?.clone()
    }

    pub(super) fn quiescent(&self) -> bool {
        self.base.is_none() && self.slot.loading().is_none() && !self.slot.retiring()
            && self.slot.visible().is_none() && self.baseline.is_none()
            && self.history.is_none()
    }

    pub(super) fn blocks_document(&self, document: &Arc<AnimationDocument>, root: Entity, generation: u64) -> bool {
        self.failed_document.as_ref().is_some_and(|failed| failed.matches(document, Some(root), Some(generation)))
    }

    /// 历史交接期间延迟还原编辑姿态，避免退出操作让临时静态蒙皮显示错误。
    pub(super) fn held_modeling_node(&self) -> Option<Entity> {
        self.history.as_ref()?;
        self.identity.as_ref().map(|identity| identity.entity)
    }
}

pub(super) fn install(app: &mut App) {
    mesh_asset_versions::install(app); // 场景直接图元与独立预览消费同一份事件收口凭据。
    mesh_asset_versions::install_gltf_assets(app); // 同一帧的源文件通知也须在画面采用前收口。
    app.add_message::<SurfaceChange>()
        .init_resource::<SurfaceProjection>()
        .add_systems(Update, candidate_lifecycle::release_retained_assets)
        .add_systems(Update, verify_visible.before(crate::authoring::mesh_edit::MeshEditInput)
            .in_set(crate::SceneEditorSystemSet::Input))
        .add_systems(Update, prepare
            .after(crate::authoring::mesh_edit::MeshEditInput)
            .after(feathrise_editor_animation_model::assembly::AnimationSystems::Drive)
            .in_set(crate::SceneEditorSystemSet::Tasks))
        .add_systems(PostUpdate, adopt
            .after(TransformSystems::Propagate)
            .after(mesh_asset_versions::collect)
            .after(mesh_asset_versions::world_collect)
            .after(mesh_asset_versions::gltf_collect)
            .before(VisibilitySystems::VisibilityPropagate));
}

fn notify_primitive(world: &mut World, entity: Entity) {
    if let Some(mut changes) = world.get_resource_mut::<Messages<SurfaceChange>>() {
        changes.write(SurfaceChange::Primitive(entity));
    }
}

fn identify(world: &World, document: &Arc<AnimationDocument>, node: usize,
    entity: Entity, transform: Mat4, ticket: u64) -> Option<Identity> {
    let state = world.get_resource::<MeshEditState>()?;
    let base = state.projection_base()?;
    if let Some(root) = state.placement_surface_root() {
        if root != entity || base.node != node || !Arc::ptr_eq(&base.document, document)
            || !world.get::<feathrise_scene::ScenePlacementInstance>(root).is_some_and(|p| p.is_active() && p.asset_target().is_builtin_mesh()) {
            return None;
        }
        return Some(Identity { document: document.clone(), entity, root, node, world: transform,
            ticket, tab: base.tab, generation: root.to_bits() });
    }
    let preview = world.get_resource::<AssetPreviewState>()?;
    if preview.selected_tab != Some(base.tab) { return None; }
    let editor = world.get_resource::<AnimationEditorState>()?;
    if editor.active.as_deref() != Some(base.source.as_path()) { return None; }
    let session = editor.sessions.get(&base.source)?;
    if session.source_changed || !Arc::ptr_eq(&session.document, document) { return None; }
    let displayed = preview.modeling_base_document(document)?;
    let (model, root) = preview.modeling_base()?;
    if displayed.root != root || model.scene_nodes.get(&node)?.entity != entity {
        return None;
    }
    Some(Identity { document: document.clone(), node, entity, world: transform, ticket, root, tab: base.tab,
        generation: displayed.generation })
}

fn set_status(world: &mut World, identity: &Identity, status: ModelGestureStatus) {
    if let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() {
        preview.gesture_receipt = Some(ModelGestureReceipt { document: identity.document.clone(),
            node: identity.node, entity: identity.entity, world: identity.world, ticket: identity.ticket, status });
    }
}

/// 独立模型与场景内置网格的回执必须和当前实际显示的手势一致。
pub(crate) fn confirmed_gesture(preview: &AssetPreviewState, candidate: &crate::authoring::mesh_edit::NativeSurfaceCandidate)
    -> Option<ModelGestureStatus> {
    let status = preview.gesture_status(&candidate.document, candidate.node, candidate.entity, candidate.world, candidate.ticket)?;
    confirmed_status(status, preview.displayed_gesture_matches(&candidate.document, candidate.node,
        candidate.entity, candidate.world, candidate.ticket))
}

fn mark_displayed(world: &mut World, identity: &Identity) {
    if let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() {
        preview.displayed_gesture = Some(DisplayedModelGesture { document: identity.document.clone(),
            node: identity.node, entity: identity.entity, world: identity.world, ticket: identity.ticket });
    }
}

fn record_gesture(world: &mut World, identity: &Identity, update: GestureUpdate) {
    match &update {
        GestureUpdate::Displayed | GestureUpdate::Visible => mark_displayed(world, identity),
        GestureUpdate::Unchanged => {
            if let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() { preview.displayed_gesture = None; }
        }
        _ => {}
    }
    if let Some(status) = update.into_receipt() { set_status(world, identity, status); }
}

/// 输入不能沿用上一帧的可见回执。暂缺来源或资产事件只撤回确认资格，保留原画面等候复核。
fn verify_visible(world: &mut World) {
    let Some(candidate) = world.get_resource::<MeshEditState>().and_then(MeshEditState::native_surface_candidate) else { return; };
    if !world.get_resource::<AssetPreviewState>().is_some_and(|preview| matches!(preview.gesture_status(
        &candidate.document, candidate.node, candidate.entity, candidate.world, candidate.ticket),
        Some(ModelGestureStatus::Visible))) { return; }
    let identity = identify(world, &candidate.document, candidate.node, candidate.entity, candidate.world, candidate.ticket);
    group_watch::flush(world);
    let surface = world.resource::<SurfaceProjection>();
    let verified = surface.base.as_ref().zip(identity.as_ref()).is_some_and(|(base, identity)| {
        !surface.baseline_failed && surface.identity.as_ref().is_some_and(|current| current.same_target(identity))
            && world.get::<GlobalTransform>(identity.entity).is_some_and(|pose| pose.to_matrix() == identity.world)
            && default_morph_matches(identity.document.morph_weights(identity.node), world.get::<MorphWeights>(identity.entity))
            && matches!(surface.slot.gesture_proof(world, base, &Some((identity.clone(), false))), Ok(GestureUpdate::Visible))
    });
    if !verified && let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>()
        && let Some(receipt) = &mut preview.gesture_receipt { receipt.status = ModelGestureStatus::Pending; }
}

fn status_is_final(world: &World, identity: &Identity) -> bool {
    world.get_resource::<AssetPreviewState>().and_then(|preview| preview.gesture_status(
        &identity.document, identity.node, identity.entity, identity.world, identity.ticket))
        .is_some_and(|status| matches!(status, ModelGestureStatus::Visible | ModelGestureStatus::Unchanged | ModelGestureStatus::Failed(_)))
}

/// 只切换仍属于当前节点的组；被接管的基础候选不能阻止原表面回退。
fn restore_group_visibility(world: &mut World, surface: &SurfaceProjection, show_baseline: bool) -> bool {
    let node = surface.base.as_ref().map(|base| base.node);
    let baseline = surface.baseline.as_ref().and_then(Visible::group);
    let visible = surface.slot.visible().and_then(Visible::group);
    let owned_candidate = |world: &World, candidate: &Visible| candidate.owns_surface(world)
        && candidate.group().is_some_and(|group| node.is_some_and(|node|
            world.get::<NodeSurfaceCandidate>(group).is_some_and(|marker| marker.node == node))
                && world.get::<Visibility>(group).is_some_and(|visibility|
                    paired_visibility_matches(world, group, *visibility)));
    let baseline_owned = surface.baseline.as_ref().is_some_and(|candidate| owned_candidate(world, candidate));
    let visible_owned = surface.slot.visible().is_some_and(|candidate| owned_candidate(world, candidate));
    let mut conflict = baseline.is_some() && !baseline_owned || visible.is_some() && !visible_owned;
    if let Some(base) = &surface.base {
        if base.owns_group(world) {
            let visibility = if show_baseline && baseline_owned { Visibility::Hidden } else { base.display_visibility() };
            conflict |= !set_paired_visibility(world, base.group, visibility);
        } else { conflict = true; }
    }
    if baseline_owned {
        let visibility = if show_baseline { surface.base.as_ref().unwrap().display_visibility() } else { Visibility::Hidden };
        conflict |= !set_paired_visibility(world, baseline.unwrap(), visibility);
    }
    if visible_owned {
        conflict |= !set_paired_visibility(world, visible.unwrap(), Visibility::Hidden);
    }
    conflict
}

fn show_rest(world: &mut World, surface: &mut SurfaceProjection) {
    let conflict = restore_group_visibility(world, surface, true);
    if let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() {
        preview.displayed_gesture = None;
        if conflict { preview.status = "编辑期间表面组已被接管，已保留相关实体".into(); }
    }
}

fn show_original(world: &mut World, surface: &mut SurfaceProjection) {
    let conflict = restore_group_visibility(world, surface, false);
    if let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() {
        preview.modeling_surface_active = false;
        preview.modeling_surface = None;
        preview.modeling_surface_failure = None;
        preview.displayed_gesture = None;
        if conflict { preview.status = "编辑期间表面组已被接管，已保留相关实体".into(); }
    }
}

fn retire_loading(_world: &mut World, surface: &mut SurfaceProjection) -> bool {
    surface.slot.cancel_loading();
    if surface.retired.is_some() { return false; }
    surface.slot.retire_loading()
}

fn retire_visible(world: &mut World, surface: &mut SurfaceProjection) -> bool {
    if surface.retired.is_some() { return false; }
    let _ = world;
    surface.slot.retire_visible()
}

fn retire_baseline(world: &mut World, surface: &mut SurfaceProjection) -> bool {
    if surface.retired.is_some() || surface.slot.retiring() { return false; }
    let Some(baseline) = surface.baseline.take() else { return true; };
    match retire_owned_visible(world, surface, baseline) {
        Ok(()) => true,
        Err(baseline) => { surface.baseline = Some(baseline); false }
    }
}

fn retire_owned_visible(_world: &mut World, surface: &mut SurfaceProjection, visible: Visible) -> Result<(), Visible> {
    surface.slot.retire_owned(visible)
}

/// 可见资产未收口时保留原画面；确认真实变更后才归还原图元并逐步退休旧候选。
fn displayed_assets_ready(world: &mut World, surface: &mut SurfaceProjection) -> bool {
    let mut ready = true;
    let mut error = None;
    for candidate in [surface.baseline.as_ref(), surface.slot.visible()].into_iter().flatten() {
        match candidate.watched_assets_ready(world) {
            Ok(value) => ready &= value,
            Err(value) => { error = Some(value); break; }
        }
    }
    let Some(error) = error else { return ready; };
    let source = surface.identity.as_ref().and_then(|identity| {
        let preview = world.get_resource::<AssetPreviewState>()?;
        if preview.selected_tab != Some(identity.tab) || preview.scene_root() != Some(identity.root)
            || preview.model.as_ref().is_none_or(|model| model.generation != identity.generation) { return None; }
        let host = world.get_resource::<feathrise_editor_animation_model::host::AnimationHost>()?;
        Some(host.asset_root().join(preview.selected_path.as_ref()?))
    });
    if let Some(source) = source && let Some(mut editor) = world.get_resource_mut::<AnimationEditorState>()
        && editor.active.as_ref() == Some(&source) && let Some(session) = editor.sessions.get_mut(&source) {
        session.mesh_visual_conflict = true;
    }
    surface.slot.cancel_loading();
    show_original(world, surface);
    base_failure(world, surface, error);
    if let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>()
        && let Some(displayed) = preview.displayed_document.as_mut() { displayed.valid = false; }
    if surface.slot.loading().is_some() { retire_loading(world, surface); }
    else if surface.slot.visible().is_some() { retire_visible(world, surface); }
    else if surface.baseline.is_some() { retire_baseline(world, surface); }
    false
}

fn base_failure(world: &mut World, surface: &mut SurfaceProjection, error: String) {
    surface.baseline_failed = true;
    if let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() {
        preview.modeling_surface = None;
        preview.status = format!("基础网格预览未就绪：{error}");
        if let Some(identity) = &surface.identity {
            preview.modeling_surface_failure = Some(FailedModelingBase { document: identity.document.clone(),
                node: identity.node, entity: identity.entity, world: identity.world, error });
        }
    }
}

/// 请求仍存在时允许画布证明暂缺；实体、文档、节点或根明确换代仍立即失效。
fn pending_source_matches(world: &World, document: &Arc<AnimationDocument>, node: usize,
    entity: Entity, transform: Mat4, previous: Option<&Identity>) -> bool {
    let Some(state) = world.get_resource::<MeshEditState>() else { return false; };
    let Some(base) = state.projection_base() else { return false; };
    if state.placement_surface_root().is_some() {
        return identify(world, document, node, entity, transform, 0)
            .is_some_and(|id| previous.is_none_or(|p| id.same_target(p)));
    }
    if world.get_entity(entity).is_err() || previous.is_some_and(|identity|
        !Arc::ptr_eq(&identity.document, document) || identity.node != node
            || identity.entity != entity || identity.world != transform || identity.tab != base.tab) { return false; }
    let changed_document = world.get_resource::<AnimationEditorState>().and_then(|editor| editor.sessions.get(&base.source))
        .is_some_and(|session| session.source_changed || !Arc::ptr_eq(document, &session.document));
    let changed_source = world.get_resource::<AnimationEditorState>().and_then(|editor| editor.active.as_deref())
        .is_some_and(|source| source != base.source.as_path());
    let changed_tab = world.get_resource::<feathrise_editor_animation_model::media::AssetPreviewWorkspace>()
        .and_then(|workspace| workspace.model_document()).is_some_and(|(tab, _)| tab != base.tab)
        || world.get_resource::<AssetPreviewState>().and_then(|preview| preview.selected_tab)
            .is_some_and(|tab| tab != base.tab);
    let changed_root = world.get_resource::<AssetPreviewState>().and_then(AssetPreviewState::scene_root)
        .is_some_and(|root| previous.is_some_and(|identity| root != identity.root));
    let changed_generation = world.get_resource::<AssetPreviewState>().and_then(|preview| preview.model.as_ref())
        .is_some_and(|model| previous.is_some_and(|identity| model.generation != identity.generation));
    let changed_node = world.get_resource::<AssetPreviewState>().and_then(|preview| preview.model.as_ref())
        .and_then(|model| model.scene_nodes.get(&node)).is_some_and(|current| current.entity != entity);
    !changed_document && !changed_source && !changed_tab && !changed_root && !changed_generation && !changed_node
}

/// 退休槽阻塞时也要检查最新请求，避免过期编码一直占用后台唯一席位。
fn cancel_stale_loading(world: &World, surface: &SurfaceProjection) {
    let Some(loading) = surface.slot.loading() else { return; };
    let Some((identity, baseline)) = loading.identity().as_ref() else { surface.slot.cancel_loading(); return; };
    let mesh = world.get_resource::<MeshEditState>();
    let current = if *baseline {
        mesh.and_then(MeshEditState::projection_base).is_some_and(|base|
            pending_source_matches(world, &base.document, base.node, base.entity, base.world, Some(identity)))
    } else {
        mesh.and_then(MeshEditState::native_surface_candidate).is_some_and(|candidate|
            candidate.ticket == identity.ticket && pending_source_matches(world, &candidate.document,
                candidate.node, candidate.entity, candidate.world, Some(identity)))
    };
    if !current { surface.slot.cancel_loading(); }
}

pub(super) fn prepare(world: &mut World) {
    world.resource_scope(|world, mut surface: Mut<SurfaceProjection>| {
        cancel_stale_loading(world, &surface);
        if surface.retire_task.as_mut().is_some_and(|task| check_ready(task).is_some()) { surface.retire_task = None; }
        if surface.retire_task.is_none() && let Some(retired) = surface.retired.take() {
            surface.retire_task = Some(IoTaskPool::get().spawn(async move {
                drop((retired.base, retired.identity, retired.asset, retired.history,
                    retired.prepared, retired.displayed));
            }));
        }
        let retired = surface.slot.retire_step(world, BUDGET);
        if matches!(retired, Ok(false)) { return; }
        if let Err(error) = retired {
            if let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() {
                preview.status = format!("候选回收已停止：{error}");
            }
            return; // 冲突组及其资产已转交托管，本帧不再继续切换画面。
        }
        if history::prepare(world, &mut surface) { return; }

        let same_request = world.get_resource::<MeshEditState>().and_then(MeshEditState::projection_base)
            .is_some_and(|base| pending_source_matches(world, &base.document, base.node, base.entity,
                base.world, surface.identity.as_ref()));
        if surface.history_asset.as_ref().is_some_and(|asset| match world.get_resource::<AssetPreviewState>() {
            Some(preview) => match preview.model.as_ref() {
                Some(model) => asset.gltf() != Some(&model.catalog.gltf),
                None => !same_request && !matches!(&preview.content, feathrise_editor_animation_model::media::AssetPreviewContent::Model { .. }),
            },
            None => !same_request,
        })
        {
            if surface.retired.is_some() { return; }
            let asset = surface.history_asset.take().unwrap();
            surface.retired = Some(Retired { asset: Some(asset.retire(world.resource::<EmbeddedAssetRegistry>())), ..default() });
            return;
        }

        let mesh = world.get_resource::<MeshEditState>();
        let confirming = mesh.is_some_and(MeshEditState::confirming_placement);
        let request = mesh.and_then(MeshEditState::projection_base);
        let candidate = mesh.and_then(MeshEditState::native_surface_candidate);
        let base_wanted = request.as_ref().and_then(|base| identify(world,
            &base.document, base.node, base.entity, base.world, 0));
        let wanted = candidate.as_ref().and_then(|candidate| identify(world,
            &candidate.document, candidate.node, candidate.entity, candidate.world, candidate.ticket));
        if request.as_ref().is_some_and(|base|
            pending_source_matches(world, &base.document, base.node, base.entity, base.world, surface.identity.as_ref())) {
            if !displayed_assets_ready(world, &mut surface) { return; }
            if base_wanted.is_none() {
                // 保持原可见组和候选，但不公布就绪、失败或新的手势回执。
                return;
            }
        }
        if let Some(candidate) = candidate.as_ref().filter(|_| wanted.is_none()) {
            let root = world.get_resource::<AssetPreviewState>().and_then(AssetPreviewState::scene_root)
                .unwrap_or(Entity::PLACEHOLDER);
            let generation = world.get_resource::<AssetPreviewState>().and_then(|preview| preview.model.as_ref())
                .map_or(0, |model| model.generation);
            let tab = request.as_ref().map_or(0, |base| base.tab);
            let identity = Identity { document: candidate.document.clone(), node: candidate.node,
                entity: candidate.entity, world: candidate.world, ticket: candidate.ticket, root, generation, tab };
            set_status(world, &identity, ModelGestureStatus::Failed("模型来源或文档版本已变化，请重新进入编辑".into()));
        }
        let same_target = base_wanted.as_ref().zip(surface.identity.as_ref())
            .is_some_and(|(a, b)| a.same_target(b));
        if base_wanted.is_none() || surface.identity.is_some() && !same_target {
            show_original(world, &mut surface);
            if surface.slot.loading().is_some() && !retire_loading(world, &mut surface) { return; }
            if surface.slot.visible().is_some() && !retire_visible(world, &mut surface) { return; }
            if surface.baseline.is_some() && !retire_baseline(world, &mut surface) { return; }
            if surface.retired.is_some() || surface.slot.retiring() { return; }
            if let Some(base) = surface.base.as_mut() && !base.unwrap_step(world) { return; }
            if let Some(base) = surface.base.take() {
                if base.restore_invalid && let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() {
                    preview.status = "编辑期间节点层级或表面归属发生变化，已保留相关实体；请检查场景层级".into();
                }
                surface.retired = Some(Retired { base: Some(base), identity: surface.identity.take(), ..default() });
                surface.baseline_failed = false;
                return;
            }
            surface.identity = None;
            surface.baseline_failed = false;
            if candidate.is_none() {
                if let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() { preview.gesture_receipt = None; }
            }
        }
        if surface.retired.is_some() { return; }

        // 静置蒙皮基准属于文件会话；普通手势和场景实例共用同一套失效与撤回逻辑。
        let preparing_baseline = surface.slot.loading().and_then(|candidate| candidate.identity().as_ref())
            .is_some_and(|(_, baseline)| *baseline);
        if !preparing_baseline && let Some(base) = surface.base.as_ref() {
            let fallback = surface.baseline.as_ref().and_then(Visible::group).unwrap_or(base.group);
            let requested = wanted.clone().map(|identity| Some((identity, false)));
            let was_visible = surface.slot.visible().is_some();
            match surface.slot.sync_gesture(world, requested.as_ref(), same_target && confirming, fallback) {
                Ok(false) if was_visible || surface.slot.retiring() => {
                    if surface.slot.visible().is_none() && let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() {
                        preview.displayed_gesture = None;
                    }
                    return;
                }
                Ok(_) => {}
                Err(error) => { show_original(world, &mut surface); base_failure(world, &mut surface, error); return; }
            }
        }

        let Some(base_identity) = base_wanted else { return; };
        if let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() {
            preview.modeling_surface_active = true;
        }
        if surface.identity.is_none() {
            surface.identity = Some(base_identity.clone());
            surface.base = NodeSurfaces::begin(world, base_identity.entity);
            if surface.base.is_none() { base_failure(world, &mut surface, "原节点已失效".into()); return; }
        }
        if surface.baseline_failed { return; }
        if let Some(base) = surface.base.as_mut() {
            match base.wrap_step(world) {
                Ok(false) => return,
                Ok(true) => {},
                Err(error) => { show_original(world, &mut surface); base_failure(world, &mut surface, error); return; }
            }
        }
        if surface.base.as_ref().is_some_and(|base| base.requires_unskinned) && surface.baseline.is_none() {
            let surface = &mut *surface;
            let base = surface.base.as_ref().expect("文件基准已有原表面");
            let node = base_identity.node;
            let document = base_identity.document.clone();
            let error = match surface.slot.prepare_document(world, base, node, Some((base_identity, true)),
                document.morph_weights(node), BUDGET, |_| {
                    let document = document.clone();
                    async move { Ok(Some((document, None))) }
                }) {
                Ok(CandidateProgress::Pending | CandidateProgress::Ready) => return,
                Ok(CandidateProgress::Unchanged) => "基础网格没有编码结果".into(),
                Err(error) => error,
            };
            base_failure(world, surface, error);
            retire_loading(world, surface);
            return;
        }
        let ready = surface.base.as_ref().is_some_and(|base| base.in_place())
            || world.get_resource::<AssetPreviewState>().is_some_and(|preview|
            preview.modeling_base_mesh_ready(&base_identity.document, base_identity.node,
                base_identity.entity, base_identity.world));
        if !ready { return; }
        let Some(identity) = wanted else { return; };
        if status_is_final(world, &identity) { return; }
        set_status(world, &identity, ModelGestureStatus::Pending);
        let Some(candidate) = candidate else { return; };
        let node = identity.node;
        let surface = &mut *surface;
        let base = surface.base.as_ref().expect("已核实的网格来源");
        let fallback = surface.baseline.as_ref().and_then(Visible::group).unwrap_or(base.group);
        let update = surface.slot.prepare_gesture(world, base, fallback, node, Some((identity.clone(), false)),
            identity.document.morph_weights(node), BUDGET, |cancel| async move {
                Ok(candidate.prepare(&cancel)?.map(|document| (document.clone(), Some(document))))
            });
        record_gesture(world, &identity, update);
    });
}

fn default_morph_matches(expected: Option<&[f32]>, actual: Option<&MorphWeights>) -> bool {
    match (expected, actual) {
        (None, None) => true,
        (Some(expected), Some(actual)) => expected == actual.weights(),
        _ => false,
    }
}

/// Transform 已传播后再核对冻结姿态；同一帧只翻转两个父级的显隐。
pub(super) fn adopt(world: &mut World) {
    world.resource_scope(|world, mut surface: Mut<SurfaceProjection>| {
        if surface.base.as_ref().is_some_and(|base| base.originals.len() > 1) { group_watch::flush(world); }
        history::adopt(world, &mut surface);
        if surface.history.is_some() { return; }
        let Some(request) = world.get_resource::<MeshEditState>().and_then(MeshEditState::projection_base) else { return; };
        if pending_source_matches(world, &request.document, request.node, request.entity, request.world, surface.identity.as_ref())
            && !displayed_assets_ready(world, &mut surface) { return; }
        let Some(base_identity) = identify(world, &request.document, request.node, request.entity, request.world, 0) else { return; };
        if surface.identity.as_ref().is_none_or(|identity| !identity.same_target(&base_identity))
            || surface.base.as_ref().is_none_or(|base| base.cursor != 0) || surface.baseline_failed
        { return; }
        if world.get::<GlobalTransform>(base_identity.entity).is_none_or(|value| value.to_matrix() != base_identity.world) {
            base_failure(world, &mut surface, "模型姿态已变化，请重新进入网格编辑".into());
            return;
        }
        if !default_morph_matches(base_identity.document.morph_weights(base_identity.node),
            world.get::<MorphWeights>(base_identity.entity)) {
            // 静置值可由节点或网格指定，不能将动画停止误当作所有形态都归零。
            base_failure(world, &mut surface, "形态姿态与文件静置权重不一致，请重新进入网格编辑".into());
            return;
        }
        let already_ready = surface.base.as_ref().is_some_and(|base| base.in_place())
            || world.get_resource::<AssetPreviewState>().is_some_and(|preview|
            preview.modeling_base_mesh_ready(&base_identity.document, base_identity.node,
                base_identity.entity, base_identity.world));
        if !already_ready && !surface.base.as_ref().unwrap().requires_unskinned {
            if let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() {
                preview.modeling_surface = Some(DisplayedModelingBase { document: base_identity.document.clone(),
                    node: base_identity.node, entity: base_identity.entity, world: base_identity.world });
                preview.modeling_surface_failure = None;
            }
        }
        if surface.retired.is_some() || surface.slot.retiring() { return; }
        let surface = &mut *surface;
        let base = surface.base.as_ref().expect("已核验当前表面");
        if let Some((identity, true)) = surface.slot.loading().and_then(|loading| loading.identity().clone()) {
            if !identity.same_target(&base_identity) { return; }
            match surface.slot.try_publish(world, base, base.group) {
                Ok(false) => return,
                Err(error) => {
                    base_failure(world, surface, error);
                    retire_loading(world, surface);
                    return;
                }
                Ok(true) => {}
            }
            surface.baseline = surface.slot.take_visible();
            if let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() {
                preview.modeling_surface = Some(DisplayedModelingBase { document: identity.document.clone(),
                    node: identity.node, entity: identity.entity, world: identity.world });
                preview.modeling_surface_failure = None;
            }
            return;
        }
        let Some(candidate) = world.resource::<MeshEditState>().native_surface_candidate() else { return; };
        let Some(identity) = identify(world, &candidate.document, candidate.node, candidate.entity,
            candidate.world, candidate.ticket) else { return; };
        if !identity.same_target(&base_identity) || status_is_final(world, &identity) { return; }
        let fallback = surface.baseline.as_ref().and_then(Visible::group).unwrap_or(base.group);
        match surface.slot.adopt_gesture(world, base, fallback, identity.node, &Some((identity.clone(), false))) {
            Ok(update) => record_gesture(world, &identity, update),
            Err(error) => { show_original(world, surface); base_failure(world, surface, error); }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn modeling_base_accepts_nonzero_file_default_and_rejects_other_pose() {
        let default = MorphWeights::new(vec![0.5], None).unwrap();
        let animated = MorphWeights::new(vec![0.9], None).unwrap();
        assert!(default_morph_matches(Some(&[0.5]), Some(&default)));
        assert!(!default_morph_matches(Some(&[0.5]), Some(&animated)));
        assert!(!default_morph_matches(Some(&[0.5]), None));
        assert!(!default_morph_matches(None, Some(&default)));
        assert!(default_morph_matches(None, None));
    }

    fn document() -> Arc<AnimationDocument> {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../feathrise_editor_animation/tests/fixtures/animation_preview/skinned_rig.glb");
        Arc::new(AnimationDocument::load(&path).unwrap())
    }

    #[test]
    fn stale_candidate_is_cancelled_before_a_busy_retirement_can_finish() {
        let world = World::new();
        let cancel = Arc::new(AtomicBool::new(false));
        let task_cancel = cancel.clone();
        let (started, running) = std::sync::mpsc::sync_channel(1);
        let (finished, observed) = std::sync::mpsc::sync_channel(1);
        let task = AsyncComputeTaskPool::get_or_init(bevy::tasks::TaskPool::new).spawn(async move {
            started.send(()).unwrap();
            while !task_cancel.load(Ordering::Acquire) { std::thread::yield_now(); }
            finished.send(()).unwrap();
            Err::<Option<(candidate_asset::PreparedMeshAsset, Option<Arc<AnimationDocument>>)>, _>("候选已取消".to_owned())
        });
        running.recv_timeout(std::time::Duration::from_secs(5)).expect("真实候选未开始");
        let identity = Identity { document: document(), node: 0, entity: Entity::PLACEHOLDER,
            world: Mat4::IDENTITY, ticket: 1, root: Entity::PLACEHOLDER, generation: 1, tab: 1 };
        let mut surface = SurfaceProjection { retired: Some(Retired::default()), ..default() };
        surface.slot.loading = Some(PreviewCandidate::new_cancellable(Some((identity, false)), task, cancel.clone()));
        cancel_stale_loading(&world, &surface);
        observed.recv_timeout(std::time::Duration::from_secs(5)).expect("过期候选未收到取消");
        assert!(cancel.load(Ordering::Acquire));
        assert!(surface.retired.is_some(), "不应等待退休槽清空后才取消旧工作");
    }

    #[test]
    fn same_request_survives_temporarily_missing_display_proof_but_source_change_cancels() {
        let mut world = World::new();
        let root = world.spawn_empty().id();
        let entity = world.spawn_empty().id();
        let document = document();
        let mut mesh = MeshEditState::default();
        mesh.set_model_target_for_test(document.clone(), root, 0, entity, Mat4::IDENTITY);
        world.insert_resource(mesh);
        world.insert_resource(AssetPreviewState::default()); // 同一请求仍在，完整 Scene0 画面暂未认领。
        world.insert_resource(AnimationEditorState::default()); // 文档票据也暂未发布。
        let cancel = Arc::new(AtomicBool::new(false));
        let task_cancel = cancel.clone();
        let (started, running) = std::sync::mpsc::sync_channel(1);
        let (finished, observed) = std::sync::mpsc::sync_channel(1);
        let task = AsyncComputeTaskPool::get_or_init(bevy::tasks::TaskPool::new).spawn(async move {
            started.send(()).unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !task_cancel.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
                std::thread::yield_now();
            }
            finished.send(()).unwrap();
            Err::<Option<(candidate_asset::PreparedMeshAsset, Option<Arc<AnimationDocument>>)>, _>("候选已结束".to_owned())
        });
        running.recv_timeout(std::time::Duration::from_secs(5)).expect("真实候选未开始");
        let identity = Identity { document: document.clone(), node: 0, entity, world: Mat4::IDENTITY, ticket: 0, root, generation: 1, tab: 1 };
        let mut surface = SurfaceProjection { retired: Some(Retired::default()), ..default() };
        surface.slot.loading = Some(PreviewCandidate::new_cancellable(Some((identity, true)), task, cancel.clone()));
        assert!(identify(&world, &document, 0, entity, Mat4::IDENTITY, 0).is_none(), "夹具必须真实缺少画面凭据");
        cancel_stale_loading(&world, &surface);
        assert!(!cancel.load(Ordering::Acquire), "同一请求等待画面时不能中断后台候选");
        let model_path = document.source_path().to_path_buf();
        let mut session = feathrise_editor_animation_model::resources::Session::new((*document).clone());
        session.document = document.clone();
        {
            let mut editor = world.resource_mut::<AnimationEditorState>();
            editor.active = Some(model_path.clone());
            editor.sessions.insert(model_path.clone(), session);
            editor.rig_preview = Some(feathrise_editor_animation_model::request::RigPreviewRequest {
                ticket: 1, source: PathBuf::from("external-action.glb"), ready: false, failed: false,
                request: feathrise_editor_animation_model::request::PreviewRigAnimation {
                    model_path: "model.glb".into(), animation_path: "external-action.glb".into(), clip_index: 0,
                    host_path: "model.glb".into(), host_generation: 1, host_tab: 1,
                    asset_root: PathBuf::new(), recheck_source: false },
            });
        }
        for ready in [false, true] {
            world.resource_mut::<AnimationEditorState>().rig_preview.as_mut().unwrap().ready = ready;
            cancel_stale_loading(&world, &surface);
            assert!(!cancel.load(Ordering::Acquire), "外部动作的加载及就绪不能取消同一模型候选");
        }
        world.resource_mut::<AnimationEditorState>().rig_preview = None;
        world.resource_mut::<AnimationEditorState>().active = Some(PathBuf::from("other.glb"));
        assert!(!pending_source_matches(&world, &document, 0, entity, Mat4::IDENTITY,
            surface.slot.loading().unwrap().identity().as_ref().map(|value| &value.0)),
            "切到另一来源时，即使新文档还没加载也必须识别换源");
        world.resource_mut::<AnimationEditorState>().active = None;
        let other = Arc::new((*document).clone());
        world.resource_mut::<MeshEditState>().set_model_target_for_test(other, root, 0, entity, Mat4::IDENTITY);
        cancel_stale_loading(&world, &surface);
        assert!(cancel.load(Ordering::Acquire), "同路径不同文档身份必须取消旧候选");
        observed.recv_timeout(std::time::Duration::from_secs(5)).expect("过期候选未结束");
    }

    #[test]
    fn prepare_keeps_visible_surface_and_worker_while_proof_is_temporarily_missing() {
        use feathrise_editor_animation_model::{media::{AssetPreviewContent, AssetPreviewModelSession,
            AssetPreviewPhase, AssetPreviewSceneNode}, resources::Session};
        let mut world = World::new();
        let root = world.spawn((Transform::IDENTITY, Visibility::Inherited)).id();
        let node = world.spawn((Transform::IDENTITY, Visibility::Inherited, ChildOf(root))).id();
        let original = world.spawn((NodeSurfaceGroup { node }, Transform::IDENTITY,
            Visibility::Hidden, ChildOf(node))).id();
        let shown = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY,
            Visibility::Inherited, ChildOf(node))).id();
        let document = document();
        let identity = Identity { document: document.clone(), node: 0, entity: node,
            world: Mat4::IDENTITY, ticket: 0, root, generation: 1, tab: 1 };
        let mut mesh = MeshEditState::default();
        mesh.set_model_target_for_test(document.clone(), root, 0, node, Mat4::IDENTITY);
        world.insert_resource(mesh);
        world.insert_resource(AssetPreviewState::default());
        world.insert_resource(AnimationEditorState::default());

        let cancel = Arc::new(AtomicBool::new(false));
        let task_cancel = cancel.clone();
        let (started, running) = std::sync::mpsc::sync_channel(1);
        let (finished, observed) = std::sync::mpsc::sync_channel(1);
        let task = AsyncComputeTaskPool::get_or_init(bevy::tasks::TaskPool::new).spawn(async move {
            started.send(()).unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !task_cancel.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
                std::thread::yield_now();
            }
            finished.send(()).unwrap();
            Err::<Option<(candidate_asset::PreparedMeshAsset, Option<Arc<AnimationDocument>>)>, _>("候选已结束".to_owned())
        });
        running.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        let mut surface = SurfaceProjection { identity: Some(identity.clone()),
            base: Some(NodeSurfaces { node, direct: None, group: original, group_index: 0, group_search: 0,
                cursor: 0, restore: LinkedList::new(), restore_invalid: false, single_visibility: None,
                forced_group: None, forced_visibility: BTreeMap::new(), originals: BTreeMap::new(),
                requires_unskinned: true }),
            baseline: Some(Visible::from_visible(None, MeshCandidateAsset::test_asset(), shown, node, None)), ..default() };
        surface.slot.loading = Some(PreviewCandidate::new_cancellable(Some((identity, true)), task, cancel.clone()));
        world.insert_resource(surface);
        for _ in 0..3 {
            prepare(&mut world);
            assert!(!cancel.load(Ordering::Acquire));
            assert_eq!(world.get::<Visibility>(shown), Some(&Visibility::Inherited));
            assert_eq!(world.get::<Visibility>(original), Some(&Visibility::Hidden));
            assert!(world.resource::<SurfaceProjection>().slot.loading().is_some());
            assert!(world.resource::<AssetPreviewState>().gesture_receipt.is_none());
        }

        // 恢复同一 Scene0 和文档证明后，由真实 prepare 继续等待原任务。
        let path = document.source_path().to_path_buf();
        let mut session = Session::new((*document).clone());
        session.document = document.clone();
        let mut editor = AnimationEditorState { active: Some(path.clone()), ..default() };
        editor.sessions.insert(path, session);
        world.insert_resource(editor);
        let mut model = AssetPreviewModelSession::new(1, default());
        model.scene_ready = true;
        model.scene_nodes.insert(0, AssetPreviewSceneNode { entity: node, local_bounds: None });
        world.insert_resource(AssetPreviewState { render_visible: true, selected_tab: Some(1),
            content: AssetPreviewContent::Model { handle: default(), root, phase: AssetPreviewPhase::Ready },
            displayed_document: Some(DisplayedModelDocument { document: document.clone(), root, generation: 1,
                gltf: default(), scene: default(), valid: true, complete_root: true }), model: Some(model), ..default() });
        assert!(identify(&world, &document, 0, node, Mat4::IDENTITY, 0).is_some());
        prepare(&mut world);
        assert!(!cancel.load(Ordering::Acquire));
        assert_eq!(world.get::<Visibility>(shown), Some(&Visibility::Inherited));
        assert!(world.resource::<SurfaceProjection>().slot.loading().is_some());

        // 同一根实体也可能进入新实例代；旧任务必须取消且不能发布。
        world.resource_mut::<AssetPreviewState>().model.as_mut().unwrap().generation = 2;
        prepare(&mut world);
        assert!(cancel.load(Ordering::Acquire));
        assert!(world.resource::<SurfaceProjection>().slot.loading().is_none());
        observed.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
    }

    #[test]
    fn confirmed_history_asset_survives_missing_model_and_retires_after_source_switch() {
        use feathrise_editor_animation_model::media::AssetPreviewModelSession;
        let (mut app, asset, _mesh) = test_glb::loaded();
        let path = asset.gltf().unwrap().path().unwrap().path().to_path_buf();
        let root = app.world_mut().spawn_empty().id();
        let node = app.world_mut().spawn_empty().id();
        let document = document();
        let identity = Identity { document: document.clone(), node: 0, entity: node,
            world: Mat4::IDENTITY, ticket: 0, root, generation: 1, tab: 1 };
        let mut mesh = MeshEditState::default();
        mesh.set_model_target_for_test(document, root, 0, node, Mat4::IDENTITY);
        app.insert_resource(mesh).insert_resource(AssetPreviewState::default())
            .insert_resource(AnimationEditorState::default())
            .insert_resource(SurfaceProjection { identity: Some(identity), history_asset: Some(asset), ..default() });

        prepare(app.world_mut());
        assert!(app.world().resource::<SurfaceProjection>().history_asset.is_some());
        let registry = app.world().resource::<EmbeddedAssetRegistry>();
        let bytes = registry.remove_asset(&path).expect("缺少 model 时确认草稿的冻结来源仍须存活");
        registry.insert_asset(path.clone(), &path, bytes.value().to_vec());

        // 真正出现不同来源后，旧资产才交给原有后台退休流程。
        app.world_mut().resource_mut::<AssetPreviewState>().model = Some(AssetPreviewModelSession::new(2, default()));
        prepare(app.world_mut());
        let projection = app.world().resource::<SurfaceProjection>();
        assert!(projection.history_asset.is_none());
        assert!(projection.retired.is_some());
        assert!(app.world().resource::<EmbeddedAssetRegistry>().remove_asset(&path).is_none());
    }

    #[test]
    fn wraps_and_restores_original_primitives_in_bounded_steps() {
        let mut world = World::new();
        let node = world.spawn((Transform::IDENTITY, Visibility::Inherited)).id();
        let mut originals = Vec::new();
        for index in 0..(BUDGET * 2 + 5) {
            originals.push(world.spawn((Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(),
                Transform::IDENTITY, Visibility::Inherited,
                EmbeddedPrimitive { index, material: Some(index), inverted: false }, ChildOf(node))).id());
            if index % 3 == 0 { world.spawn((Transform::IDENTITY, ChildOf(node))); }
        }
        let unrelated = world.spawn((Transform::IDENTITY, ChildOf(node))).id();
        let original_order = world.get::<Children>(node).unwrap().to_vec();
        let mut surfaces = NodeSurfaces::begin(&mut world, node).unwrap();
        assert_eq!(world.get::<NodeSurfaceGroup>(surfaces.group).unwrap().node, node);
        assert_eq!(world.get::<ChildOf>(surfaces.group).unwrap().parent(), node);
        assert!(!surfaces.wrap_step(&mut world).unwrap());
        assert!(surfaces.originals.len() < BUDGET); // 最后一个子节点不是图元。
        while !surfaces.wrap_step(&mut world).unwrap() {}
        assert_eq!(surfaces.originals.len(), originals.len());
        assert_eq!(world.get::<ChildOf>(unrelated).unwrap().parent(), node);
        assert!(originals.iter().all(|entity| world.get::<ChildOf>(*entity).unwrap().parent() == surfaces.group));

        assert!(!surfaces.unwrap_step(&mut world));
        while !surfaces.unwrap_step(&mut world) {}
        assert!(world.get_entity(surfaces.group).is_err());
        assert!(!surfaces.restore_invalid);
        assert_eq!(&world.get::<Children>(node).unwrap()[..], original_order.as_slice());
        for (index, entity) in originals.iter().enumerate() {
            assert_eq!(world.get::<ChildOf>(*entity).unwrap().parent(), node);
            assert_eq!(world.get::<EmbeddedPrimitive>(*entity).unwrap().material, Some(index));
            assert!(world.get::<MeshMaterial3d<StandardMaterial>>(*entity).is_some());
        }
    }

    #[test]
    fn wide_mixed_node_keeps_unrelated_children_and_recovers_a_moved_group() {
        let mut world = World::new();
        let node = world.spawn_empty().id();
        let primitive = world.spawn((Mesh3d::default(),
            EmbeddedPrimitive { index: 0, material: None, inverted: false }, ChildOf(node))).id();
        let unrelated: Vec<_> = (0..BUDGET * 3)
            .map(|_| world.spawn(ChildOf(node)).id()).collect();
        let mut surfaces = NodeSurfaces::begin(&mut world, node).unwrap();
        while !surfaces.wrap_step(&mut world).unwrap() {}
        assert_eq!(world.get::<ChildOf>(primitive).unwrap().parent(), surfaces.group);
        assert!(unrelated.iter().all(|entity| world.get::<ChildOf>(*entity).unwrap().parent() == node));

        // 模拟其他系统重排兄弟，退出时应按预算重新定位并回收自己的组。
        let mut children = world.get_mut::<Children>(node).unwrap();
        let last = children.len() - 1;
        children.swap(surfaces.group_index, last);
        drop(children);
        while !surfaces.unwrap_step(&mut world) {}
        assert_eq!(world.get::<ChildOf>(primitive).unwrap().parent(), node);
        assert!(unrelated.iter().all(|entity| world.get::<ChildOf>(*entity).unwrap().parent() == node));
    }

    #[test]
    fn wrapping_rejects_ambiguous_primitive_identity() {
        let mut world = World::new();
        let node = world.spawn_empty().id();
        for _ in 0..2 {
            world.spawn((Mesh3d::default(), EmbeddedPrimitive { index: 0, material: None, inverted: false }, ChildOf(node)));
        }
        let mut surfaces = NodeSurfaces::begin(&mut world, node).unwrap();
        assert!(surfaces.wrap_step(&mut world).is_err());
        while !surfaces.unwrap_step(&mut world) {}
        assert_eq!(world.get::<Children>(node).unwrap().len(), 2);
    }

    #[test]
    fn denied_wrap_keeps_unmoved_primitive_and_restores_earlier_wraps() {
        let mut world = World::new();
        let node = world.spawn_empty().id();
        for index in 0..2 {
            world.spawn((Mesh3d::default(), EmbeddedPrimitive { index, material: None, inverted: false }, ChildOf(node)));
        }
        let original = world.get::<Children>(node).unwrap().to_vec();
        let mut surface = NodeSurfaces::begin(&mut world, node).unwrap();
        let mut calls = 0;
        let result = surface.wrap_step_with(&mut world, |world, _, wrap| {
            calls += 1;
            if calls == 1 { wrap(world) } else { Err("写权已失效".into()) }
        });
        assert!(result.is_err());
        assert_eq!(world.get::<ChildOf>(original[0]).unwrap().parent(), node);
        while !surface.unwrap_step(&mut world) {}
        assert!(surface.restore_valid());
        assert!(world.get_entity(surface.group).is_err());
        assert_eq!(&world.get::<Children>(node).unwrap()[..], original.as_slice());
    }

    #[test]
    fn reentrant_wrap_conflict_preserves_the_new_owner() {
        let mut world = World::new();
        let node = world.spawn_empty().id();
        let other = world.spawn_empty().id();
        let primitive = world.spawn((Mesh3d::default(), EmbeddedPrimitive {
            index: 0, material: None, inverted: false }, ChildOf(node))).id();
        let mut surface = NodeSurfaces::begin(&mut world, node).unwrap();
        let result = surface.wrap_step_with(&mut world, |world, child, wrap| {
            wrap(world)?;
            world.entity_mut(child).insert(ChildOf(other));
            Err("外部操作已接管图元".into())
        });
        assert!(result.is_err());
        assert!(surface.unwrap_step(&mut world));
        assert!(!surface.restore_valid());
        assert_eq!(world.get::<ChildOf>(primitive).unwrap().parent(), other);
        assert!(world.get_entity(surface.group).is_ok());
    }

    #[test]
    fn directly_placed_primitive_uses_shared_group_and_keeps_its_source_index() {
        let mut world = World::new();
        let node = world.spawn_empty().id();
        let meshes = Assets::<Mesh>::default();
        let old = meshes.reserve_handle();
        let next = meshes.reserve_handle();
        let untouched = world.spawn((Mesh3d::default(), EmbeddedPrimitive {
            index: 0, material: None, inverted: false }, ChildOf(node))).id();
        let primitive = world.spawn((Mesh3d(old.clone()), ChildOf(node))).id();
        let original_order = world.get::<Children>(node).unwrap().to_vec();
        let mut surface = NodeSurfaces::begin_direct(&mut world, node, primitive, 3).unwrap();
        while !surface.wrap_step(&mut world).unwrap() {}
        assert_eq!(surface.originals.get(&3), Some(&primitive));
        assert!(surface.accepts_primitive_count(4));
        assert!(!surface.accepts_primitive_count(3));
        assert_eq!(surface.primitive_index(0), Some(3));
        assert_eq!(surface.primitive_index(1), None);
        assert_eq!(world.get::<ChildOf>(untouched).unwrap().parent(), node);
        assert!(world.get::<EmbeddedPrimitive>(primitive).is_none());

        // 确认直接图元也交给同一个隐藏组事务，且退出不会撤回已采用的网格。
        let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
        let mut swap = GeometrySwap::new(surface.group, 1);
        swap.record(&world, primitive, next.clone(), bounds).unwrap();
        world.entity_mut(surface.group).insert(Visibility::Hidden);
        assert!(swap.apply(&mut world, 1).unwrap());
        world.entity_mut(surface.group).insert(Visibility::Inherited);
        while !surface.unwrap_step(&mut world) {}
        assert!(surface.restore_valid());
        assert_eq!(&world.get::<Children>(node).unwrap()[..], original_order.as_slice());
        assert_eq!(world.get::<Mesh3d>(primitive).unwrap().0, next);
        assert_eq!(world.get::<Mesh3d>(untouched).unwrap().0, Handle::default());
    }

    #[test]
    fn direct_surface_rejects_a_primitive_that_was_reparented() {
        let mut world = World::new();
        let node = world.spawn_empty().id();
        let other = world.spawn_empty().id();
        let primitive = world.spawn((Mesh3d::default(), ChildOf(node))).id();
        assert!(NodeSurfaces::begin_direct(&mut world, other, primitive, 2).is_none());
        let mut surface = NodeSurfaces::begin_direct(&mut world, node, primitive, 2).unwrap();
        world.entity_mut(primitive).insert(ChildOf(other));
        assert!(surface.wrap_step(&mut world).is_err());
        while !surface.unwrap_step(&mut world) {}
        assert_eq!(world.get::<ChildOf>(primitive).unwrap().parent(), other);
    }

    #[test]
    fn wrapping_and_cleanup_preserve_a_taken_over_group() {
        for changed_marker in [false, true] {
            let mut world = World::new();
            let node = world.spawn_empty().id();
            let other = world.spawn_empty().id();
            let primitives: Vec<_> = (0..(BUDGET + 1)).map(|index| world.spawn((Mesh3d::default(),
                EmbeddedPrimitive { index, material: None, inverted: false }, ChildOf(node))).id()).collect();
            let mut surface = NodeSurfaces::begin(&mut world, node).unwrap();
            assert!(!surface.wrap_step(&mut world).unwrap());
            if changed_marker { world.entity_mut(surface.group).insert(NodeSurfaceGroup { node: other }); }
            else { world.entity_mut(surface.group).insert(ChildOf(other)); }
            let before = world.get::<Children>(surface.group).unwrap().to_vec();
            assert!(surface.wrap_step(&mut world).is_err());
            assert!(surface.unwrap_step(&mut world));
            assert!(!surface.restore_valid());
            assert_eq!(&world.get::<Children>(surface.group).unwrap()[..], before.as_slice());
            assert!(primitives.iter().all(|entity| world.get_entity(*entity).is_ok()));
        }
    }

    #[test]
    fn foreign_child_stops_wrapping_and_cleanup_without_being_moved() {
        let mut world = World::new();
        let node = world.spawn_empty().id();
        let primitive = world.spawn((Mesh3d::default(), EmbeddedPrimitive {
            index: 0, material: None, inverted: false }, ChildOf(node))).id();
        let mut surface = NodeSurfaces::begin(&mut world, node).unwrap();
        let foreign = world.spawn(ChildOf(surface.group)).id();
        assert!(surface.wrap_step(&mut world).is_err());
        assert!(surface.unwrap_step(&mut world));
        assert!(!surface.restore_valid());
        assert_eq!(world.get::<ChildOf>(foreign).unwrap().parent(), surface.group);
        assert_eq!(world.get::<ChildOf>(primitive).unwrap().parent(), node);
    }

    #[test]
    fn foreign_child_and_reparented_original_stop_cleanup_safely() {
        for reparent_original in [false, true] {
            let mut world = World::new();
            let node = world.spawn_empty().id();
            let other = world.spawn_empty().id();
            let primitive = world.spawn((Mesh3d::default(), EmbeddedPrimitive {
                index: 0, material: None, inverted: false }, ChildOf(node))).id();
            let mut surface = NodeSurfaces::begin(&mut world, node).unwrap();
            assert!(surface.wrap_step(&mut world).unwrap());
            let foreign = if reparent_original {
                world.entity_mut(primitive).insert(ChildOf(other));
                None
            } else { Some(world.spawn(ChildOf(surface.group)).id()) };
            assert!(surface.unwrap_step(&mut world));
            assert!(!surface.restore_valid());
            assert!(world.get_entity(surface.group).is_ok());
            assert_eq!(world.get::<ChildOf>(primitive).unwrap().parent(),
                if reparent_original { other } else { surface.group });
            if let Some(foreign) = foreign {
                assert_eq!(world.get::<ChildOf>(foreign).unwrap().parent(), surface.group);
            }
        }
    }

    #[test]
    fn candidate_preparation_rejects_taken_over_groups_before_spawning() {
        for change in 0..5 {
            let mut world = World::new();
            let node = world.spawn_empty().id();
            let other = world.spawn_empty().id();
            let source = world.spawn((Mesh3d::default(), ChildOf(node))).id();
            let mut base = NodeSurfaces::begin_direct(&mut world, node, source, 0).unwrap();
            assert!(base.wrap_step(&mut world).unwrap());
            let mut candidate = CandidateSurface::new(&mut world, node, vec![Aabb::from_min_max(Vec3::ZERO, Vec3::ONE)]);
            match change {
                0 => { world.entity_mut(candidate.group).insert(ChildOf(other)); }
                1 => { world.entity_mut(candidate.group).insert(NodeSurfaceCandidate { node: other }); }
                2 => { world.entity_mut(candidate.group).insert(Visibility::Inherited); }
                3 => { world.entity_mut(candidate.group).insert(Transform::from_xyz(1.0, 0.0, 0.0)); }
                _ => { world.entity_mut(base.group).insert(ChildOf(other)); }
            }
            assert!(candidate.prepare(&mut world, &base, &MeshCandidateAsset::test_asset(), 0, node, None, 1).is_err());
            assert!(world.get::<Children>(candidate.group).is_none_or(|children| children.is_empty()));
            assert_eq!(world.get::<ChildOf>(source).unwrap().parent(), base.group);
        }
    }

    #[test]
    fn candidate_preparation_preserves_foreign_child() {
        let mut world = World::new();
        let node = world.spawn_empty().id();
        let source = world.spawn((Mesh3d::default(), ChildOf(node))).id();
        let mut base = NodeSurfaces::begin_direct(&mut world, node, source, 0).unwrap();
        assert!(base.wrap_step(&mut world).unwrap());
        let mut candidate = CandidateSurface::new(&mut world, node, vec![Aabb::from_min_max(Vec3::ZERO, Vec3::ONE)]);
        let foreign = world.spawn(ChildOf(candidate.group)).id();
        assert!(candidate.prepare(&mut world, &base, &MeshCandidateAsset::test_asset(), 0, node, None, 1).is_err());
        assert_eq!(world.get::<ChildOf>(foreign).unwrap().parent(), candidate.group);
    }

    #[test]
    fn skin_binding_is_kept_and_marks_a_static_base_as_required() {
        let mut world = World::new();
        let node = world.spawn_empty().id();
        let joint = world.spawn((feathrise_editor_animation_model::types::EmbeddedNodeIndex(7), ChildOf(node))).id();
        let primitive = world.spawn((Mesh3d::default(), SkinnedMesh { joints: vec![joint], ..default() },
            EmbeddedPrimitive { index: 0, material: None, inverted: false }, ChildOf(node))).id();
        let original_order = world.get::<Children>(node).unwrap().to_vec();
        let mut surfaces = NodeSurfaces::begin(&mut world, node).unwrap();
        assert!(surfaces.wrap_step(&mut world).unwrap());
        assert!(surfaces.requires_unskinned);
        assert_eq!(world.get::<SkinnedMesh>(primitive).unwrap().joints, vec![joint]);
        assert_eq!(world.get::<ChildOf>(joint).unwrap().parent(), node);
        assert!(surfaces.unwrap_step(&mut world));
        assert_eq!(world.get::<SkinnedMesh>(primitive).unwrap().joints, vec![joint]);
        assert_eq!(&world.get::<Children>(node).unwrap()[..], original_order.as_slice());
    }

    #[test]
    fn gesture_tickets_reject_old_sources_and_cancel_restores_the_right_surface() {
        let document = document();
        let node = Entity::from_raw_u32(1).unwrap();
        let root = Entity::from_raw_u32(2).unwrap();
        let first = Identity { document: document.clone(), node: 0, entity: node, world: Mat4::IDENTITY, ticket: 10, root, generation: 1, tab: 1 };
        let next = Identity { ticket: 11, ..first.clone() };
        assert!(first.same_target(&next));
        assert!(first != next);
        let other = Identity { document: Arc::new((*document).clone()), ..next.clone() };
        assert!(!first.same_target(&other));

        let mut world = World::new();
        world.insert_resource(AssetPreviewState::default());
        let node = world.spawn_empty().id();
        let original = world.spawn((NodeSurfaceGroup { node }, Visibility::Hidden, ChildOf(node))).id();
        let base = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY, Visibility::Hidden, ChildOf(node))).id();
        let candidate = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY, Visibility::Inherited, ChildOf(node))).id();
        let mut projection = SurfaceProjection {
            base: Some(NodeSurfaces { node, direct: None, group: original, group_index: 0, group_search: 0,
                cursor: 0, restore: LinkedList::new(), restore_invalid: false, single_visibility: None,
                forced_group: None, forced_visibility: BTreeMap::new(),
                originals: BTreeMap::new(), requires_unskinned: true }),
            baseline: Some(Visible::from_visible(None, MeshCandidateAsset::test_asset(), base, node, None)),
            slot: PreviewSlot { visible: Some(Visible::from_visible(None, MeshCandidateAsset::test_asset(), candidate, node, None)), ..default() },
            ..default()
        };
        show_rest(&mut world, &mut projection);
        assert_eq!(world.get::<Visibility>(original), Some(&Visibility::Hidden));
        assert_eq!(world.get::<Visibility>(base), Some(&Visibility::Inherited));
        assert_eq!(world.get::<Visibility>(candidate), Some(&Visibility::Hidden));
        show_original(&mut world, &mut projection);
        assert_eq!(world.get::<Visibility>(original), Some(&Visibility::Inherited));
        assert_eq!(world.get::<Visibility>(base), Some(&Visibility::Hidden));
        assert_eq!(world.get::<Visibility>(candidate), Some(&Visibility::Hidden));
    }

    #[test]
    fn visibility_restore_does_not_touch_reparented_or_reassigned_groups() {
        for taken in 0..3 {
            for changed_marker in [false, true] {
                let mut world = World::new();
                world.insert_resource(AssetPreviewState::default());
                let node = world.spawn_empty().id();
                let other = world.spawn_empty().id();
                let original = world.spawn((NodeSurfaceGroup { node }, Visibility::Hidden, ChildOf(node))).id();
                let base = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY, Visibility::Hidden, ChildOf(node))).id();
                let candidate = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY, Visibility::Inherited, ChildOf(node))).id();
                let mut projection = SurfaceProjection {
                    base: Some(NodeSurfaces { node, direct: None, group: original, group_index: 0, group_search: 0,
                        cursor: 0, restore: LinkedList::new(), restore_invalid: false, single_visibility: None,
                        forced_group: None, forced_visibility: BTreeMap::new(),
                        originals: BTreeMap::new(), requires_unskinned: true }),
                    baseline: Some(Visible::from_visible(None, MeshCandidateAsset::test_asset(), base, node, None)),
                    slot: PreviewSlot { visible: Some(Visible::from_visible(None, MeshCandidateAsset::test_asset(), candidate, node, None)), ..default() },
                    ..default()
                };
                let stolen = [original, base, candidate][taken];
                if changed_marker {
                    if taken == 0 { world.entity_mut(stolen).insert(NodeSurfaceGroup { node: other }); }
                    else { world.entity_mut(stolen).insert(NodeSurfaceCandidate { node: other }); }
                } else { world.entity_mut(stolen).insert(ChildOf(other)); }
                let before = *world.get::<Visibility>(stolen).unwrap();
                show_rest(&mut world, &mut projection);
                assert_eq!(world.get::<Visibility>(stolen), Some(&before));
                if taken == 1 { assert_eq!(world.get::<Visibility>(original), Some(&Visibility::Inherited)); }
                show_original(&mut world, &mut projection);
                assert_eq!(world.get::<Visibility>(stolen), Some(&before));
                assert!(world.resource::<AssetPreviewState>().status.contains("接管"));
            }
        }
    }
}
