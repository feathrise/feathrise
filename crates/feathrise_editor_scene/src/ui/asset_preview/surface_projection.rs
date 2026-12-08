//! 手势表面沿用 GLB 资源加载器，只在原节点准备另一组图元，不重建完整 Scene0。

mod primitive_copy;
mod geometry_swap;
pub(crate) mod candidate_lifecycle;
pub(crate) mod instance_transition;
pub(crate) mod candidate_asset;
pub(crate) mod mesh_equivalence;
pub(crate) mod mesh_asset_versions;
mod history;

use std::{collections::{BTreeMap, LinkedList}, sync::Arc};

use bevy::{
    asset::io::embedded::EmbeddedAssetRegistry,
    camera::{primitives::Aabb, visibility::VisibilitySystems},
    ecs::change_detection::DetectChanges,
    mesh::{morph::{MeshMorphWeights, MorphWeights}, skinning::SkinnedMesh},
    prelude::*,
    tasks::{AsyncComputeTaskPool, IoTaskPool, Task, futures::check_ready},
    transform::TransformSystems,
};
use feathrise_editor_animation_model::{
    data::AnimationDocument,
    media::{AssetPreviewModelCatalog, AssetPreviewState, DisplayedModelDocument, DisplayedModelGesture, DisplayedModelingBase, FailedModelingBase, ModelGestureReceipt, ModelGestureStatus},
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
use candidate_lifecycle::{CandidateLifecycle, CandidateProgress, CandidateSlot, SinglePrimitiveEvidence};

const BUDGET: usize = 128;

/// 文件或场景适配只需提供冻结来源、原节点和票据；表面本身不依赖标签或相机。
#[derive(Clone)]
struct Identity {
    document: Arc<AnimationDocument>,
    node: usize,
    entity: Entity,
    world: Mat4,
    ticket: u64,
    root: Entity,
}

impl Identity {
    fn matches(&self, other: &Self) -> bool {
        self.same_target(other) && self.ticket == other.ticket
    }
    fn same_target(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.document, &other.document) && self.node == other.node
            && self.entity == other.entity && self.world == other.world && self.root == other.root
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
    pub(crate) originals: BTreeMap<usize, Entity>,
    pub(crate) requires_unskinned: bool,
}

impl NodeSurfaces {
    /// 外部改动兄弟顺序时不能继续沿用原层级凭据。
    pub(crate) fn restore_valid(&self) -> bool { !self.restore_invalid }

    fn owns_group(&self, world: &World) -> bool {
        world.get::<NodeSurfaceGroup>(self.group).is_some_and(|marker| marker.node == self.node)
            && world.get::<ChildOf>(self.group).map(ChildOf::parent) == Some(self.node)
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
            restore: LinkedList::new(), restore_invalid: false, originals: BTreeMap::new(), requires_unskinned: false })
    }

    /// 直接摆放只代表源网格中的一个图元，其他来源仍须完整覆盖节点全部图元。
    pub(super) fn accepts_primitive_count(&self, count: usize) -> bool {
        match self.direct {
            Some((entity, index)) => index < count && self.originals.len() == 1
                && self.originals.get(&index) == Some(&entity),
            None => count == self.originals.len(),
        }
    }

    pub(super) fn primitive_index(&self, cursor: usize) -> Option<usize> {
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
        let children = world.get::<Children>(self.group);
        if children.map_or(0, |children| children.len()) != self.restore.len()
            || children.and_then(|children| children.last()).copied() != self.restore.back().map(|entry| entry.2)
        { return Err("原表面组中的图元已变化".into()); }
        for _ in 0..BUDGET {
            if self.cursor == 0 { return self.wrapped(); }
            self.cursor -= 1;
            let child = world.get::<Children>(self.node).and_then(|children| children.get(self.cursor))
                .copied().ok_or("原节点层级在准备表面时变化")?;
            if world.get::<ChildOf>(child).map(ChildOf::parent) != Some(self.node) {
                return Err("原节点子实体已被其他操作接管".into());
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
            let mut started = false;
            let result = {
                let mut wrap = |world: &mut World| {
                    if started { return Err("单图元包装不能重复执行".into()); }
                    started = true;
                    self.originals.insert(index, child);
                    self.requires_unskinned |= requires_unskinned;
                    // Children 是 Vec：交换到末尾后重挂，避免逐图元线性移除。
                    let mut children = world.get_mut::<Children>(self.node).ok_or("原节点层级已失效")?;
                    let last = children.len() - 1;
                    let displaced = children[last];
                    if displaced == self.group { self.group_index = self.cursor; }
                    children.swap(self.cursor, last);
                    self.restore.push_back((self.cursor, displaced, child));
                    world.entity_mut(child).insert(ChildOf(self.group));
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
        }
        self.wrapped()
    }

    /// 退出时只移动原始实体并保持可见；候选已先整体隐藏。
    pub(crate) fn unwrap_step(&mut self, world: &mut World) -> bool {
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
            self.restore_invalid |= !self.restore.is_empty();
            return true;
        }
        if !self.owns_group(world) { self.restore_invalid = true; return true; }
        for _ in 0..BUDGET {
            let child = world.get::<Children>(self.group).and_then(|children| children.last()).copied();
            let Some(child) = child else {
                // 少了已收集图元说明外部已接管；保留当前组与其层级并结束回收。
                if !self.restore.is_empty() { self.restore_invalid = true; return true; }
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
            let Some((index, displaced, expected)) = self.restore.back().copied() else {
                self.restore_invalid = true; return true;
            };
            if child != expected || world.get::<ChildOf>(child).map(ChildOf::parent) != Some(self.group) {
                self.restore_invalid = true; return true;
            }
            if reparent(world, child, self.node).is_err() { self.restore_invalid = true; return true; }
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
            children.swap(index, last);
        }
        false
    }
}

/// 【功能设计】文件和场景来源可共用候选图元准备；来源身份与回执由各自适配器提供。
pub(crate) struct CandidateSurface {
    pub(crate) group: Entity,
    node: Entity,
    cursor: usize,
    bounds: Vec<Aabb>,
    primitive: Option<PrimitiveCopy>,
    prepared: bool,
    single: Option<SinglePrimitiveEvidence>,
}

impl CandidateSurface {
    pub(crate) fn new(world: &mut World, entity: Entity, bounds: Vec<Aabb>) -> Self {
        let group = world.spawn((Name::new("网格编辑候选表面"), NodeSurfaceCandidate { node: entity },
            Transform::IDENTITY, Visibility::Hidden, ChildOf(entity))).id();
        Self { group, node: entity, cursor: 0, bounds, primitive: None, prepared: false, single: None }
    }

    fn from_visible(group: Entity, node: Entity) -> Self {
        Self { group, node, cursor: 0, bounds: Vec::new(), primitive: None, prepared: true, single: None }
    }

    pub(crate) fn ready(&self) -> bool { self.prepared }

    fn owns_hidden_group(&self, world: &World) -> bool {
        world.get::<NodeSurfaceCandidate>(self.group).is_some_and(|marker| marker.node == self.node)
            && world.get::<ChildOf>(self.group).map(ChildOf::parent) == Some(self.node)
            && world.get::<Transform>(self.group) == Some(&Transform::IDENTITY)
            && world.get::<Visibility>(self.group) == Some(&Visibility::Hidden)
    }

    /// 图元及骨骼绑定按预算准备，直接图元也使用来源真实索引而非假定从零开始。
    pub(crate) fn prepare(&mut self, world: &mut World, base: &NodeSurfaces,
        asset: &MeshCandidateAsset, node: usize, entity: Entity, budget: usize) -> Result<(), String> {
        if self.node != entity || !self.owns_hidden_group(world) || !base.owns_group(world) {
            return Err("候选或原表面组已被其他操作接管".into());
        }
        if world.get::<Children>(self.group).map_or(0, |children| children.len()) != self.cursor {
            return Err("候选表面组包含外部实体或已有图元被移走".into());
        }
        if self.prepared { return Ok(()); }
        let Some((count, _)) = asset.primitive(world, node, 0)? else { return Ok(()); };
        if !base.accepts_primitive_count(count) || count != self.bounds.len() {
            return Err("候选图元数量与原节点不一致".into());
        }
        let mut remaining = budget;
        while remaining > 0 {
            if self.cursor == base.originals.len() { self.prepared = true; return Ok(()); }
            if world.get::<MorphWeights>(entity).is_some_and(|weights| weights.weights().iter().any(|weight| *weight != 0.0)) {
                return Err("形态姿态尚未归零，请重新进入编辑".into());
            }
            if self.primitive.is_none() {
                let index = base.primitive_index(self.cursor).ok_or("原图元索引不连续")?;
                let Some((_, mesh)) = asset.primitive(world, node, index)? else { return Ok(()); };
                let source = *base.originals.get(&index).ok_or("候选图元没有对应原实体")?;
                if let Some(MeshMorphWeights::Reference(parent)) = world.get::<MeshMorphWeights>(source)
                    && *parent != entity { return Err("图元的形态绑定不是当前节点，请先恢复基础形态".into()); }
                let bounds = *self.bounds.get(index).ok_or("候选图元缺少范围")?;
                if world.get::<ChildOf>(source).map(ChildOf::parent) != Some(base.group) {
                    return Err("候选来源图元已被其他操作接管".into());
                }
                let copy = PrimitiveCopy::new(world, source, mesh.clone(), bounds, false)?;
                if count == 1 && base.originals.len() == 1 {
                    // 先等待资产事件收口，再登记具体候选网格；其后的改写会撤销发布证据。
                    let Some(meshes) = world.get_resource_ref::<Assets<Mesh>>() else { return Ok(()); };
                    if meshes.get(&mesh).is_none()
                        || !world.resource::<mesh_asset_versions::MeshAssetVersions>().caught_up(meshes.last_changed())
                    { return Ok(()); }
                    world.resource_mut::<mesh_asset_versions::MeshAssetVersions>().watch(mesh.id());
                    let versions = world.resource::<mesh_asset_versions::MeshAssetVersions>()
                        .pair(mesh.id(), mesh.id()).expect("刚登记且事件已收口的候选网格必须有版本");
                    self.single = Some(SinglePrimitiveEvidence { source, child: None, index, mesh, bounds, versions });
                }
                self.primitive = Some(copy);
                remaining -= 1;
            }
            if let Some(single) = &self.single {
                let Some(meshes) = world.get_resource_ref::<Assets<Mesh>>() else { return Ok(()); };
                let versions = world.resource::<mesh_asset_versions::MeshAssetVersions>();
                if !versions.caught_up(meshes.last_changed()) { return Ok(()); }
                if versions.pair(single.mesh.id(), single.mesh.id()) != Some(single.versions) {
                    return Err("候选网格在准备期间发生变化".into());
                }
            }
            if !self.primitive.as_mut().expect("已准备图元").advance(world, &mut remaining)? { return Ok(()); }
            let source = base.primitive_index(self.cursor).and_then(|index| base.originals.get(&index)).copied()
                .ok_or("候选来源图元已失效")?;
            if !self.owns_hidden_group(world) || !base.owns_group(world)
                || world.get::<ChildOf>(source).map(ChildOf::parent) != Some(base.group)
            {
                return Err("候选或原表面组在准备期间被接管".into());
            }
            let child = self.primitive.take().expect("已准备图元").spawn(world, self.group)?;
            if let Some(single) = self.single.as_mut() { single.child = Some(child); }
            // 创建回调也可能重挂组或图元；失败时交给有界退休流程保留外部对象。
            if !self.owns_hidden_group(world) || !base.owns_group(world)
                || world.get::<ChildOf>(source).map(ChildOf::parent) != Some(base.group)
                || world.get::<ChildOf>(child).map(ChildOf::parent) != Some(self.group)
                || world.get::<primitive_copy::CandidatePrimitive>(child).is_none_or(|marker| marker.group != self.group)
                || world.get::<CandidateSource>(child).is_none_or(|marker| marker.group != self.group || marker.original != source)
            { return Err("候选图元在创建期间被其他操作接管".into()); }
            self.cursor += 1;
        }
        Ok(())
    }
}

type PreviewCandidate = CandidateLifecycle<Option<(Identity, bool)>, ()>;
type Visible = PreviewCandidate;
type PreviewSlot = CandidateSlot<Option<(Identity, bool)>, ()>;

struct FailedVersion {
    document: Arc<AnimationDocument>,
    root: Option<Entity>,
    generation: Option<u64>,
}

#[derive(Default)]
struct Retired {
    base: Option<NodeSurfaces>,
    identity: Option<Identity>,
    asset: Option<RetiredMeshCandidate>,
    history: Option<history::History>,
    prepared: Option<history::Prepared>,
    catalog: Option<AssetPreviewModelCatalog>,
    displayed: Option<DisplayedModelDocument>,
}

#[derive(Resource, Default)]
pub(super) struct SurfaceProjection {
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
    pub(super) fn quiescent(&self) -> bool {
        self.base.is_none() && self.slot.loading().is_none() && !self.slot.retiring()
            && self.slot.visible().is_none() && self.baseline.is_none()
            && self.history.is_none()
    }

    pub(super) fn blocks_document(&self, document: &Arc<AnimationDocument>, root: Entity, generation: u64) -> bool {
        self.failed_document.as_ref().is_some_and(|failed| Arc::ptr_eq(&failed.document, document)
            && failed.root == Some(root) && failed.generation == Some(generation))
    }

    /// 历史交接期间延迟还原编辑姿态，避免退出操作让临时静态蒙皮显示错误。
    pub(super) fn held_modeling_node(&self) -> Option<Entity> {
        self.history.as_ref()?;
        self.identity.as_ref().map(|identity| identity.entity)
    }
}

pub(super) fn install(app: &mut App) {
    app.add_message::<SurfaceChange>()
        .init_resource::<SurfaceProjection>()
        .init_resource::<mesh_asset_versions::MeshAssetVersions>()
        .add_systems(Update, prepare
            .after(crate::authoring::mesh_edit::MeshEditInput)
            .after(feathrise_editor_animation_model::assembly::AnimationSystems::Drive)
            .in_set(crate::SceneEditorSystemSet::Tasks))
        .add_systems(PostUpdate, mesh_asset_versions::before_flush.before(bevy::asset::AssetEventSystems))
        .add_systems(PostUpdate, mesh_asset_versions::collect.after(bevy::asset::AssetEventSystems))
        .add_systems(PostUpdate, adopt
            .after(TransformSystems::Propagate)
            .before(VisibilitySystems::VisibilityPropagate));
}

fn notify_primitive(world: &mut World, entity: Entity) {
    if let Some(mut changes) = world.get_resource_mut::<Messages<SurfaceChange>>() {
        changes.write(SurfaceChange::Primitive(entity));
    }
}

fn identify(world: &World, document: &Arc<AnimationDocument>, node: usize,
    entity: Entity, transform: Mat4, ticket: u64) -> Option<Identity> {
    let preview = world.get_resource::<AssetPreviewState>()?;
    let current = world.get_resource::<AnimationEditorState>()?.document_snapshot()?;
    if !Arc::ptr_eq(&current, document) { return None; }
    let displayed = preview.modeling_base_document(document)?;
    let (model, root) = preview.modeling_base()?;
    if displayed.root != root || model.scene_nodes.get(&node)?.entity != entity {
        return None;
    }
    Some(Identity { document: document.clone(), node, entity, world: transform, ticket, root })
}

fn set_status(world: &mut World, identity: &Identity, status: ModelGestureStatus) {
    if let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() {
        preview.gesture_receipt = Some(ModelGestureReceipt { document: identity.document.clone(),
            node: identity.node, entity: identity.entity, world: identity.world, ticket: identity.ticket, status });
    }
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
    let owned_candidate = |world: &World, group| node.is_some_and(|node|
        world.get::<NodeSurfaceCandidate>(group).is_some_and(|marker| marker.node == node)
            && world.get::<ChildOf>(group).map(ChildOf::parent) == Some(node));
    let baseline_owned = baseline.is_some_and(|group| owned_candidate(world, group));
    let visible_owned = visible.is_some_and(|group| owned_candidate(world, group));
    let mut conflict = baseline.is_some() && !baseline_owned || visible.is_some() && !visible_owned;
    if let Some(base) = &surface.base {
        if base.owns_group(world) {
            if let Some(mut visibility) = world.get_mut::<Visibility>(base.group) {
                *visibility = if show_baseline && baseline_owned { Visibility::Hidden } else { Visibility::Inherited };
            }
        } else { conflict = true; }
    }
    if baseline_owned && let Some(mut visibility) = world.get_mut::<Visibility>(baseline.unwrap()) {
        *visibility = if show_baseline { Visibility::Inherited } else { Visibility::Hidden };
    }
    if visible_owned && let Some(mut visibility) = world.get_mut::<Visibility>(visible.unwrap()) {
        *visibility = Visibility::Hidden;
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

pub(super) fn prepare(world: &mut World) {
    world.resource_scope(|world, mut surface: Mut<SurfaceProjection>| {
        if surface.retire_task.as_mut().is_some_and(|task| check_ready(task).is_some()) { surface.retire_task = None; }
        if surface.retire_task.is_none() && let Some(retired) = surface.retired.take() {
            surface.retire_task = Some(IoTaskPool::get().spawn(async move {
                drop((retired.base, retired.identity, retired.asset, retired.history,
                    retired.prepared, retired.catalog, retired.displayed));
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

        if surface.history_asset.as_ref().is_some_and(|asset| world.get_resource::<AssetPreviewState>()
            .and_then(|preview| preview.model.as_ref()).is_none_or(|model| model.catalog.gltf != asset.gltf))
        {
            if surface.retired.is_some() { return; }
            let asset = surface.history_asset.take().unwrap();
            surface.retired = Some(Retired { asset: Some(asset.retire(world.resource::<EmbeddedAssetRegistry>())), ..default() });
            return;
        }

        let mesh = world.get_resource::<MeshEditState>();
        let request = mesh.and_then(MeshEditState::native_model_base);
        let candidate = mesh.and_then(MeshEditState::native_surface_candidate);
        let base_wanted = request.as_ref().and_then(|base| identify(world,
            &base.document, base.node, base.entity, base.world, 0));
        let wanted = candidate.as_ref().and_then(|candidate| identify(world,
            &candidate.document, candidate.node, candidate.entity, candidate.world, candidate.ticket));
        if let Some(candidate) = candidate.as_ref().filter(|_| wanted.is_none()) {
            let root = world.get_resource::<AssetPreviewState>().and_then(AssetPreviewState::scene_root)
                .unwrap_or(Entity::PLACEHOLDER);
            let identity = Identity { document: candidate.document.clone(), node: candidate.node,
                entity: candidate.entity, world: candidate.world, ticket: candidate.ticket, root };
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

        if surface.slot.loading().is_some_and(|loading| {
            let Some((identity, baseline)) = loading.identity().as_ref() else { return true; };
            if *baseline {
                base_wanted.as_ref().is_none_or(|wanted| !identity.same_target(wanted))
            } else {
                wanted.as_ref().is_none_or(|wanted| !identity.matches(wanted))
            }
        }) {
            if !retire_loading(world, &mut surface) { return; }
            return;
        }
        if wanted.is_none() && surface.slot.visible().is_some() {
            show_rest(world, &mut surface);
            if !retire_visible(world, &mut surface) { return; }
            return;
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
        if surface.slot.loading().is_some() {
            let (identity, baseline) = surface.slot.loading().unwrap().identity().clone().expect("文件候选带身份");
            let result = {
                let surface = &mut *surface;
                let base = surface.base.as_ref().expect("文件候选已有原表面");
                surface.slot.loading_mut().unwrap().advance(world, base, identity.node, identity.entity, BUDGET)
            };
            match result {
                Ok(CandidateProgress::Pending | CandidateProgress::Ready) => {}
                Ok(CandidateProgress::Unchanged) if !baseline => {
                    show_rest(world, &mut surface);
                    set_status(world, &identity, ModelGestureStatus::Unchanged);
                    retire_loading(world, &mut surface);
                }
                Ok(CandidateProgress::Unchanged) => {
                    base_failure(world, &mut surface, "基础网格没有编码结果".into());
                    retire_loading(world, &mut surface);
                }
                Err(error) => {
                    if baseline { base_failure(world, &mut surface, error); }
                    else { set_status(world, &identity, ModelGestureStatus::Failed(error)); }
                    retire_loading(world, &mut surface);
                }
            }
            return;
        }
        if surface.retired.is_some() || surface.slot.retiring() { return; }
        if surface.base.as_ref().is_some_and(|base| base.requires_unskinned) && surface.baseline.is_none() {
            let document = base_identity.document.clone();
            let node = base_identity.node;
            let task = AsyncComputeTaskPool::get().spawn(async move {
                candidate_asset::prepare(document.encode_self_contained_preview()?, node, true).map(|prepared| Some((prepared, ())))
            });
            surface.slot.loading = Some(PreviewCandidate::new(Some((base_identity, true)), task));
            return;
        }
        let ready = world.get_resource::<AssetPreviewState>().is_some_and(|preview|
            preview.modeling_base_mesh_ready(&base_identity.document, base_identity.node,
                base_identity.entity, base_identity.world));
        if !ready { return; }
        let Some(identity) = wanted else { return; };
        if status_is_final(world, &identity) { return; }
        set_status(world, &identity, ModelGestureStatus::Pending);
        let Some(candidate) = candidate else { return; };
        let node = identity.node;
        let unskinned = surface.base.as_ref().is_some_and(|base| base.requires_unskinned);
        let task = AsyncComputeTaskPool::get().spawn(async move {
            candidate.encode()?.map(|bytes| candidate_asset::prepare(bytes, node, unskinned).map(|prepared| (prepared, ()))).transpose()
        });
        surface.slot.loading = Some(PreviewCandidate::new(Some((identity, false)), task));
    });
}

/// Transform 已传播后再核对冻结姿态；同一帧只翻转两个父级的显隐。
pub(super) fn adopt(world: &mut World) {
    world.resource_scope(|world, mut surface: Mut<SurfaceProjection>| {
        history::adopt(world, &mut surface);
        if surface.history.is_some() { return; }
        let Some(request) = world.get_resource::<MeshEditState>().and_then(MeshEditState::native_model_base) else { return; };
        let Some(base_identity) = identify(world, &request.document, request.node, request.entity, request.world, 0) else { return; };
        if surface.identity.as_ref().is_none_or(|identity| !identity.same_target(&base_identity))
            || surface.base.as_ref().is_none_or(|base| base.cursor != 0) || surface.baseline_failed
        { return; }
        if world.get::<GlobalTransform>(base_identity.entity).is_none_or(|value| value.to_matrix() != base_identity.world) {
            base_failure(world, &mut surface, "模型姿态已变化，请重新进入网格编辑".into());
            return;
        }
        if world.get::<MorphWeights>(base_identity.entity)
            .is_some_and(|weights| weights.weights().iter().any(|weight| *weight != 0.0))
        {
            base_failure(world, &mut surface, "形态姿态尚未归零，请重新进入网格编辑".into());
            return;
        }
        let already_ready = world.get_resource::<AssetPreviewState>().is_some_and(|preview|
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
        let Some(loading) = surface.slot.loading().filter(|loading| loading.ready()) else { return; };
        let Some((identity, baseline)) = loading.identity().clone() else { return; };
        if baseline {
            if !identity.same_target(&base_identity) { return; }
        } else {
            let candidate = world.get_resource::<MeshEditState>().and_then(MeshEditState::native_surface_candidate);
            if candidate.as_ref().and_then(|candidate| identify(world, &candidate.document,
                candidate.node, candidate.entity, candidate.world, candidate.ticket))
                .is_none_or(|current| !current.matches(&identity)) { return; }
        }
        let old_group = if baseline {
            surface.base.as_ref().map(|base| base.group)
        } else {
            surface.slot.visible().and_then(Visible::group)
                .or_else(|| surface.baseline.as_ref().and_then(Visible::group))
                .or_else(|| surface.base.as_ref().map(|base| base.group))
        };
        let Some(old_group) = old_group else { return; };
        if let Err(error) = surface.slot.publish(world, old_group) {
            if baseline { base_failure(world, &mut surface, error); }
            else { set_status(world, &identity, ModelGestureStatus::Failed(error)); }
            retire_loading(world, &mut surface);
            return;
        }
        if baseline {
            surface.baseline = surface.slot.take_visible();
            if let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() {
                preview.modeling_surface = Some(DisplayedModelingBase { document: identity.document.clone(),
                    node: identity.node, entity: identity.entity, world: identity.world });
                preview.modeling_surface_failure = None;
            }
        } else {
            if let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() {
                preview.displayed_gesture = Some(DisplayedModelGesture { document: identity.document.clone(),
                    node: identity.node, entity: identity.entity, world: identity.world, ticket: identity.ticket });
            }
            set_status(world, &identity, ModelGestureStatus::Visible);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn document() -> Arc<AnimationDocument> {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../feathrise_editor_animation/tests/fixtures/animation_preview/skinned_rig.glb");
        Arc::new(AnimationDocument::load(&path).unwrap())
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
            assert!(candidate.prepare(&mut world, &base, &MeshCandidateAsset::test_asset(), 0, node, 1).is_err());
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
        assert!(candidate.prepare(&mut world, &base, &MeshCandidateAsset::test_asset(), 0, node, 1).is_err());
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
        let first = Identity { document: document.clone(), node: 0, entity: node, world: Mat4::IDENTITY, ticket: 10, root };
        let next = Identity { ticket: 11, ..first.clone() };
        assert!(first.same_target(&next));
        assert!(!first.matches(&next));
        let other = Identity { document: Arc::new((*document).clone()), ..next.clone() };
        assert!(!first.same_target(&other));

        let mut world = World::new();
        world.insert_resource(AssetPreviewState::default());
        let node = world.spawn_empty().id();
        let original = world.spawn((NodeSurfaceGroup { node }, Visibility::Hidden, ChildOf(node))).id();
        let base = world.spawn((NodeSurfaceCandidate { node }, Visibility::Hidden, ChildOf(node))).id();
        let candidate = world.spawn((NodeSurfaceCandidate { node }, Visibility::Inherited, ChildOf(node))).id();
        let mut projection = SurfaceProjection {
            base: Some(NodeSurfaces { node, direct: None, group: original, group_index: 0, group_search: 0,
                cursor: 0, restore: LinkedList::new(), restore_invalid: false,
                originals: BTreeMap::new(), requires_unskinned: true }),
            baseline: Some(Visible::from_visible(None, MeshCandidateAsset::test_asset(), base, node, ())),
            slot: PreviewSlot { visible: Some(Visible::from_visible(None, MeshCandidateAsset::test_asset(), candidate, node, ())), ..default() },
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
                let base = world.spawn((NodeSurfaceCandidate { node }, Visibility::Hidden, ChildOf(node))).id();
                let candidate = world.spawn((NodeSurfaceCandidate { node }, Visibility::Inherited, ChildOf(node))).id();
                let mut projection = SurfaceProjection {
                    base: Some(NodeSurfaces { node, direct: None, group: original, group_index: 0, group_search: 0,
                        cursor: 0, restore: LinkedList::new(), restore_invalid: false,
                        originals: BTreeMap::new(), requires_unskinned: true }),
                    baseline: Some(Visible::from_visible(None, MeshCandidateAsset::test_asset(), base, node, ())),
                    slot: PreviewSlot { visible: Some(Visible::from_visible(None, MeshCandidateAsset::test_asset(), candidate, node, ())), ..default() },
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
