//! 真实图元组和候选组的归属凭据、可见性及可逆包装。

use std::{collections::{BTreeMap, LinkedList}, sync::Arc};
use bevy::{camera::primitives::Aabb, ecs::change_detection::{DetectChanges, Tick},
    mesh::{morph::MorphWeights, skinning::SkinnedMesh}, prelude::*};
use feathrise_editor_animation_model::{surface::SurfaceChange, types::EmbeddedPrimitive};
use feathrise_scene_content::ScenePlacementAssetTarget;
use feathrise_scene_core::placement::ScenePlacementPrimitiveVisual;
use super::{BUDGET, BuiltinProjection, NodeSurfaceCandidate, NodeSurfaceGroup, PrimitiveCopy,
    builtin_source, candidate_lifecycle::SurfaceProof, group_watch, mesh_asset_versions};

/// 原图元以恒等父节点分组，仍保留原材质、蒙皮引用和所有实体身份。
pub struct NodeSurfaces {
    pub node: Entity,
    // 主场景直接图元没有 EmbeddedPrimitive；来源适配器须先证明其真实实体与图元索引。
    direct: Option<(Entity, usize)>,
    // 普通文件没有外层场景实例的来源监听，由原组在包装时持有实际网格版本。
    watch_meshes: bool,
    // 作者预览发布的多图元组已有完整父链。只借用并登记原件，不再套组或在退出时拆散。
    published: bool,
    builtin: Option<builtin_source::BuiltinSource>,
    pub group: Entity,
    group_index: usize,
    group_search: usize,
    cursor: usize,
    restore: LinkedList<(usize, Entity, Entity)>, // 原位置、被交换的兄弟和本次实际收集的图元。
    restore_invalid: bool,
    single_visibility: Option<SingleVisibility>,
    forced_group: Option<ForcedOriginalGroup>,
    forced_visibility: BTreeMap<Entity, SingleVisibility>,
    pub originals: BTreeMap<usize, Entity>,
    pub requires_unskinned: bool,
}

/// 单图元原本无条件可见时，由表面组暂代该语义；退出时只恢复仍由本次认领的值。
struct SingleVisibility {
    source: Entity,
    original_tick: Tick,
    owned_tick: Tick,
}

/// 强制可见图元必须与继承祖先的图元分组，两个组在同一帧切换。
#[derive(Component, Clone, Copy)]
pub struct VisibilityPair { pub forced: Entity }

struct ForcedOriginalGroup { entity: Entity, index: usize, search: usize }

pub fn paired_group_owned(world: &World, group: Entity) -> bool {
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

pub fn paired_visibility_matches(world: &World, group: Entity, expected: Visibility) -> bool {
    paired_group_owned(world, group) && world.get::<Visibility>(group) == Some(&expected)
        && world.get::<VisibilityPair>(group).is_none_or(|pair| world.get::<Visibility>(pair.forced)
            == Some(&if expected == Visibility::Hidden { Visibility::Hidden } else { Visibility::Visible }))
}

pub fn set_paired_visibility(world: &mut World, group: Entity, visibility: Visibility) -> bool {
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

/// 文件历史与手势候选必须按同一个节点和配对关系取得显隐、回收权限。
pub fn owns_candidate_group(world: &World, group: Entity, forced: Option<Entity>, node: Entity) -> bool {
    world.get::<NodeSurfaceCandidate>(group).is_some_and(|marker| marker.node == node)
        && world.get::<ChildOf>(group).map(ChildOf::parent) == Some(node)
        && world.get::<Transform>(group) == Some(&Transform::IDENTITY)
        && world.get::<VisibilityPair>(group).map(|pair| pair.forced) == forced
        && paired_group_owned(world, group)
}

/// 交接前和交接后的显示检查由历史、草稿和手势共用。归属与可显示性分开，失效时仍能回收自己创建的组。
pub fn candidate_current(world: &World, group: Entity, forced: Option<Entity>, node: Entity,
    visibility: Visibility, count: usize, check: group_watch::Check) -> bool {
    owns_candidate_group(world, group, forced, node)
        && paired_visibility_matches(world, group, visibility)
        && group_watch::current(world, group, count, check)
}

/// 原组失去归属时，撤下仍由当前事务持有的候选。外部接管的组由退休流程托管。
pub fn hide_owned_candidate(world: &mut World, group: Entity, forced: Option<Entity>, node: Entity, showing: Visibility) {
    if owns_candidate_group(world, group, forced, node) && paired_visibility_matches(world, group, showing) {
        set_paired_visibility(world, group, Visibility::Hidden);
    }
}

impl NodeSurfaces {
    /// 外部改动兄弟顺序时不能继续沿用原层级凭据。
    pub fn restore_valid(&self) -> bool { !self.restore_invalid }

    pub fn wrapping(&self) -> bool { self.cursor != 0 }

    pub fn paired_original(&self) -> Option<Entity> {
        self.forced_group.as_ref().map(|group| group.entity)
    }

    /// 内置配方的来源凭据随原组持有，文件适配器只消费核验结果。
    pub fn builtin_ready(&self, world: &World) -> Option<bool> {
        self.builtin.as_ref().map(|source| self.owns_group(world) && source.ready(world, self.group))
    }

    pub fn verify_builtin(&mut self, world: &mut World) -> Result<bool, String> {
        match &mut self.builtin {
            Some(source) => source.verify(world, self.group),
            None => Ok(true),
        }
    }

    pub fn intact(&self, world: &World, check: group_watch::Check) -> bool {
        self.owns_group(world) && world.get::<Transform>(self.group) == Some(&Transform::IDENTITY)
            && group_watch::current(world, self.group, self.originals.len(), check)
    }

    /// 静态文件未必有候选，原件的组件与资产仍在同一个授权点核实。
    pub fn source_ready(&self, world: &World, check: group_watch::Check) -> Result<bool, String> {
        if self.wrapping() || self.in_place() { return Ok(true); }
        if !self.intact(world, check) { return Err("原图元组已被其他操作修改".into()); }
        if self.watch_meshes { group_watch::source_assets_ready(world, self.group) } else { Ok(true) }
    }

    pub fn display_visibility(&self) -> Visibility {
        if self.single_visibility.is_some() { Visibility::Visible } else { Visibility::Inherited }
    }

    /// 将受控的单图元改写还原为来源快照；外部接管后不能继续使用旧凭据。
    pub fn source_visibility(&self, world: &World, entity: Entity) -> Option<(Option<Visibility>, Option<Tick>)> {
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

    pub fn owns_group(&self, world: &World) -> bool {
        if self.published && super::instance_scan::PublishedMeshGroup::parent(world, self.node) != Some(self.group) {
            return false;
        }
        world.get::<NodeSurfaceGroup>(self.group).is_some_and(|marker| marker.node == self.node)
            && world.get::<ChildOf>(self.group).map(ChildOf::parent) == Some(self.node)
            && world.get::<VisibilityPair>(self.group).map(|pair| pair.forced)
                == self.forced_group.as_ref().map(|group| group.entity)
            && paired_group_owned(world, self.group)
    }

    /// 图元仍须属于自己认领的原组，不能仅凭记录中的实体地址判断归属。
    pub fn primitive_group(&self, world: &World, primitive: Entity) -> Option<Entity> {
        if !self.owns_group(world) { return None; }
        let group = if self.forced_visibility.contains_key(&primitive) {
            self.forced_group.as_ref()?.entity
        } else { self.group };
        (primitive == group || world.get::<ChildOf>(primitive).map(ChildOf::parent) == Some(group)).then_some(group)
    }

    pub fn begin(world: &mut World, node: Entity) -> Option<Self> {
        let group = super::instance_scan::PublishedMeshGroup::parent(world, node)?;
        if group != node {
            let count = world.get::<Children>(group)?.len();
            return Some(Self { published: true, ..Self::new(node, group, count, None) });
        }
        Self::begin_with(world, node, None)
    }

    pub fn begin_file(world: &mut World, node: Entity) -> Option<Self> {
        let mut base = Self::begin(world, node)?;
        base.watch_meshes = true;
        Some(base)
    }

    /// 直接图元与 GLB 节点共用同一套分组和恢复；调用者负责核验来源及实例代次。
    pub fn begin_direct(world: &mut World, node: Entity, primitive: Entity, index: usize) -> Option<Self> {
        if world.get::<ChildOf>(primitive).map(ChildOf::parent) != Some(node)
            || world.get::<Mesh3d>(primitive).is_none() { return None; }
        Self::begin_with(world, node, Some((primitive, index)))
    }

    fn begin_with(world: &mut World, node: Entity, direct: Option<(Entity, usize)>) -> Option<Self> {
        let cursor = world.get::<Children>(node).map_or(0, |children| children.len());
        world.get_entity(node).ok()?;
        let group = world.spawn((Name::new("网格编辑原始表面"), NodeSurfaceGroup { node }, Transform::IDENTITY,
            Visibility::Inherited, ChildOf(node))).id();
        Some(Self::new(node, group, cursor, direct))
    }

    fn new(node: Entity, group: Entity, cursor: usize, direct: Option<(Entity, usize)>) -> Self {
        Self { node, direct, watch_meshes: false, published: false, builtin: None, group, group_index: cursor, group_search: 0, cursor,
            restore: LinkedList::new(), restore_invalid: false, single_visibility: None,
            forced_group: None, forced_visibility: BTreeMap::new(),
            originals: BTreeMap::new(), requires_unskinned: false }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn for_test(node: Entity, group: Entity, originals: BTreeMap<usize, Entity>, unskinned: bool) -> Self {
        Self { originals, requires_unskinned: unskinned, ..Self::new(node, group, 0, None) }
    }

    /// 直接摆放只代表源网格中的一个图元，其他来源仍须完整覆盖节点全部图元。
    pub fn accepts_primitive_count(&self, count: usize) -> bool {
        match self.direct {
            Some((entity, index)) => index < count && self.originals.len() == 1
                && self.originals.get(&index) == Some(&entity),
            None => count == self.originals.len(),
        }
    }

    pub fn primitive_index(&self, cursor: usize) -> Option<usize> {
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
    pub fn wrap_step(&mut self, world: &mut World) -> Result<bool, String> {
        self.wrap_step_with(world, |world, _, wrap| wrap(world))
    }

    /// 场景适配为完整的单图元包装授予写权；拒绝时不得提前登记或更改兄弟顺序。
    pub fn wrap_step_with(&mut self, world: &mut World,
        mut guarded: impl FnMut(&mut World, Entity, &mut dyn FnMut(&mut World) -> Result<(), String>) -> Result<(), String>) -> Result<bool, String> {
        if !self.owns_group(world) { return Err("原表面组已被其他操作接管".into()); }
        if self.in_place() { return Ok(true); }
        // 首次登记前必须等本批原图元的 Added 事件收口，不把正常加载误判为正在编辑的原件被改写。
        let mesh_tick = if self.watch_meshes && self.cursor != 0 {
            let tick = world.resource_ref::<Assets<Mesh>>().last_changed();
            if !world.resource::<mesh_asset_versions::MeshAssetVersions>().caught_up(tick) { return Ok(false); }
            Some(tick)
        } else { None };
        let children = world.get::<Children>(self.group);
        let forced_children = self.forced_group.as_ref().and_then(|group| world.get::<Children>(group.entity));
        let parent = if self.published { self.group } else { self.node };
        let expected_count = if self.published { self.originals.len() + self.cursor } else { self.restore.len() };
        let expected = self.restore.back().map(|entry| entry.2);
        let expected_parent = expected.map(|child| if self.forced_visibility.contains_key(&child) {
            self.forced_group.as_ref().expect("强制可见图元必须有对应组").entity
        } else { self.group });
        if children.map_or(0, |children| children.len()) + forced_children.map_or(0, |children| children.len()) != expected_count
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
            let child = world.get::<Children>(parent).and_then(|children| children.get(self.cursor))
                .copied().ok_or("原节点层级在准备表面时变化")?;
            if world.get::<ChildOf>(child).map(ChildOf::parent) != Some(parent) {
                return Err("原节点子实体已被其他操作接管".into());
            }
            // 内置图元还持有碰撞。以根配方为准，即使被误挂 GLB 标记也不能移动原层级。
            let placement = self.direct.is_none() && world.get::<ScenePlacementPrimitiveVisual>(child).is_some();
            if placement && let Some(target) = world.get_resource::<BuiltinProjection>()
                .and_then(|projection| (projection.asset_target)(world, self.node))
                .filter(ScenePlacementAssetTarget::is_builtin_mesh) {
                if !self.originals.is_empty() || world.get::<Mesh3d>(child).is_none()
                    || world.get::<Visibility>(child) != Some(&Visibility::Inherited)
                    || world.get::<Transform>(child) != Some(&Transform::IDENTITY) || world.get::<NodeSurfaceGroup>(child).is_some() {
                    return Err("内置网格的原始表面已变化".into());
                }
                self.builtin = Some(builtin_source::BuiltinSource::claim(world, target, child)?);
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
            } else if let Some(primitive) = world.get::<EmbeddedPrimitive>(child) {
                primitive.index
            } else if placement {
                // 只有明确的 GLB 图元允许脱离摆放插件工作，不能把失效的内置原件跳过。
                return Err("内置网格实例或投影接口不可用".into());
            } else { continue; };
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
            if self.published {
                if forced_tick.is_some() { return Err("作者预览图元的显示方式已变化".into()); }
                self.originals.insert(index, child);
                self.requires_unskinned |= requires_unskinned;
                group_watch::track(world, self.group, child, mesh_tick);
                continue;
            }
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
            // 单图元与多图元按同一批次登记。直挂单图元须先接管强制可见性，另由实例适配核对。
            if self.direct.is_none() { group_watch::track(world, self.group, child, mesh_tick); }
        }
        let wrapped = self.wrapped()?;
        if wrapped { self.claim_single_visibility(world)?; }
        Ok(wrapped)
    }

    /// 退出时只移动原始实体并保持可见；候选已先整体隐藏。
    pub fn in_place(&self) -> bool {
        self.builtin.is_some()
    }

    /// 外部移走了唯一子图元时，只释放本次创建且仍为空的包装，不夺回或删除该图元。
    pub fn empty_wrapper(&self, world: &World) -> bool {
        !self.in_place() && self.restore.len() == 1 && self.forced_group.is_none()
            && self.owns_group(world) && world.get::<Transform>(self.group) == Some(&Transform::IDENTITY)
            && world.get::<Children>(self.group).is_none_or(|children| children.is_empty())
    }

    pub fn unwrap_step(&mut self, world: &mut World) -> bool {
        if let Some(source) = &self.builtin {
            source.unwatch(world);
            if self.owns_group(world) { world.entity_mut(self.group).remove::<NodeSurfaceGroup>(); }
            return true;
        }
        self.unwrap_step_with(world, |world, child, parent| {
            world.entity_mut(child).insert(ChildOf(parent));
            Ok(())
        })
    }

    /// 恢复同样逐图元授予写权；外部重入时保留当前层级，不继续覆盖其他实体。
    pub fn unwrap_step_with(&mut self, world: &mut World,
        mut reparent: impl FnMut(&mut World, Entity, Entity) -> Result<(), String>) -> bool {
        group_watch::release(world, self.group, self.forced_group.as_ref().map(|pair| pair.entity));
        if self.restore_invalid || self.published { return true; }
        if world.get_entity(self.node).is_err() || world.get_entity(self.group).is_err() {
            self.restore_invalid |= !self.restore.is_empty() || self.forced_group.is_some();
            return true;
        }
        if !self.owns_group(world) { self.restore_invalid = true; return true; }
        let missing = self.empty_wrapper(world);
        for _ in 0..BUDGET {
            let Some((index, displaced, child)) = self.restore.back().copied().filter(|_| !missing) else {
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
                self.restore_invalid |= missing; // 空组已释放，但丢失的实体未按原顺序还原。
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
pub struct CandidateSurface {
    pub group: Entity,
    pub forced_group: Option<Entity>,
    pub node: Entity,
    pub cursor: usize,
    pub bounds: Arc<Vec<Aabb>>,
    pub primitive: Option<PrimitiveCopy>,
    pub prepared: bool,
    pub proof: SurfaceProof,
    pub display_visibility: Visibility,
}

impl CandidateSurface {
    pub fn new(world: &mut World, entity: Entity, bounds: Vec<Aabb>) -> Self {
        Self::with_shared_bounds(world, entity, Arc::new(bounds))
    }

    /// 相同草稿可交给多个实例，图元边界只创建一次并共享。
    pub fn with_shared_bounds(world: &mut World, entity: Entity, bounds: Arc<Vec<Aabb>>) -> Self {
        let group = world.spawn((Name::new("网格编辑候选表面"), NodeSurfaceCandidate { node: entity },
            Transform::IDENTITY, Visibility::Hidden, ChildOf(entity))).id();
        Self { group, forced_group: None, node: entity, cursor: 0, bounds, primitive: None, prepared: false, proof: default(),
            display_visibility: Visibility::Inherited }
    }

    pub(crate) fn from_visible_pair(group: Entity, forced_group: Option<Entity>, node: Entity, display_visibility: Visibility) -> Self {
        Self { group, forced_group, node, cursor: 0, bounds: Arc::new(Vec::new()), primitive: None, prepared: true, proof: default(),
            display_visibility }
    }

    pub fn ready(&self) -> bool { self.prepared }

    pub fn owns_group(&self, world: &World) -> bool {
        owns_candidate_group(world, self.group, self.forced_group, self.node)
    }

    pub fn owns_hidden_group(&self, world: &World) -> bool {
        self.owns_group(world) && paired_visibility_matches(world, self.group, Visibility::Hidden)
    }
}

pub fn default_morph_matches(expected: Option<&[f32]>, actual: Option<&MorphWeights>) -> bool {
    match (expected, actual) {
        (None, None) => true,
        (Some(expected), Some(actual)) => expected == actual.weights(),
        _ => false,
    }
}

pub fn notify_primitive(world: &mut World, entity: Entity) {
    if let Some(mut changes) = world.get_resource_mut::<Messages<SurfaceChange>>() {
        changes.write(SurfaceChange::Primitive(entity));
    }
}
