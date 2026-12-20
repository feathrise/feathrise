//! 文件、场景共用候选的准备、发布、回执和撤回。来源只负责证明当前目标和提交文档。

use std::{collections::{BTreeMap, VecDeque}, sync::{Arc, atomic::{AtomicBool, Ordering}}};

use bevy::{asset::io::embedded::EmbeddedAssetRegistry,
    camera::{primitives::Aabb, visibility::{DynamicSkinnedMeshBounds, NoFrustumCulling, RenderLayers}},
    ecs::change_detection::DetectChanges,
    mesh::{morph::MeshMorphWeights, skinning::SkinnedMesh},
    prelude::*, tasks::{Task, futures::check_ready}};

use crate::authoring::AuthoringRetirement;
use super::group_watch::Check;
use super::{CandidateSource, CandidateSurface, NodeSurfaceCandidate, NodeSurfaceGroup, NodeSurfaces, VisibilityPair,
    paired_group_owned, paired_visibility_matches, set_paired_visibility,
    candidate_asset::{MeshCandidateAsset, PreparedMeshAsset}, mesh_asset_versions::{MeshAssetVersions, MeshGroupVersion, MeshWatchGroup},
    mesh_equivalence::MeshVersions, primitive_copy::CandidatePrimitive};

pub(crate) enum CandidateProgress { Pending, Ready, Unchanged }

mod gesture;
pub(crate) use gesture::Gesture;
use gesture::Receipt;
mod positions;

impl<I: Send + Sync + 'static, M: Send + Sync + 'static> CandidateSlot<I, M> {
    /// 手势文档和静置蒙皮基准共用一个后台席位、取消凭据及上传预算。
    pub(in crate::ui) fn prepare_document<F>(&mut self, world: &mut World, base: &NodeSurfaces, node: usize, identity: I,
        morph: Option<&[f32]>, budget: usize, prepare: impl FnOnce(Arc<AtomicBool>) -> F)
        -> Result<CandidateProgress, String>
    where F: Future<Output = Result<Option<(Arc<feathrise_editor_animation_model::data::AnimationDocument>, M)>, String>>
        + Send + 'static {
        if self.retiring() { return Ok(CandidateProgress::Pending); }
        if self.loading.is_none() {
            let cancel = Arc::new(AtomicBool::new(false));
            let task_cancel = cancel.clone();
            let unskinned = base.requires_unskinned;
            let geometry = world.get_resource().copied();
            let input = prepare(task_cancel.clone());
            let task = bevy::tasks::AsyncComputeTaskPool::get().spawn(async move {
                let Some((document, metadata)) = input.await? else { return Ok(None); };
                if task_cancel.load(Ordering::Acquire) { return Err("网格候选已取消".into()); }
                let structure = document.structure_snapshot()?;
                let prepared = super::candidate_asset::prepare(geometry, &structure, node, unskinned, &task_cancel)?;
                Ok(Some((prepared, metadata)))
            });
            self.loading = Some(CandidateLifecycle::new_cancellable(identity, task, cancel));
        }
        self.loading.as_mut().unwrap().advance(world, base, node, base.node, morph, budget)
    }
}

/// 每个图元在真实创建前冻结来源、网格和边界；资产观察一直保留到候选退休。
pub(in crate::ui) struct PrimitiveEvidence {
    pub source: Entity,
    pub source_mesh: Handle<Mesh>,
    pub child: Option<Entity>,
    pub index: usize,
    pub mesh: Handle<Mesh>,
    // 临时坐标只写入私有副本。冻结网格及其资产版本始终保留，用于核对来源和回收。
    preview: Option<Handle<Mesh>>,
    pub bounds: Aabb,
    pub versions: MeshVersions,
}

/// 手势、草稿与静态历史候选共同持有同一份来源及显示证明。
#[derive(Default)]
pub(in crate::ui) struct SurfaceProof {
    pub items: BTreeMap<usize, PrimitiveEvidence>,
    group: Option<(MeshWatchGroup, MeshGroupVersion, Entity)>,
    positions: Option<positions::PositionWatch>,
}

impl SurfaceProof {
    /// 历史静态预览以即将写回的完整网格为来源。事件未收口时不取得任何引用。
    pub fn record(&mut self, world: &mut World, base: &NodeSurfaces, index: usize, source_mesh: Handle<Mesh>,
        mesh: Handle<Mesh>, bounds: Aabb) -> Result<bool, String> {
        let source = *base.originals.get(&index).ok_or("候选图元没有对应原实体")?;
        let Some(meshes) = world.get_resource_ref::<Assets<Mesh>>() else { return Ok(false); };
        if meshes.get(&mesh).is_none() || meshes.get(&source_mesh).is_none() { return Ok(false); }
        let tick = meshes.last_changed();
        let Some(mut tracker) = world.get_resource_mut::<MeshAssetVersions>() else { return Ok(false); };
        if !tracker.caught_up(tick) { return Ok(false); }
        if base.originals.len() > 1 {
            let (group, _, _) = *self.group.get_or_insert_with(|| {
                let group = tracker.new_group();
                (group, tracker.group_version(group).unwrap(), base.group)
            });
            tracker.watch_group_caught_up(group, &[source_mesh.id(), mesh.id()], tick).expect("已核对资产事件");
        } else {
            tracker.watch_caught_up(source_mesh.id(), tick).expect("独占收口后原网格可登记");
            tracker.watch_caught_up(mesh.id(), tick).expect("独占收口后候选网格可登记");
        }
        let versions = tracker.pair(source_mesh.id(), mesh.id()).expect("刚登记的网格必须有版本");
        self.items.insert(index, PrimitiveEvidence { source, source_mesh, child: None, index, mesh, preview: None, bounds, versions });
        Ok(true)
    }

    pub fn retire(&mut self, world: &mut World, budget: usize) -> bool {
        if self.items.is_empty() { return true; }
        let mut versions = world.resource_mut::<MeshAssetVersions>();
        for _ in 0..budget {
            let Some((_, item)) = self.items.pop_first() else { break; };
            if let (Some(watch), Some(preview)) = (&self.positions, &item.preview) {
                versions.unwatch_group(watch.group, preview.id());
            }
            // 同一 AssetId 也有两份独立登记。
            for id in [item.source_mesh.id(), item.mesh.id()] {
                if let Some((group, _, _)) = self.group { versions.unwatch_group(group, id); }
                else { versions.unwatch(id); }
            }
        }
        if !self.items.is_empty() { return false; }
        if let Some((group, _, _)) = self.group.take() { versions.retire_group(group); }
        if let Some(watch) = self.positions.take() { versions.retire_group(watch.group); }
        true
    }
}

/// 同一节点只保留一个在途候选和一个可见候选；旧画面直到新画面取得发布权才退休。
pub(crate) struct CandidateSlot<I, M> {
    pub(super) loading: Option<CandidateLifecycle<I, M>>,
    pub(super) visible: Option<CandidateLifecycle<I, M>>,
    pub(super) retiring: Option<CandidateLifecycle<I, M>>,
    receipt: Option<Receipt<I>>,
}

impl<I, M> Default for CandidateSlot<I, M> {
    fn default() -> Self { Self { loading: None, visible: None, retiring: None, receipt: None } }
}

impl<I: Send + Sync + 'static, M: Send + Sync + 'static> CandidateSlot<I, M> {
    pub(crate) fn loading(&self) -> Option<&CandidateLifecycle<I, M>> { self.loading.as_ref() }
    pub(crate) fn loading_mut(&mut self) -> Option<&mut CandidateLifecycle<I, M>> { self.loading.as_mut() }
    pub(crate) fn visible(&self) -> Option<&CandidateLifecycle<I, M>> { self.visible.as_ref() }
    #[cfg(test)]
    pub(in crate::ui) fn retiring_group(&self) -> Option<Entity> { self.retiring.as_ref().and_then(CandidateLifecycle::group) }
    pub(crate) fn retiring(&self) -> bool { self.retiring.is_some() }
    pub(crate) fn take_visible(&mut self) -> Option<CandidateLifecycle<I, M>> {
        self.invalidate_gesture();
        self.visible.take()
    }

    /// 旧候选即使还在等待退休槽，也要立即通知后台停止准备。
    pub(crate) fn cancel_loading(&self) {
        if let Some(candidate) = &self.loading { candidate.cancel_task(); }
    }

    pub(crate) fn start_with(&mut self, make: impl FnOnce() -> CandidateLifecycle<I, M>) -> bool {
        if self.loading.is_some() || self.retiring.is_some() { return false; }
        self.loading = Some(make());
        true
    }

    pub(crate) fn retire_loading(&mut self) -> bool {
        self.cancel_loading();
        if self.retiring.is_some() { return false; }
        self.retiring = self.loading.take();
        true
    }

    pub(crate) fn retire_visible(&mut self) -> bool {
        if self.retiring.is_some() { return false; }
        self.retiring = self.take_visible();
        true
    }

    pub(crate) fn retire_owned(&mut self, candidate: CandidateLifecycle<I, M>)
        -> Result<(), CandidateLifecycle<I, M>> {
        if self.retiring.is_some() { return Err(candidate); }
        self.retiring = Some(candidate);
        Ok(())
    }

    pub(crate) fn retire_step(&mut self, world: &mut World, budget: usize) -> Result<bool, String> {
        let Some(candidate) = self.retiring.as_mut() else { return Ok(true); };
        let result = candidate.retire_step(world, budget);
        if matches!(result, Ok(false)) { return Ok(false); }
        let candidate = self.retiring.take().expect("已核对退休候选");
        world.resource_mut::<AuthoringRetirement>().push(candidate);
        result
    }

    /// 同一帧切换旧画面并保留其资产；调用方须先在独占 World 下完成来源证明。
    pub(crate) fn publish(&mut self, world: &mut World, fallback: Entity) -> Result<(), String> {
        if self.retiring.is_some() { return Err("上一候选仍在回收".into()); }
        let node = self.loading.as_ref().and_then(|candidate| candidate.body.as_ref())
            .map(|body| body.surface.node).ok_or("候选表面尚未准备")?;
        let showing = self.loading.as_ref().and_then(|candidate| candidate.body.as_ref())
            .map(|body| body.surface.display_visibility).ok_or("候选表面尚未准备")?;
        // 发布前必须证明旧组仍属于同一节点；否则不能隐藏外部接管的画面。
        let previous = if let Some(visible) = &self.visible {
            let body = visible.body.as_ref().ok_or("已显示候选已失效")?;
            if body.surface.node != node || !body.surface.owns_group(world) {
                return Err("已显示候选已被接管".into());
            }
            body.surface.group
        } else { fallback };
        if !owns_surface(world, previous, node)
            || world.get::<Transform>(previous) != Some(&Transform::IDENTITY)
            || !paired_visibility_matches(world, previous, showing)
        { return Err("原画面已变化或被接管".into()); }
        self.loading.as_mut().ok_or("候选表面尚未准备")?.reveal(world, previous)?;
        self.retiring = self.take_visible();
        self.visible = self.loading.take();
        Ok(())
    }

    /// 退出时已无法写回原组，仍须交还自己的候选及其资产监听。
    pub(crate) fn abandon_visible(&mut self, world: &mut World) {
        self.invalidate_gesture();
        if let Some(body) = self.visible.as_ref().and_then(|visible| visible.body.as_ref()) {
            let surface = &body.surface;
            super::hide_owned_candidate(world, surface.group, surface.forced_group, surface.node, surface.display_visibility);
        }
        self.retire_visible();
    }

    /// 取消时恢复原表面；调用方先证明该表面仍归属于原实例。
    pub(crate) fn restore(&mut self, world: &mut World, fallback: Entity) -> Result<(), String> {
        self.invalidate_gesture();
        let Some(visible) = self.visible.as_ref() else { return Ok(()); };
        let body = visible.body.as_ref().ok_or("已显示候选已失效")?;
        if world.get_entity(body.surface.node).is_err() { return Ok(()); }
        if !body.surface.owns_group(world)
            || !owns_surface(world, fallback, body.surface.node)
            || world.get::<Transform>(body.surface.group) != Some(&Transform::IDENTITY)
            || world.get::<Transform>(fallback) != Some(&Transform::IDENTITY)
        { return Err("已显示候选或原表面已被接管".into()); }
        // 失效时可以先撤回画面，稍后再分帧退休。重复撤回仍须核实两个组的归属。
        if paired_visibility_matches(world, body.surface.group, Visibility::Hidden)
            && paired_visibility_matches(world, fallback, body.surface.display_visibility) { return Ok(()); }
        if !paired_visibility_matches(world, body.surface.group, body.surface.display_visibility)
            || !paired_visibility_matches(world, fallback, Visibility::Hidden)
        { return Err("已显示候选或原表面已被接管".into()); }
        set_paired_visibility(world, body.surface.group, Visibility::Hidden);
        set_paired_visibility(world, fallback, body.surface.display_visibility);
        Ok(())
    }
}

struct CandidateBody<M> {
    surface: CandidateSurface,
    asset: MeshCandidateAsset,
    metadata: M,
}

/// 【功能设计】一次候选从后台编码、加载、显示到回收始终由同一对象持有。
/// 调用方必须在 reveal 前核对自己的来源、实例、姿态及资产版本。
pub(crate) struct CandidateLifecycle<I, M> {
    identity: I,
    task: Option<Task<Result<Option<(PreparedMeshAsset, M)>, String>>>,
    cancel: Option<Arc<AtomicBool>>,
    body: Option<CandidateBody<M>>,
    unchanged: bool,
    retiring_parent_cursor: Option<usize>,
    retiring_error: Option<String>,
}

impl<I: Send + Sync + 'static, M: Send + Sync + 'static> CandidateLifecycle<I, M> {
    pub(crate) fn new_cancellable(identity: I, task: Task<Result<Option<(PreparedMeshAsset, M)>, String>>,
        cancel: Arc<AtomicBool>) -> Self {
        Self { identity, task: Some(task), cancel: Some(cancel), body: None,
            unchanged: false, retiring_parent_cursor: None, retiring_error: None }
    }

    fn cancel_task(&self) {
        if let Some(cancel) = &self.cancel { cancel.store(true, Ordering::Release); }
    }

    /// 多实例复用已登记的草稿资产及边界，仍经过同一准备、发布和退休流程。
    pub(crate) fn from_asset(world: &mut World, identity: I, asset: MeshCandidateAsset,
        node: Entity, bounds: Arc<Vec<Aabb>>, metadata: M) -> Self {
        Self { identity, task: None, cancel: None, body: Some(CandidateBody {
            surface: CandidateSurface::with_shared_bounds(world, node, bounds), asset, metadata,
        }), unchanged: false, retiring_parent_cursor: None, retiring_error: None }
    }

    /// 历史交接已准备并显示的组继续进入同一退休流程。
    #[cfg(test)]
    pub(crate) fn from_visible(identity: I, asset: MeshCandidateAsset, group: Entity, node: Entity, metadata: M) -> Self {
        Self::from_visible_with(identity, asset, group, node, Visibility::Inherited, metadata)
    }

    #[cfg(test)]
    pub(crate) fn from_visible_with(identity: I, asset: MeshCandidateAsset, group: Entity, node: Entity,
        display_visibility: Visibility, metadata: M) -> Self {
        Self::from_visible_pair(identity, asset, group, None, node, display_visibility, metadata)
    }

    pub(crate) fn from_visible_pair(identity: I, asset: MeshCandidateAsset, group: Entity,
        forced_group: Option<Entity>, node: Entity, display_visibility: Visibility, metadata: M) -> Self {
        Self { identity, task: None, cancel: None, body: Some(CandidateBody {
            surface: CandidateSurface::from_visible_pair(group, forced_group, node, display_visibility), asset, metadata,
        }), unchanged: false, retiring_parent_cursor: None, retiring_error: None }
    }

    pub(crate) fn identity(&self) -> &I { &self.identity }
    pub(crate) fn group(&self) -> Option<Entity> { self.body.as_ref().map(|body| body.surface.group) }
    pub(crate) fn owns_surface(&self, world: &World) -> bool {
        self.body.as_ref().is_some_and(|body| body.surface.owns_group(world))
    }
    pub(crate) fn metadata(&self) -> Option<&M> { self.body.as_ref().map(|body| &body.metadata) }
    pub(crate) fn ready(&self) -> bool { self.body.as_ref().is_some_and(|body| body.surface.ready()) }

    pub(in crate::ui) fn attach_proof(&mut self, proof: SurfaceProof, bounds: Vec<Aabb>) {
        let surface = &mut self.body.as_mut().expect("已显示候选必须持有表面").surface;
        surface.bounds = Arc::new(bounds);
        surface.cursor = proof.items.len();
        surface.proof = proof;
    }

    /// 画布暂缺完整证明时仍检查已登记资产；未收口仅等待，真实变更才撤销旧画面。
    pub(in crate::ui) fn watched_assets_ready(&self, world: &World, check: Check) -> Result<bool, String> {
        let Some(body) = &self.body else { return Ok(true); };
        let surface = &body.surface;
        if surface.proof.items.is_empty() { return Ok(true); }
        let Some(meshes) = world.get_resource_ref::<Assets<Mesh>>() else { return Ok(false); };
        let Some(versions) = world.get_resource::<MeshAssetVersions>() else { return Ok(false); };
        if !versions.caught_up(meshes.last_changed()) { return Ok(false); }
        if let Some(watch) = &surface.proof.positions { watch.verify(world, versions)?; }
        if let Some((group, expected, source)) = surface.proof.group {
            if versions.group_version(group) != Some(expected)
                || !super::group_watch::current(world, source, surface.bounds.len(), check)
                || !super::group_watch::current(world, surface.group, surface.cursor, check) {
                return Err("候选图元组或网格资产在准备期间改变".into());
            }
            return Ok(true);
        }
        let Some(single) = surface.proof.items.values().next() else { return Ok(true); };
        if world.get::<Mesh3d>(single.source).is_none_or(|mesh| mesh.0.id() != single.source_mesh.id())
            || single.child.is_some_and(|child| world.get::<Mesh3d>(child)
                .is_none_or(|mesh| mesh.0 != *single.displayed_mesh())) {
            return Err("原图元或候选网格句柄已变化".into());
        }
        if meshes.get(&single.source_mesh).is_none() || meshes.get(&single.mesh).is_none()
            || meshes.get(single.displayed_mesh()).is_none() {
            return Err("原图元或候选网格资产已移除".into());
        }
        if versions.pair(single.source_mesh.id(), single.mesh.id()) != Some(single.versions) {
            return Err("原图元或候选网格资产已变化".into());
        }
        Ok(true)
    }

    /// 缺少本帧资产事件只暂停，句柄、版本或归属变化才宣告失效。两种结果都不能授权发布或确认。
    pub(crate) fn readiness(&self, world: &World, base: &NodeSurfaces, visible: bool) -> Result<bool, String> {
        self.check_readiness(world, base, visible, Check::Authorize)
    }

    pub(crate) fn check_readiness(&self, world: &World, base: &NodeSurfaces, visible: bool, check: Check)
        -> Result<bool, String> {
        if !self.ready() || !self.watched_assets_ready(world, check)? { return Ok(false); }
        let valid = if base.originals.len() == 1 {
            self.single_primitive_with_visibility(world, base,
                if visible { base.display_visibility() } else { Visibility::Hidden }).is_some()
        } else {
            let surface = &self.body.as_ref().expect("候选表面已完整准备").surface;
            surface.node == base.node && super::candidate_current(world, surface.group, surface.forced_group, base.node,
                if visible { base.display_visibility() } else { Visibility::Hidden }, base.originals.len(), check)
                && surface.proof.items.len() == base.originals.len()
                && surface.proof.group.is_some_and(|(_, _, source)| source == base.group)
                && surface.display_visibility == base.display_visibility()
                && (!visible || paired_visibility_matches(world, base.group, Visibility::Hidden))
                && base.intact(world, check)
        };
        if !valid { return Err("候选图元或来源已被其他操作修改".into()); }
        Ok(true)
    }

    pub(crate) fn geometry(&self, index: usize) -> Option<(Handle<Mesh>, Aabb)> {
        let item = self.body.as_ref()?.surface.proof.items.get(&index)?;
        item.preview.is_none().then(|| (item.mesh.clone(), item.bounds))
    }

    /// 只核对静态、解绑蒙皮或保留节点形态引用的单图元。调用前已核对资产及版本。
    fn single_primitive_with_visibility(&self, world: &World, base: &NodeSurfaces,
        candidate_visibility: Visibility) -> Option<(Entity, Aabb)> {
        let body = self.body.as_ref()?;
        let surface = &body.surface;
        let evidence = surface.proof.items.values().next()?;
        let child = evidence.child?;
        let source_group = base.primitive_group(world, evidence.source)?;
        let candidate_group = if source_group == base.group { surface.group } else { surface.forced_group? };
        if surface.node != base.node || !super::candidate_current(world, surface.group, surface.forced_group,
            base.node, candidate_visibility, 1, Check::Authorize)
            || !base.owns_group(world) || world.get::<Transform>(base.group) != Some(&Transform::IDENTITY)
            || world.get::<Visibility>(base.group).is_none_or(|visibility|
                !paired_visibility_matches(world, base.group, *visibility)
                    || candidate_visibility != Visibility::Hidden && *visibility != Visibility::Hidden)
            || surface.display_visibility != base.display_visibility()
            || surface.bounds.get(evidence.index) != Some(&evidence.bounds) || !base.accepts_primitive_count(surface.bounds.len())
            || base.originals.get(&evidence.index) != Some(&evidence.source)
        {
            return None;
        }
        let candidates = world.get::<Children>(candidate_group)?;
        if !base.in_place() && world.get::<Children>(source_group).is_none_or(|originals|
                originals.len() != 1 || originals[0] != evidence.source)
            || candidates.len() != 1 || candidates[0] != child
            || [base.group, base.forced_group.as_ref().map_or(base.group, |group| group.entity)]
                .into_iter().any(|group| group != source_group && world.get::<Children>(group).is_some_and(|children| !children.is_empty()))
            || [surface.group, surface.forced_group.unwrap_or(surface.group)]
                .into_iter().any(|group| group != candidate_group && world.get::<Children>(group).is_some_and(|children| !children.is_empty()))
        { return None; }
        if world.get::<CandidatePrimitive>(child).is_none_or(|marker| marker.group != candidate_group)
            || world.get::<CandidateSource>(child).is_none_or(|marker| marker.group != candidate_group || marker.original != evidence.source)
            || world.get::<ChildOf>(child).map(ChildOf::parent) != Some(candidate_group)
            || world.get::<Children>(child).is_some_and(|children| !children.is_empty())
            || !base.in_place() && world.get::<ChildOf>(evidence.source).map(ChildOf::parent) != Some(source_group)
        { return None; }
        let source = world.get_entity(evidence.source).ok()?;
        let candidate = world.get_entity(child).ok()?;
        let source_material = source.get::<MeshMaterial3d<StandardMaterial>>()?;
        let candidate_material = candidate.get::<MeshMaterial3d<StandardMaterial>>()?;
        // 静置蒙皮预览只解绑骨骼；形态仍必须引用同一个节点，与 PrimitiveCopy 的复制策略一致。
        let morph = match (source.get::<MeshMorphWeights>(), candidate.get::<MeshMorphWeights>()) {
            (None, None) => false,
            (Some(MeshMorphWeights::Reference(a)), Some(MeshMorphWeights::Reference(b)))
                if *a == base.node && a == b => true,
            _ => return None,
        };
        if source.contains::<bevy::ecs::entity_disabling::Disabled>()
            || candidate.contains::<bevy::ecs::entity_disabling::Disabled>()
            || candidate.get::<Aabb>() != Some(&evidence.bounds)
            || candidate_material.0 != source_material.0
            || source.get::<Transform>().is_none() || candidate.get::<Transform>() != source.get::<Transform>()
            || source.get::<Visibility>().is_none() || candidate.get::<Visibility>() != if base.in_place() { Some(&Visibility::Inherited) } else { source.get::<Visibility>() }
            || candidate.get::<RenderLayers>() != source.get::<RenderLayers>()
            || source.contains::<SkinnedMesh>() && !base.requires_unskinned || candidate.contains::<SkinnedMesh>()
            || candidate.contains::<NoFrustumCulling>() != (source.contains::<NoFrustumCulling>() || morph)
            || candidate.contains::<DynamicSkinnedMeshBounds>()
            || source.contains::<DynamicSkinnedMeshBounds>() && !base.requires_unskinned
            || candidate.contains::<bevy::light::NotShadowCaster>() != source.contains::<bevy::light::NotShadowCaster>()
            || candidate.contains::<bevy::light::NotShadowReceiver>() != source.contains::<bevy::light::NotShadowReceiver>()
        { return None; }
        Some((child, evidence.bounds))
    }

    /// 后台结果注册后逐帧复制图元；没有变化不生成或显示临时组。
    pub(crate) fn advance(&mut self, world: &mut World, base: &NodeSurfaces,
        node: usize, entity: Entity, expected_morph: Option<&[f32]>, budget: usize) -> Result<CandidateProgress, String> {
        if let Some(task) = self.task.as_mut() {
            let Some(result) = check_ready(task) else { return Ok(CandidateProgress::Pending); };
            self.task = None;
            let Some((prepared, metadata)) = result? else {
                self.unchanged = true;
                return Ok(CandidateProgress::Unchanged);
            };
            let asset = prepared.asset;
            let surface = CandidateSurface::new(world, entity, prepared.bounds);
            self.body = Some(CandidateBody { surface, asset, metadata });
        }
        if self.unchanged { return Ok(CandidateProgress::Unchanged); }
        let Some(body) = self.body.as_mut() else { return Err("候选生命周期已失效".into()); };
        if !body.asset.upload_step(world)? { return Ok(CandidateProgress::Pending); }
        body.surface.prepare(world, base, &body.asset, node, entity, expected_morph, budget)?;
        Ok(if body.surface.ready() { CandidateProgress::Ready } else { CandidateProgress::Pending })
    }

    /// 两组必须仍归属原节点；原入口在同一独占 World 操作中先核对完整身份。
    pub(crate) fn reveal(&mut self, world: &mut World, previous: Entity) -> Result<(), String> {
        let body = self.body.as_ref().ok_or("候选表面尚未就绪")?;
        let group = body.surface.group;
        super::group_watch::flush(world);
        if !self.watched_assets_ready(world, Check::Authorize)? { return Err("候选网格尚未完成事件收口".into()); }
        if !body.surface.ready() || group == previous || !body.surface.owns_group(world)
            || !body.surface.proof.items.is_empty() && !super::group_watch::current(world, group,
                body.surface.proof.items.len(), Check::Authorize)
            || !paired_visibility_matches(world, group, Visibility::Hidden)
            || !paired_group_owned(world, previous) || world.get::<Visibility>(previous).is_none()
        { return Err("候选表面或原画面已变化".into()); }
        set_paired_visibility(world, previous, Visibility::Hidden);
        set_paired_visibility(world, group, body.surface.display_visibility);
        Ok(())
    }

    /// 任务完成前不能丢弃其大字节；图元组只回收本次创建且仍归属本组的实体。
    pub(crate) fn retire_step(&mut self, world: &mut World, budget: usize) -> Result<bool, String> {
        self.cancel_task();
        if let Some(task) = self.task.as_mut() {
            let Some(result) = check_ready(task) else { return Ok(false); };
            self.task = None;
            world.resource_mut::<AuthoringRetirement>().push(result);
        }
        let Some(body) = self.body.as_mut() else { return Ok(true); };
        super::group_watch::release(world, body.surface.group, body.surface.forced_group);
        if !body.surface.proof.retire(world, budget) { return Ok(false); }
        if let Some(forced) = body.surface.forced_group {
            if !body.surface.owns_group(world) {
                // 配对关系被接管后，两组都不能再按旧凭据回收；存活组分别持有资源。
                let body = self.body.take().expect("已核对候选表面");
                for group in [body.surface.group, forced] {
                    if world.get_entity(group).is_ok() { retain_for_group(world, group, body.asset.clone()); }
                }
                let asset = body.asset.retire(world.resource::<EmbeddedAssetRegistry>());
                world.resource_mut::<AuthoringRetirement>().push((body.surface, body.metadata, asset));
                return Err("候选配对表面已被其他操作接管".into());
            }
            let result = reclaim_group(world, forced, body.surface.node, &mut self.retiring_parent_cursor, budget);
            if matches!(result, Ok(false)) { return Ok(false); }
            if let Err(error) = result {
                if world.get_entity(forced).is_ok() { retain_for_group(world, forced, body.asset.clone()); }
                self.retiring_error = Some(error);
            }
            let group = body.surface.group;
            if owns_group(world, group, body.surface.node)
                && world.get::<Visibility>(group) == Some(&Visibility::Hidden)
                && world.get::<VisibilityPair>(group).is_some_and(|pair| pair.forced == forced) {
                world.entity_mut(group).remove::<VisibilityPair>();
            }
            self.body.as_mut().unwrap().surface.forced_group = None;
            self.retiring_parent_cursor = None;
            return Ok(false);
        }
        let body = self.body.as_ref().unwrap();
        let result = reclaim_group(world, body.surface.group, body.surface.node,
            &mut self.retiring_parent_cursor, budget);
        if matches!(result, Ok(false)) { return Ok(false); }
        let body = self.body.take().expect("已核对候选表面");
        if result.is_err() && world.get_entity(body.surface.group).is_ok() {
            // 外部接管后不再改动该组；资产随组持有，不占用编辑器唯一退休槽。
            retain_for_group(world, body.surface.group, body.asset);
            world.resource_mut::<AuthoringRetirement>().push((body.surface, body.metadata));
        } else {
            let asset = body.asset.retire(world.resource::<EmbeddedAssetRegistry>());
            world.resource_mut::<AuthoringRetirement>().push((body.surface, body.metadata, asset));
        }
        match self.retiring_error.take() { Some(error) => Err(error), None => result }
    }
}

/// 外部接管的组仍持有候选资产；仅在冲突时登记，组销毁后再释放注册和强句柄。
#[derive(Resource, Default)]
pub(super) struct RetainedGroupAssets {
    pending: VecDeque<(Entity, MeshCandidateAsset)>,
}

fn retain_for_group(world: &mut World, group: Entity, asset: MeshCandidateAsset) {
    world.get_resource_or_init::<RetainedGroupAssets>().pending.push_back((group, asset));
}

/// 只轮询发生冲突的组，避免外部删除标记或观察者后遗留资产；每帧按既有预算推进。
pub(super) fn release_retained_assets(registry: Res<EmbeddedAssetRegistry>,
    mut retained: Option<ResMut<RetainedGroupAssets>>, mut retirement: ResMut<AuthoringRetirement>,
    entities: Query<(), bevy::ecs::query::Allow<bevy::ecs::entity_disabling::Disabled>>) {
    let Some(retained) = retained.as_mut() else { return; };
    for _ in 0..retained.pending.len().min(super::BUDGET) {
        let (group, asset) = retained.pending.pop_front().expect("已核对待检查资产数");
        // 驻留停用只暂停显示。由外部接管的组仍使用这些句柄，销毁后才能释放。
        if entities.contains(group) {
            retained.pending.push_back((group, asset));
        } else {
            retirement.push(asset.retire(&registry));
        }
    }
}

fn owns_group(world: &World, group: Entity, node: Entity) -> bool {
    world.get::<NodeSurfaceCandidate>(group).is_some_and(|marker| marker.node == node)
        && world.get::<ChildOf>(group).map(ChildOf::parent) == Some(node)
}

/// 旧画面可能是原图元组，也可能是同一节点已经发布的候选组。
fn owns_surface(world: &World, group: Entity, node: Entity) -> bool {
    (world.get::<NodeSurfaceGroup>(group).is_some_and(|marker| marker.node == node)
        || world.get::<NodeSurfaceCandidate>(group).is_some_and(|marker| marker.node == node))
        && world.get::<ChildOf>(group).map(ChildOf::parent) == Some(node)
}

/// 历史交接产生的候选组也复用此有界回收，不得删除外部插入的子实体。
pub(super) fn reclaim_group(world: &mut World, group: Entity, node: Entity,
    parent_cursor: &mut Option<usize>, budget: usize) -> Result<bool, String> {
    if world.get_entity(group).is_err() { return Ok(true); }
    if !owns_group(world, group, node) { return Err("候选组已被其他操作接管".into()); }
    for _ in 0..budget {
        if !owns_group(world, group, node) { return Err("候选组在回收期间被其他操作接管".into()); }
        if world.get::<Visibility>(group) != Some(&Visibility::Hidden) {
            return Err("候选组的显示状态已被其他操作接管".into());
        }
        let child = world.get::<Children>(group).and_then(|children| children.last()).copied();
        if let Some(child) = child {
            if world.get::<CandidatePrimitive>(child).is_none_or(|marker| marker.group != group)
                || world.get::<ChildOf>(child).map(ChildOf::parent) != Some(group)
                || world.get::<Children>(child).is_some_and(|children| !children.is_empty())
            { return Err("候选组包含外部实体，已保留该组".into()); }
            world.despawn(child);
            continue;
        }
        let Some(mut children) = world.get_mut::<Children>(node) else { return Err("候选组父节点已失效".into()); };
        let end = parent_cursor.unwrap_or(children.len()).min(children.len());
        let start = end.saturating_sub(budget);
        let Some(offset) = children[start..end].iter().rposition(|child| *child == group) else {
            *parent_cursor = Some(if start == 0 { children.len() } else { start });
            return Ok(false);
        };
        let last = children.len() - 1;
        children.swap(start + offset, last);
        drop(children);
        world.despawn(group);
        *parent_cursor = None;
        return Ok(true);
    }
    Ok(false)
}

#[cfg(test)]
#[path = "candidate_first_watch_tests.rs"]
mod first_watch_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::{asset::{AssetApp, AssetPlugin}, gltf::Gltf};

    #[test]
    fn stale_loading_cancels_real_worker_even_when_retirement_slot_is_busy() {
        let pool = bevy::tasks::AsyncComputeTaskPool::get_or_init(bevy::tasks::TaskPool::new);
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let (started, received) = std::sync::mpsc::sync_channel(1);
        let task = pool.spawn(async move {
            started.send(()).unwrap();
            while !worker_cancel.load(Ordering::Acquire) { std::thread::yield_now(); }
            Err::<Option<(PreparedMeshAsset, ())>, _>("候选已取消".to_owned())
        });
        received.recv_timeout(std::time::Duration::from_secs(5)).expect("真实后台候选没有开始");
        let loading = CandidateLifecycle::new_cancellable((), task, cancel.clone());
        let retiring = CandidateLifecycle { identity: (), task: None, cancel: None, body: None,
            unchanged: false, retiring_parent_cursor: None, retiring_error: None };
        let mut slot = CandidateSlot { loading: Some(loading), retiring: Some(retiring), ..default() };
        let mut world = World::new();
        assert!(!slot.sync_gesture(&mut world, None, false, Entity::PLACEHOLDER).unwrap());
        assert!(slot.loading().is_some(), "旧退休槽仍应持有自己的资源");
        assert!(cancel.load(Ordering::Acquire), "即使暂不能转移所有权也必须取消真实后台任务");
        slot.retiring = None;
        assert!(!slot.sync_gesture(&mut world, None, false, Entity::PLACEHOLDER).unwrap());
        assert!(slot.loading().is_none());
        let task = slot.retiring.as_mut().unwrap().task.take().unwrap();
        match bevy::tasks::block_on(task) {
            Err(error) => assert!(error.contains("取消")),
            Ok(_) => panic!("过期候选不能继续发布"),
        }
    }

    #[test]
    fn single_visibility_follows_real_propagation_through_publish_and_restore() {
        use bevy::{camera::visibility::{InheritedVisibility, VisibilityPlugin},
            mesh::skinning::SkinnedMeshInverseBindposes, transform::TransformPlugin};

        for parent in [Visibility::Inherited, Visibility::Hidden] {
            for original in [Visibility::Inherited, Visibility::Hidden, Visibility::Visible] {
                let mut app = App::new();
                app.add_plugins((MinimalPlugins, AssetPlugin::default()))
                    .init_asset::<Image>().init_asset::<Mesh>().init_asset::<SkinnedMeshInverseBindposes>()
                    .add_plugins((TransformPlugin, VisibilityPlugin));
                let node = app.world_mut().spawn((Transform::IDENTITY, parent)).id();
                let source = app.world_mut().spawn((Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(),
                    Transform::IDENTITY, original, ChildOf(node))).id();
                app.update();
                let before = app.world().get::<InheritedVisibility>(source).unwrap().get();
                let mut base = NodeSurfaces::begin_direct(app.world_mut(), node, source, 0).unwrap();
                assert!(base.wrap_step(app.world_mut()).unwrap());
                app.update();
                assert_eq!(app.world().get::<InheritedVisibility>(source).unwrap().get(), before);

                let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
                let group = CandidateSurface::new(app.world_mut(), node, vec![bounds]).group;
                let child = super::super::PrimitiveCopy::new(app.world(), source, Handle::default(), bounds, false)
                    .unwrap().spawn(app.world_mut(), group, group).unwrap();
                let candidate = CandidateLifecycle::from_visible_with((), MeshCandidateAsset::test_asset(),
                    group, node, base.display_visibility(), ());
                let mut slot = CandidateSlot { loading: Some(candidate), ..default() };
                app.update();
                assert!(!app.world().get::<InheritedVisibility>(child).unwrap().get());
                slot.publish(app.world_mut(), base.group).unwrap();
                app.update();
                assert!(!app.world().get::<InheritedVisibility>(source).unwrap().get());
                assert_eq!(app.world().get::<InheritedVisibility>(child).unwrap().get(), before);

                slot.restore(app.world_mut(), base.group).unwrap();
                app.update();
                assert_eq!(app.world().get::<InheritedVisibility>(source).unwrap().get(), before);
                assert!(!app.world().get::<InheritedVisibility>(child).unwrap().get());
                assert!(base.unwrap_step(app.world_mut()));
                app.update();
                assert_eq!(app.world().get::<Visibility>(source), Some(&original));
                assert_eq!(app.world().get::<InheritedVisibility>(source).unwrap().get(), before);
            }
        }
    }

    #[test]
    fn mixed_primitive_visibility_follows_parent_through_publish_and_restore() {
        use bevy::{camera::visibility::{InheritedVisibility, VisibilityPlugin},
            mesh::skinning::SkinnedMeshInverseBindposes, transform::TransformPlugin};
        use feathrise_editor_animation_model::types::EmbeddedPrimitive;

        for parent in [Visibility::Hidden, Visibility::Inherited] {
            let mut app = App::new();
            app.add_plugins((MinimalPlugins, AssetPlugin::default()))
                .init_asset::<Image>().init_asset::<Mesh>().init_asset::<SkinnedMeshInverseBindposes>()
                .add_plugins((TransformPlugin, VisibilityPlugin));
            let node = app.world_mut().spawn((Transform::IDENTITY, parent)).id();
            let originals: Vec<_> = [Visibility::Visible, Visibility::Inherited, Visibility::Hidden]
                .into_iter().enumerate().map(|(index, visibility)| app.world_mut().spawn((Mesh3d::default(),
                    MeshMaterial3d::<StandardMaterial>::default(), Transform::IDENTITY, visibility,
                    EmbeddedPrimitive { index, material: None, inverted: false }, ChildOf(node))).id()).collect();
            app.update();
            let before: Vec<_> = originals.iter().map(|entity|
                app.world().get::<InheritedVisibility>(*entity).unwrap().get()).collect();
            assert_eq!(before, [true, parent == Visibility::Inherited, false]);
            let mut base = NodeSurfaces::begin(app.world_mut(), node).unwrap();
            while !base.wrap_step(app.world_mut()).unwrap() {}
            app.update();
            assert_eq!(originals.iter().map(|entity|
                app.world().get::<InheritedVisibility>(*entity).unwrap().get()).collect::<Vec<_>>(), before);

            let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
            let mut surface = CandidateSurface::new(app.world_mut(), node, vec![bounds; 3]);
            let mut copies = Vec::new();
            for source in &originals {
                let group = surface.group_for_source(app.world_mut(), &base, *source).unwrap();
                let copy = super::super::PrimitiveCopy::new(app.world(), *source, Handle::default(), bounds, false)
                    .unwrap().spawn(app.world_mut(), group, group).unwrap();
                copies.push(copy);
            }
            let candidate = CandidateLifecycle::from_visible_pair((), MeshCandidateAsset::test_asset(),
                surface.group, surface.forced_group, node, base.display_visibility(), ());
            let mut slot = CandidateSlot { loading: Some(candidate), ..default() };
            app.update();
            assert!(copies.iter().all(|entity| !app.world().get::<InheritedVisibility>(*entity).unwrap().get()),
                "隐藏中的候选不得提前显示 Visible 图元");
            slot.publish(app.world_mut(), base.group).unwrap();
            app.update();
            assert!(originals.iter().all(|entity| !app.world().get::<InheritedVisibility>(*entity).unwrap().get()),
                "发布后原表面的所有图元必须隐藏");
            assert_eq!(copies.iter().map(|entity|
                app.world().get::<InheritedVisibility>(*entity).unwrap().get()).collect::<Vec<_>>(), before);
            slot.restore(app.world_mut(), base.group).unwrap();
            app.update();
            assert_eq!(originals.iter().map(|entity|
                app.world().get::<InheritedVisibility>(*entity).unwrap().get()).collect::<Vec<_>>(), before);
            assert!(copies.iter().all(|entity| !app.world().get::<InheritedVisibility>(*entity).unwrap().get()));
            while !base.unwrap_step(app.world_mut()) {}
            app.update();
            for (entity, visibility) in originals.iter().zip([Visibility::Visible, Visibility::Inherited, Visibility::Hidden]) {
                assert_eq!(app.world().get::<Visibility>(*entity), Some(&visibility));
            }
        }
    }

    #[test]
    fn single_visibility_restore_keeps_external_change() {
        let mut world = World::new();
        let node = world.spawn(Visibility::Inherited).id();
        let source = world.spawn((Mesh3d::default(), Visibility::Visible, ChildOf(node))).id();
        let mut base = NodeSurfaces::begin_direct(&mut world, node, source, 0).unwrap();
        assert!(base.wrap_step(&mut world).unwrap());
        world.increment_change_tick();
        *world.get_mut::<Visibility>(source).unwrap() = Visibility::Hidden;
        assert!(base.unwrap_step(&mut world));
        assert!(!base.restore_valid());
        assert_eq!(world.get::<Visibility>(source), Some(&Visibility::Hidden));
        assert_eq!(world.get::<ChildOf>(source).unwrap().parent(), base.group);
    }

    pub(super) fn single_fixture<I>(identity: I) -> (App, NodeSurfaces,
        CandidateLifecycle<I, Option<Arc<feathrise_editor_animation_model::data::AnimationDocument>>>, Entity, Entity) {
        let mut app = App::new();
        // 让真实 AssetEventSystems 位于两个收口系统之间。缺少它时任何 Mesh 写入都会使全部凭据失效。
        app.add_plugins((MinimalPlugins, AssetPlugin::default())).init_asset::<Mesh>();
        super::super::mesh_asset_versions::install(&mut app);
        let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(Mesh::from(Cuboid::default()));
        app.world_mut().resource_mut::<MeshAssetVersions>().watch(mesh.id());
        app.world_mut().resource_mut::<MeshAssetVersions>().watch(mesh.id()); // 原网格和候选共用句柄。
        app.update();
        let world = app.world_mut();
        let versions = world.resource::<MeshAssetVersions>().pair(mesh.id(), mesh.id()).unwrap();
        let node = world.spawn_empty().id();
        let source = world.spawn((Mesh3d(mesh.clone()), MeshMaterial3d::<StandardMaterial>::default(),
            Transform::IDENTITY, Visibility::Inherited, ChildOf(node))).id();
        let mut base = NodeSurfaces::begin_direct(world, node, source, 0).unwrap();
        assert!(base.wrap_step(world).unwrap());
        let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
        let mut surface = CandidateSurface::new(world, node, vec![bounds]);
        let child = world.spawn((Mesh3d(mesh.clone()), MeshMaterial3d::<StandardMaterial>::default(),
            Transform::IDENTITY, Visibility::Inherited, bounds,
            CandidatePrimitive { group: surface.group }, CandidateSource { group: surface.group, original: source },
            ChildOf(surface.group))).id();
        super::super::group_watch::track(world, surface.group, child, None);
        surface.prepared = true;
        surface.proof.items.insert(0, PrimitiveEvidence {
            source, source_mesh: mesh.clone(), child: Some(child), index: 0, mesh, preview: None, bounds, versions,
        });
        let candidate = CandidateLifecycle { identity, task: None, cancel: None,
            body: Some(CandidateBody { surface, asset: MeshCandidateAsset::test_asset(), metadata: None }),
            unchanged: false, retiring_parent_cursor: None, retiring_error: None };
        (app, base, candidate, source, child)
    }

    #[test]
    fn single_candidate_rejects_changed_components_ownership_or_bounds() {
        for change in 0..23 {
            let (mut app, base, candidate, source, child) = single_fixture(());
            let world = app.world_mut();
            let group = candidate.group().unwrap();
            let other = world.spawn_empty().id();
            assert!(candidate.readiness(world, &base, false).unwrap());
            match change {
                0 => { world.entity_mut(child).insert(Mesh3d::default()); }
                1 => {
                    let handle = Assets::<StandardMaterial>::default().reserve_handle();
                    world.entity_mut(child).insert(MeshMaterial3d(handle));
                }
                2 => { world.entity_mut(child).insert(Transform::from_xyz(1.0, 0.0, 0.0)); }
                3 => { world.entity_mut(child).insert(Visibility::Hidden); }
                4 => { world.entity_mut(child).insert(Aabb::from_min_max(-Vec3::ONE, Vec3::ONE)); }
                5 => { world.entity_mut(child).insert(ChildOf(other)); }
                6 => { world.entity_mut(group).insert(ChildOf(other)); }
                7 => { world.entity_mut(group).insert(Visibility::Inherited); }
                8 => { world.entity_mut(group).insert(Transform::from_xyz(1.0, 0.0, 0.0)); }
                9 => { world.spawn(ChildOf(group)); }
                10 => { world.spawn(ChildOf(child)); }
                11 => { world.entity_mut(child).insert(SkinnedMesh::default()); }
                12 => { world.entity_mut(child).insert(RenderLayers::layer(2)); }
                13 => { world.entity_mut(group).insert(NodeSurfaceCandidate { node: other }); }
                14 => { world.entity_mut(source).insert(ChildOf(other)); }
                15 => { world.spawn(ChildOf(base.group)); }
                16 => { world.entity_mut(child).insert(CandidatePrimitive { group: other }); }
                17 => { world.entity_mut(child).insert(bevy::light::NotShadowCaster); }
                18 => { world.entity_mut(child).insert(CandidateSource { group: other, original: source }); }
                19 => { world.entity_mut(child).insert(CandidateSource { group, original: other }); }
                20 => { world.entity_mut(child).insert(bevy::ecs::entity_disabling::Disabled); }
                21 => { world.entity_mut(source).insert(bevy::ecs::entity_disabling::Disabled); }
                _ => { world.entity_mut(child).remove::<CandidateSource>(); }
            }
            assert!(candidate.readiness(world, &base, false).is_err(), "变化 {change} 必须撤销候选证明");
            assert!(world.get_entity(child).is_ok());
        }
    }

    #[test]
    fn single_candidate_rejects_in_place_mesh_asset_write_after_capture() {
        let (mut app, base, candidate, _, child) = single_fixture(());
        let world = app.world_mut();
        let mesh = world.get::<Mesh3d>(child).unwrap().0.clone();
        assert!(candidate.readiness(world, &base, false).unwrap());
        world.increment_change_tick();
        world.resource_mut::<Assets<Mesh>>().get_mut(&mesh).unwrap()
            .insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[2.0, 3.0, 4.0]]);
        assert!(!candidate.readiness(world, &base, false).unwrap());
        app.update();
        assert!(candidate.readiness(app.world(), &base, false).is_err(), "收口后必须识别同句柄的网格改写");
    }

    #[test]
    fn visible_single_candidate_requires_the_matching_hidden_original() {
        let (mut app, base, candidate, _, child) = single_fixture(());
        let world = app.world_mut();
        let group = candidate.group().unwrap();
        assert!(candidate.readiness(world, &base, true).is_err());
        *world.get_mut::<Visibility>(base.group).unwrap() = Visibility::Hidden;
        *world.get_mut::<Visibility>(group).unwrap() = Visibility::Inherited;
        assert!(candidate.readiness(world, &base, true).unwrap());
        assert!(candidate.readiness(world, &base, false).is_err());
        *world.get_mut::<Visibility>(base.group).unwrap() = Visibility::Inherited;
        assert!(candidate.readiness(world, &base, true).is_err(), "原组重新可见时不再持有票据");
        *world.get_mut::<Visibility>(base.group).unwrap() = Visibility::Hidden;
        world.entity_mut(child).insert(Mesh3d::default());
        assert!(candidate.readiness(world, &base, true).is_err(), "候选图元换代时必须撤销票据");
    }

    #[test]
    fn gesture_waits_for_asset_events_and_rejects_a_replaced_single_primitive_before_publish() {
        let (mut app, base, candidate, _, child) = single_fixture(());
        let group = candidate.group().unwrap();
        let mut slot = CandidateSlot { loading: Some(candidate), ..default() };
        let world = app.world_mut();
        world.increment_change_tick();
        let unrelated = world.resource_mut::<Assets<Mesh>>().add(Mesh::from(Cuboid::default()));
        slot.adopt_gesture(world, &base, base.group, 0, &(), None).unwrap();
        assert!(matches!(slot.gesture(|_| true), Gesture::Pending));
        assert!(slot.loading().is_some() && !slot.retiring());
        assert_eq!(world.get::<Visibility>(base.group), Some(&Visibility::Inherited));
        assert_eq!(world.get::<Visibility>(group), Some(&Visibility::Hidden));

        app.update();
        let world = app.world_mut();
        assert!(slot.loading().unwrap().readiness(world, &base, false).unwrap());
        // 旧文件入口只处理 Ok(false)，单图元的 Err 曾在这里被放行。
        world.entity_mut(child).insert(Mesh3d(unrelated));
        slot.adopt_gesture(world, &base, base.group, 0, &(), None).unwrap();
        assert!(matches!(slot.gesture(|_| true), Gesture::Failed(_)));
        assert!(slot.retiring() && slot.visible().is_none());
        assert_eq!(world.get::<Visibility>(base.group), Some(&Visibility::Inherited));
        assert_eq!(world.get::<Visibility>(group), Some(&Visibility::Hidden));
    }

    #[test]
    fn shared_gesture_proof_expires_and_commit_holds_the_last_valid_picture_until_release() {
        let (mut app, base, mut candidate, _, child) = single_fixture(3_u64);
        let document = super::super::test_glb::document();
        candidate.body.as_mut().unwrap().metadata = Some(document.clone());
        let group = candidate.group().unwrap();
        let mut slot = CandidateSlot { loading: Some(candidate), ..default() };
        let world = app.world_mut();
        slot.adopt_gesture(world, &base, base.group, 0, &3, None).unwrap();
        let current = |ticket: &u64| *ticket == 3;
        assert!(matches!(slot.gesture(current), Gesture::Visible(after) if Arc::ptr_eq(&after, &document)));
        assert!(matches!(slot.gesture(|ticket| *ticket == 4), Gesture::Pending));
        slot.verify_gesture(world, None).unwrap();
        assert!(matches!(slot.gesture(current), Gesture::Pending), "来源凭据暂缺时只能保留画面");
        assert!(!slot.sync_gesture(world, None, true, base.group).unwrap());
        assert_eq!(world.get::<Visibility>(group), Some(&Visibility::Inherited));
        assert_eq!(world.get::<Visibility>(base.group), Some(&Visibility::Hidden));
        world.increment_change_tick();
        let _unrelated = world.resource_mut::<Assets<Mesh>>().add(Mesh::from(Cuboid::default()));
        slot.verify_gesture(world, Some((&base, &3))).unwrap();
        assert!(matches!(slot.gesture(current), Gesture::Pending));
        app.update();
        let world = app.world_mut();
        slot.verify_gesture(world, Some((&base, &3))).unwrap();
        assert!(matches!(slot.gesture(current), Gesture::Visible(after) if Arc::ptr_eq(&after, &document)));
        world.entity_mut(child).insert(Transform::from_xyz(2.0, 0.0, 0.0));
        assert!(slot.verify_gesture(world, Some((&base, &3))).is_err());
        assert!(matches!(slot.gesture(current), Gesture::Pending));
        assert!(!slot.sync_gesture(world, None, false, base.group).unwrap());
        assert!(slot.retiring() && slot.visible().is_none());
        assert_eq!(world.get::<Visibility>(group), Some(&Visibility::Hidden));
        assert_eq!(world.get::<Visibility>(base.group), Some(&Visibility::Inherited));
    }

    #[test]
    fn unchanged_gesture_restores_the_source_and_releases_both_candidate_slots() {
        let (mut app, base, candidate, _, _) = single_fixture(1_u64);
        let group = candidate.group().unwrap();
        let mut slot = CandidateSlot { loading: Some(candidate), ..default() };
        let world = app.world_mut();
        world.init_resource::<AuthoringRetirement>();
        bevy::tasks::AsyncComputeTaskPool::get_or_init(bevy::tasks::TaskPool::new);
        assert!(slot.try_publish(world, &base, base.group).unwrap());
        assert!(slot.sync_gesture(world, Some(&2), false, base.group).unwrap());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            slot.prepare_gesture(world, &base, base.group, 0, 2, None, None, 1, |_| async { Ok(None) });
            match slot.gesture(|ticket| *ticket == 2) {
                Gesture::Pending => std::thread::yield_now(),
                Gesture::Unchanged => break,
                _ => panic!("无变化手势不能产生可见草稿或失败回执"),
            }
            assert!(std::time::Instant::now() < deadline);
        }
        assert!(matches!(slot.gesture(|ticket| *ticket == 1), Gesture::Pending));
        slot.sync_gesture(world, Some(&3), false, base.group).unwrap();
        assert!(matches!(slot.gesture(|ticket| *ticket == 2), Gesture::Pending));
        assert!(slot.visible().is_none() && slot.loading().is_none() && slot.retiring());
        assert_eq!(world.get::<Visibility>(group), Some(&Visibility::Hidden));
        assert_eq!(world.get::<Visibility>(base.group), Some(&Visibility::Inherited));
    }

    #[test]
    fn candidate_slot_keeps_old_picture_until_new_candidate_is_published() {
        let mut world = World::new();
        let node = world.spawn_empty().id();
        let original = world.spawn(Visibility::Hidden).id();
        let old = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY,
            Visibility::Inherited, ChildOf(node))).id();
        let next = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY,
            Visibility::Hidden, ChildOf(node))).id();
        let mut slot = CandidateSlot { loading: Some(CandidateLifecycle::from_visible(2_u64,
            MeshCandidateAsset::test_asset(), next, node, "next")),
            visible: Some(CandidateLifecycle::from_visible(1_u64,
                MeshCandidateAsset::test_asset(), old, node, "old")), ..default() };
        assert_eq!(world.get::<Visibility>(old), Some(&Visibility::Inherited));
        assert_eq!(world.get::<Visibility>(next), Some(&Visibility::Hidden));
        slot.publish(&mut world, original).unwrap();
        assert_eq!(world.get::<Visibility>(old), Some(&Visibility::Hidden));
        assert_eq!(world.get::<Visibility>(next), Some(&Visibility::Inherited));
        assert_eq!(slot.visible().unwrap().identity(), &2);
        assert_eq!(slot.visible().unwrap().metadata(), Some(&"next"));
        assert!(slot.retiring());
    }

    #[test]
    fn failed_candidate_publication_does_not_hide_the_old_picture() {
        let mut world = World::new();
        let node = world.spawn_empty().id();
        let foreign_parent = world.spawn_empty().id();
        let original = world.spawn((NodeSurfaceGroup { node }, Transform::IDENTITY,
            Visibility::Inherited, ChildOf(node))).id();
        let next = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY,
            Visibility::Hidden, ChildOf(foreign_parent))).id();
        let mut slot = CandidateSlot::<u64, ()> { loading: Some(CandidateLifecycle::from_visible(1,
            MeshCandidateAsset::test_asset(), next, node, ())), ..default() };
        assert!(slot.publish(&mut world, original).is_err());
        assert_eq!(world.get::<Visibility>(original), Some(&Visibility::Inherited));
        assert!(slot.loading().is_some());
        assert!(slot.visible().is_none());
    }

    #[test]
    fn publishing_refuses_a_reparented_or_changed_visible_group() {
        for change in 0..4 {
            let mut world = World::new();
            let node = world.spawn_empty().id();
            let other = world.spawn_empty().id();
            let old = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY,
                Visibility::Inherited, ChildOf(node))).id();
            let next = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY,
                Visibility::Hidden, ChildOf(node))).id();
            let mut slot = CandidateSlot { loading: Some(CandidateLifecycle::from_visible(2_u64,
                MeshCandidateAsset::test_asset(), next, node, ())),
                visible: Some(CandidateLifecycle::from_visible(1_u64,
                    MeshCandidateAsset::test_asset(), old, node, ())), ..default() };
            match change {
                0 => { world.entity_mut(old).insert(ChildOf(other)); }
                1 => { world.entity_mut(old).insert(NodeSurfaceCandidate { node: other }); }
                2 => { world.entity_mut(old).insert(Transform::from_xyz(1.0, 0.0, 0.0)); }
                _ => { world.entity_mut(old).insert(Visibility::Hidden); }
            }
            let before = *world.get::<Visibility>(old).unwrap();
            assert!(slot.publish(&mut world, other).is_err());
            assert_eq!(world.get::<Visibility>(old), Some(&before));
            assert_eq!(world.get::<Visibility>(next), Some(&Visibility::Hidden));
            assert_eq!(slot.visible().unwrap().identity(), &1);
            assert_eq!(slot.loading().unwrap().identity(), &2);
            assert!(!slot.retiring());
        }
    }

    #[test]
    fn publishing_refuses_a_fallback_owned_by_another_node() {
        let mut world = World::new();
        let node = world.spawn_empty().id();
        let other = world.spawn_empty().id();
        let original = world.spawn((NodeSurfaceGroup { node: other }, Transform::IDENTITY,
            Visibility::Inherited, ChildOf(other))).id();
        let next = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY,
            Visibility::Hidden, ChildOf(node))).id();
        let mut slot = CandidateSlot::<u64, ()> { loading: Some(CandidateLifecycle::from_visible(1,
            MeshCandidateAsset::test_asset(), next, node, ())), ..default() };
        assert!(slot.publish(&mut world, original).is_err());
        assert_eq!(world.get::<Visibility>(original), Some(&Visibility::Inherited));
        assert_eq!(world.get::<Visibility>(next), Some(&Visibility::Hidden));
    }

    #[test]
    fn failed_retirement_transfers_the_asset_until_the_group_is_despawned() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Gltf>()
            .init_resource::<AuthoringRetirement>()
            .add_systems(Update, release_retained_assets);
        let world = app.world_mut();
        let node = world.spawn_empty().id();
        let group = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY,
            Visibility::Hidden, ChildOf(node))).id();
        let owned = world.spawn((CandidatePrimitive { group }, ChildOf(group))).id();
        let foreign = world.spawn(ChildOf(group)).id();
        let bytes = b"candidate asset kept during conflict".to_vec();
        let asset = MeshCandidateAsset::register(world.resource::<EmbeddedAssetRegistry>(),
            world.resource::<AssetServer>(), bytes.clone());
        let path = asset.gltf().unwrap().path().expect("已登记候选路径").path().to_path_buf();
        let mut slot = CandidateSlot::<u64, ()> { retiring: Some(CandidateLifecycle::from_visible(
            1, asset, group, node, ())), ..default() };

        assert!(slot.retire_step(world, 16).is_err());
        assert!(!slot.retiring()); // 冲突只报告一次，不阻塞下次编辑。
        assert!(world.get_entity(owned).is_ok());
        assert!(world.get_entity(foreign).is_ok());
        assert_eq!(world.resource::<RetainedGroupAssets>().pending.iter()
            .filter(|(entity, _)| *entity == group).count(), 1);
        // 检查真实注册来源仍存在，随后归还它以验证安全回收路径。
        let registry = world.resource::<EmbeddedAssetRegistry>();
        let retained = registry.remove_asset(&path).expect("冲突期间不能撤掉来源");
        assert_eq!(retained.value(), bytes);
        registry.insert_asset(path.clone(), &path, retained.value().to_vec());
        assert!(slot.retire_step(world, 16).unwrap());

        // 外部实体先自行离开；下一次预算检查才释放销毁组的来源和句柄。
        world.entity_mut(foreign).insert(ChildOf(node));
        world.despawn(group);
        assert!(world.get_entity(group).is_err());
        assert!(world.get_entity(foreign).is_ok());
        app.update();
        let world = app.world_mut();
        assert!(world.resource::<RetainedGroupAssets>().pending.is_empty());
        assert!(world.resource::<EmbeddedAssetRegistry>().remove_asset(&path).is_none());
    }

    #[test]
    fn reparented_group_retains_the_candidate_asset_and_releases_its_slot() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Gltf>()
            .init_resource::<AuthoringRetirement>()
            .add_systems(Update, release_retained_assets);
        let world = app.world_mut();
        let node = world.spawn_empty().id();
        let new_owner = world.spawn_empty().id();
        let group = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY,
            Visibility::Inherited, ChildOf(new_owner))).id();
        let asset = MeshCandidateAsset::register(world.resource::<EmbeddedAssetRegistry>(),
            world.resource::<AssetServer>(), b"reparented".to_vec());
        let path = asset.gltf().unwrap().path().unwrap().path().to_path_buf();
        let mut slot = CandidateSlot::<u64, ()> { retiring: Some(CandidateLifecycle::from_visible(
            1, asset, group, node, ())), ..default() };

        assert!(slot.retire_step(world, 16).is_err());
        assert!(!slot.retiring());
        assert_eq!(world.get::<Visibility>(group), Some(&Visibility::Inherited));
        assert_eq!(world.get::<ChildOf>(group).unwrap().parent(), new_owner);
        // 被接管的实体暂时停用仍应保有内嵌来源。
        world.entity_mut(group).insert(bevy::ecs::entity_disabling::Disabled);
        app.update();
        let world = app.world_mut();
        assert_eq!(world.get::<ChildOf>(group).unwrap().parent(), new_owner);
        assert_eq!(world.resource::<RetainedGroupAssets>().pending.len(), 1);
        let registry = world.resource::<EmbeddedAssetRegistry>();
        let retained = registry.remove_asset(&path).expect("外部持有时不能撤销来源");
        registry.insert_asset(path.clone(), &path, retained.value().to_vec());
        world.despawn(group);
        assert!(world.get_entity(new_owner).is_ok());
        app.update();
        let world = app.world_mut();
        assert!(world.resource::<RetainedGroupAssets>().pending.is_empty());
        assert!(world.resource::<EmbeddedAssetRegistry>().remove_asset(&path).is_none());
    }

    #[test]
    fn stolen_pair_keeps_both_groups_and_their_shared_asset() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default())).init_asset::<Gltf>()
            .init_resource::<AuthoringRetirement>().add_systems(Update, release_retained_assets);
        let world = app.world_mut();
        let node = world.spawn_empty().id();
        let group = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY,
            Visibility::Hidden, ChildOf(node))).id();
        let forced = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY,
            Visibility::Hidden, ChildOf(node))).id();
        world.entity_mut(group).insert(VisibilityPair { forced });
        let child = world.spawn((CandidatePrimitive { group: forced }, ChildOf(forced))).id();
        let asset = MeshCandidateAsset::register(world.resource::<EmbeddedAssetRegistry>(),
            world.resource::<AssetServer>(), b"paired candidate".to_vec());
        let path = asset.gltf().unwrap().path().unwrap().path().to_path_buf();
        let mut slot = CandidateSlot::<(), ()> { retiring: Some(CandidateLifecycle::from_visible_pair(
            (), asset, group, Some(forced), node, Visibility::Inherited, ())), ..default() };
        world.entity_mut(group).remove::<VisibilityPair>();

        assert!(slot.retire_step(world, 8).is_err());
        assert!(world.get_entity(child).is_ok());
        assert_eq!(world.resource::<RetainedGroupAssets>().pending.len(), 2);
        world.despawn(group);
        app.update();
        assert_eq!(app.world().resource::<RetainedGroupAssets>().pending.len(), 1);
        let registry = app.world().resource::<EmbeddedAssetRegistry>();
        let bytes = registry.remove_asset(&path).expect("另一组存活期间须保留资产");
        registry.insert_asset(path.clone(), &path, bytes.value().to_vec());
        app.world_mut().despawn(forced);
        app.update();
        assert!(app.world().resource::<EmbeddedAssetRegistry>().remove_asset(&path).is_none());
    }

    #[test]
    fn retained_assets_advance_past_live_groups_and_ignore_removed_markers() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Gltf>()
            .init_resource::<AuthoringRetirement>()
            .add_systems(Update, release_retained_assets);
        let world = app.world_mut();
        for _ in 0..super::super::BUDGET {
            let group = world.spawn_empty().id();
            retain_for_group(world, group, MeshCandidateAsset::test_asset());
        }
        let node = world.spawn_empty().id();
        let group = world.spawn(NodeSurfaceCandidate { node }).id();
        let asset = MeshCandidateAsset::register(world.resource::<EmbeddedAssetRegistry>(),
            world.resource::<AssetServer>(), b"still owned externally".to_vec());
        let path = asset.gltf().unwrap().path().unwrap().path().to_path_buf();
        retain_for_group(world, group, asset);
        // 冲突方可以移除候选标记，但实体仍在时来源必须继续存在。
        world.entity_mut(group).remove::<NodeSurfaceCandidate>();
        app.update();
        app.update();
        let world = app.world_mut();
        assert!(world.resource::<RetainedGroupAssets>().pending.iter().any(|(entity, _)| *entity == group));
        let registry = world.resource::<EmbeddedAssetRegistry>();
        let bytes = registry.remove_asset(&path).expect("存活的无标记组仍须保留来源");
        registry.insert_asset(path.clone(), &path, bytes.value().to_vec());
        world.despawn(group);
        // 队首长期存活也不能阻塞后续销毁组；按预算轮转即可回收。
        app.update();
        app.update();
        let world = app.world();
        assert!(!world.resource::<RetainedGroupAssets>().pending.iter().any(|(entity, _)| *entity == group));
        assert_eq!(world.resource::<RetainedGroupAssets>().pending.len(), super::super::BUDGET);
        assert!(world.resource::<EmbeddedAssetRegistry>().remove_asset(&path).is_none());
    }

    #[test]
    fn multiple_assets_for_one_group_are_released_with_the_same_budget() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Gltf>()
            .init_resource::<AuthoringRetirement>()
            .add_systems(Update, release_retained_assets);
        let world = app.world_mut();
        let group = world.spawn_empty().id();
        for _ in 0..super::super::BUDGET {
            retain_for_group(world, group, MeshCandidateAsset::test_asset());
        }
        let last = MeshCandidateAsset::register(world.resource::<EmbeddedAssetRegistry>(),
            world.resource::<AssetServer>(), b"last retained asset".to_vec());
        let path = last.gltf().unwrap().path().unwrap().path().to_path_buf();
        retain_for_group(world, group, last);
        world.despawn(group);
        app.update();
        let world = app.world();
        assert_eq!(world.resource::<RetainedGroupAssets>().pending.len(), 1);
        let registry = world.resource::<EmbeddedAssetRegistry>();
        let bytes = registry.remove_asset(&path).expect("未轮到的资产应继续持有");
        registry.insert_asset(path.clone(), &path, bytes.value().to_vec());
        app.update();
        let world = app.world();
        assert!(world.resource::<RetainedGroupAssets>().pending.is_empty());
        assert!(world.resource::<EmbeddedAssetRegistry>().remove_asset(&path).is_none());
    }

    #[test]
    fn candidate_from_shared_asset_shares_the_original_bounds() {
        let mut world = World::new();
        let node = world.spawn_empty().id();
        let bounds = Arc::new(vec![Aabb::from_min_max(Vec3::ZERO, Vec3::ONE)]);
        let candidate = CandidateLifecycle::from_asset(&mut world, 1, MeshCandidateAsset::test_asset(),
            node, bounds.clone(), ());
        let body = candidate.body.as_ref().unwrap();
        assert!(Arc::ptr_eq(&body.surface.bounds, &bounds));
        assert_eq!(world.get::<ChildOf>(body.surface.group).unwrap().parent(), node);
        assert_eq!(world.get::<Visibility>(body.surface.group), Some(&Visibility::Hidden));
    }

    #[test]
    fn retirement_is_bounded_and_preserves_foreign_children() {
        let mut world = World::new();
        let node = world.spawn_empty().id();
        let group = world.spawn((NodeSurfaceCandidate { node }, Visibility::Hidden, ChildOf(node))).id();
        let foreign = world.spawn(ChildOf(group)).id();
        for _ in 0..3 { world.spawn((CandidatePrimitive { group }, ChildOf(group))); }
        let mut cursor = None;
        assert!(!reclaim_group(&mut world, group, node, &mut cursor, 2).unwrap());
        assert!(reclaim_group(&mut world, group, node, &mut cursor, 2).is_err());
        assert!(world.get_entity(foreign).is_ok());
        assert!(world.get_entity(group).is_ok());
    }

    #[test]
    fn retirement_does_not_delete_a_reparented_group_or_an_owned_child_with_foreign_descendants() {
        let mut world = World::new();
        let node = world.spawn_empty().id();
        let other = world.spawn_empty().id();
        let group = world.spawn((NodeSurfaceCandidate { node }, Visibility::Hidden, ChildOf(node))).id();
        let child = world.spawn((CandidatePrimitive { group }, ChildOf(group))).id();
        let foreign = world.spawn(ChildOf(child)).id();
        let mut cursor = None;
        assert!(reclaim_group(&mut world, group, node, &mut cursor, 4).is_err());
        assert!(world.get_entity(foreign).is_ok());
        world.entity_mut(group).insert(ChildOf(other));
        assert!(reclaim_group(&mut world, group, node, &mut cursor, 4).is_err());
        assert_eq!(world.get::<ChildOf>(group).unwrap().parent(), other);
    }
}
