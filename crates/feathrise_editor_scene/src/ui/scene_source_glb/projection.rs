//! 场景来源适配共用图元管线；先在后台冻结源字节，再分帧认领实际实例。

use std::{collections::LinkedList, sync::Arc};

use bevy::{asset::{AssetId, io::embedded::EmbeddedAssetRegistry},
    ecs::change_detection::DetectChanges, prelude::*,
    render::renderer::RenderDevice, tasks::{AsyncComputeTaskPool, IoTaskPool, Task, futures::check_ready},
    transform::TransformSystems};
use feathrise_editor_animation_model::data::GlbExternalSnapshot;
use feathrise_editor_animation_model::media::ModelGestureStatus;
use feathrise_scene::{ScenePlacementGateEpoch, ScenePlacementGateTicket};

use crate::{
    authoring::{AuthoringRetirement, mesh_edit::{MeshEditState, SceneNativeEntry}, source_glbs},
    ui::{asset_preview::surface_projection::{NodeSurfaceGroup, NodeSurfaces, candidate_asset::{self, MeshCandidateAsset, PreparedMeshAsset},
        candidate_lifecycle::{CandidateLifecycle, CandidateProgress, CandidateSlot},
        mesh_asset_versions::{self, MeshAssetVersions}, mesh_equivalence::{MeshEquivalence, MeshVersions}},
        placement_water::PlacementInstanceIndex},
};
use super::instance_batch::{CapturedInstance, InstanceBatch};
use super::instance_scan::{HierarchyWatch, install_primitive_watch, observe_parent_insert, observe_parent_remove,
    with_owned_primitive_reparent};

const NODES_PER_FRAME: usize = 128;
const BYTES_PER_FRAME: usize = 256 * 1024;

/// 当前只记录实际来源校验结果；表面未完成交接时不能把它当作可编辑票据。
#[derive(Resource, Default)]
pub(crate) struct SceneProjection {
    job: Option<Job>,
    retiring: Option<Job>,
}

impl SceneProjection {
    /// 失败只属于原请求；切换实例或草稿后不得显示过期错误。
    pub(crate) fn error(&self, entry: &SceneNativeEntry) -> Option<&str> {
        let job = self.job.as_ref().filter(|job| same_entry(&job.entry, entry))?;
        match &job.phase { Phase::Failed(error) => Some(error), _ => None }
    }

    /// 仅返回同一手势的最终回执；未显示或身份过期时调用方继续等待。
    pub(crate) fn gesture_status(&self, entry: &SceneNativeEntry, ticket: u64) -> Option<ModelGestureStatus> {
        let job = self.job.as_ref().filter(|job| same_entry(&job.entry, entry))?;
        if let Some((identity, error)) = &job.candidate_failed
            && identity.ticket == ticket && same_entry(&identity.entry, entry) {
            return Some(ModelGestureStatus::Failed(error.clone()));
        }
        if job.candidate_unchanged.as_ref().is_some_and(|identity|
            identity.ticket == ticket && same_entry(&identity.entry, entry)) {
            return Some(ModelGestureStatus::Unchanged);
        }
        None
    }
}

struct Job {
    entry: SceneNativeEntry,
    root_revision: u64,
    source_revision: u64,
    outer_activity_revision: u64,
    gate_ticket: ScenePlacementGateTicket,
    phase: Phase,
    frozen: Option<FrozenSource>,
    asset: Option<MeshCandidateAsset>,
    watched: LinkedList<AssetId<Mesh>>,
    asset_barrier: Option<u64>,
    wrapping: Option<WrappedNode>,
    wrapped: LinkedList<WrappedNode>,
    visual_observers: Option<[Entity; 2]>,
    candidates: CandidateSlot<SceneCandidateIdentity, String>,
    candidate_failed: Option<(SceneCandidateIdentity, String)>,
    candidate_unchanged: Option<SceneCandidateIdentity>,
}

/// 手势票据绑定冻结的实例和草稿，来源画面通过校验前不能成为可见回执。
#[derive(Clone)]
struct SceneCandidateIdentity {
    entry: SceneNativeEntry,
    ticket: u64,
}

impl SceneCandidateIdentity {
    fn matches(&self, other: &Self) -> bool {
        self.ticket == other.ticket && same_entry(&self.entry, &other.entry)
    }
}

/// 实例仍显示磁盘基线；草稿供后续候选使用，不能拿草稿冒充实际原图元。
struct FrozenSource {
    baseline_bytes: Arc<Vec<u8>>,
    baseline_external: GlbExternalSnapshot,
    draft_bytes: Arc<Vec<u8>>,
    draft_external: GlbExternalSnapshot,
}

enum Phase {
    Freeze(Task<Result<FrozenSource, String>>),
    Prepare(Task<Result<PreparedMeshAsset, String>>),
    Scan(InstanceBatch),
    Compare(Comparison),
    Compared(LinkedList<ProvenNode>),
    Failed(String),
    Retiring,
}

struct Comparison {
    pending: LinkedList<CapturedInstance>,
    current: Option<ComparingNode>,
    complete: LinkedList<ProvenNode>,
}

struct ComparingNode {
    instance: CapturedInstance,
    next_primitive: usize,
    pending_mesh: Option<Handle<Mesh>>,
    proof: Option<(MeshEquivalence, MeshVersions, Handle<Mesh>)>,
    versions: LinkedList<(AssetId<Mesh>, AssetId<Mesh>, MeshVersions)>,
}

struct ProvenNode {
    instance: CapturedInstance,
    versions: LinkedList<(AssetId<Mesh>, AssetId<Mesh>, MeshVersions)>,
}

/// 直接复用独立 GLB 的原图元组；场景适配只保存实例来源与版本证明。
struct WrappedNode {
    proof: ProvenNode,
    surfaces: NodeSurfaces,
    wrapped: bool,
    checked: usize,
    checked_versions: LinkedList<(AssetId<Mesh>, AssetId<Mesh>, MeshVersions)>,
}

fn same_entry(a: &SceneNativeEntry, b: &SceneNativeEntry) -> bool {
    let same_node = match (&a.source.node, &b.source.node) {
        (Some(a), Some(b)) => a.scene == b.scene && a.index == b.index && a.path == b.path && a.mesh == b.mesh,
        (None, None) => true,
        _ => false,
    };
    a.object == b.object && a.source.path == b.source.path && a.source.world == b.source.world && same_node && a.hash == b.hash
        && a.root == b.root && a.node == b.node && a.entity == b.entity && a.world == b.world
        && a.edits.verify_current(&b.edits).is_ok()
}

/// 同源清单、外层场景或共享活动门任一换代，均撤销跨帧捕获的整批证明。
fn roots_current(world: &World, job: &Job) -> bool {
    world.get_resource::<PlacementInstanceIndex>().is_some_and(|index|
        index.root_revision(job.entry.root) == Some(job.root_revision)
            && index.source_revision(&job.entry.object.scene_id, &job.entry.source.path) == Some(job.source_revision)
            && index.outer_activity_revision() == job.outer_activity_revision)
        && world.get_resource::<ScenePlacementGateEpoch>()
            .is_some_and(|epoch| epoch.ticket() == job.gate_ticket)
}

fn desired(world: &World) -> Option<SceneNativeEntry> {
    let state = world.get_resource::<MeshEditState>()?;
    state.pending_scene_entry().cloned().or_else(|| state.native_scene_base())
}

/// 资产事件必须已经收口，且最早核验后的所有已登记图元都没有再发生变化。
fn asset_proof_current(world: &World, job: &Job) -> Result<bool, String> {
    let Some(expected) = job.asset_barrier else { return Ok(true); };
    let Some(meshes) = world.get_resource_ref::<Assets<Mesh>>() else { return Ok(false); };
    let versions = world.resource::<MeshAssetVersions>();
    if !versions.caught_up(meshes.last_changed()) { return Ok(false); }
    if versions.barrier() != expected { return Err("已核验的场景网格在准备期间发生变化".into()); }
    Ok(true)
}

fn freeze(entry: &SceneNativeEntry) -> Task<Result<FrozenSource, String>> {
    let (edits, path, expected) = (entry.edits.clone(), entry.source.path.clone(), entry.hash.clone());
    IoTaskPool::get().spawn(async move {
        let root = feathrise_editor_core::workspace_asset_root();
        let (baseline_bytes, baseline_hash, baseline_external) =
            source_glbs::freeze_baseline_async(&root, &edits, &path).await?;
        // 无草稿时两者是同一完整版本，复用已冻结字节及外链，避免重复读盘。
        let (draft_bytes, hash, draft_external) = if edits.version(&path).is_some() {
            source_glbs::freeze_source_async(&root, &edits, &path).await?
        } else {
            (baseline_bytes.clone(), baseline_hash, baseline_external.clone())
        };
        if hash != expected { return Err("场景源 GLB 在准备画面时已变化".into()); }
        Ok(FrozenSource { baseline_bytes, baseline_external, draft_bytes, draft_external })
    })
}

pub(super) fn install(app: &mut App) {
    app.init_resource::<SceneProjection>()
        .init_resource::<HierarchyWatch>()
        .add_observer(observe_parent_insert)
        .add_observer(observe_parent_remove)
        // 候选组在变换传播前建立；场景身份和显示票据仍由后续交接核验。
        .add_systems(Update, candidate_step.after(crate::authoring::mesh_edit::MeshEditInput)
            .in_set(crate::SceneEditorSystemSet::Tasks))
        // 分组会改 ChildOf；必须在变换传播前完成本帧的部分操作。
        .add_systems(PostUpdate, wrap_step.before(TransformSystems::Propagate))
        // 比较在资产事件及姿态传播后进行；画面分组在下一帧传播前再次核对版本。
        // 不约束可见性传播：UI 布局和资产事件收口之间已有反向依赖。
        .add_systems(PostUpdate, advance.after(mesh_asset_versions::collect)
            .after(TransformSystems::Propagate));
}

fn stop_primitive_watch(world: &mut World, job: &mut Job) {
    if let Some(observers) = job.visual_observers.take() {
        for entity in observers { world.despawn(entity); }
    }
}

/// 场景只提供手势身份和来源摘要；后台任务、图元组及退休均由公共生命周期管理。
fn candidate_step(world: &mut World) {
    let requested = world.get_resource::<MeshEditState>().and_then(MeshEditState::native_scene_surface_candidate)
        .map(|candidate| {
            let identity = SceneCandidateIdentity { entry: candidate.entry(), ticket: candidate.ticket };
            (identity, candidate)
        });
    world.resource_scope(|world, mut projection: Mut<SceneProjection>| {
        let Some(job) = projection.job.as_mut() else { return; };
        let current = requested.as_ref().filter(|(identity, _)| same_entry(&job.entry, &identity.entry));
        let stale = job.candidates.loading().is_some_and(|candidate|
            current.is_none_or(|(identity, _)| !candidate.identity().matches(identity)));
        if stale && !job.candidates.retire_loading() { return; }
        if job.candidates.retiring() && !retire_candidate_step(world, job) { return; }
        if current.is_none() || matches!(job.phase, Phase::Failed(_)) {
            if !retire_candidates(world, job) { return; }
        }
        let Some((identity, input)) = current else { return; };
        if matches!(job.phase, Phase::Failed(_)) { return; }
        if job.candidate_failed.as_ref().is_some_and(|(failed, _)| failed.matches(identity))
            || job.candidate_unchanged.as_ref().is_some_and(|unchanged| unchanged.matches(identity)) { return; }
        if let Some(old) = job.candidate_failed.take() { world.resource_mut::<AuthoringRetirement>().push(old); }
        if let Some(old) = job.candidate_unchanged.take() { world.resource_mut::<AuthoringRetirement>().push(old); }
        // 手势只预览所选实例；其他图元和蒙皮仍须先完成跨帧失效屏障。
        if !matches!(&job.phase, Phase::Compared(pending) if pending.is_empty())
            || job.wrapping.is_some() || job.wrapped.is_empty()
            || world.resource::<HierarchyWatch>().invalidated()
            || !roots_current(world, job)
            || !matches!(asset_proof_current(world, job), Ok(true))
        { return; }
        let wrapped = job.wrapped.front().expect("已核对所选实例");
        let node = &wrapped.proof.instance.node;
        if node.entity != job.entry.entity { return; }
        let Some(primitive) = node.primitives.get(&0).filter(|_| node.source_primitive_count == 1) else { return; };
        if !wrapped.proof.instance.root.matches(world, &job.entry.source.path)
            || !node.matches_pose(world, job.entry.node) || !primitive.matches_wrapped(world, wrapped.surfaces.group)
        { return; }
        if job.candidates.loading().is_none() {
            if job.candidates.visible().is_some_and(|candidate| candidate.identity().matches(identity)) { return; }
            let input = input.clone();
            let root = feathrise_editor_core::workspace_asset_root();
            let identity = identity.clone();
            job.candidates.start_with(|| {
                let task = IoTaskPool::get().spawn(async move {
                    let Some(encoded) = input.encode(&root).await? else { return Ok(None); };
                    AsyncComputeTaskPool::get().spawn(async move {
                        let bytes = Arc::try_unwrap(encoded.bytes).unwrap_or_else(|bytes| bytes.as_ref().clone());
                        candidate_asset::prepare(bytes, input.node, false)
                            .map(|prepared| Some((prepared, encoded.content_hash)))
                    }).await
                });
                CandidateLifecycle::new(identity, task)
            });
        }
        let result = job.candidates.loading_mut().unwrap().advance(world, &wrapped.surfaces,
            job.entry.node, job.entry.entity, NODES_PER_FRAME);
        match result {
            Ok(CandidateProgress::Pending | CandidateProgress::Ready) => {}
            Ok(CandidateProgress::Unchanged) => {
                // 无变化也要先回到已确认画面，不能让上一手势的可见候选冒充草稿。
                if job.candidates.visible().is_some() {
                    if !owns_direct_surface(world, node.entity, wrapped.surfaces.group, primitive.entity)
                        || job.candidates.restore(world, wrapped.surfaces.group).is_err() { return; }
                    if !job.candidates.retire_visible() { return; }
                }
                job.candidate_unchanged = Some(identity.clone());
                if !job.candidates.retiring() { job.candidates.retire_loading(); }
            }
            Err(error) => {
                job.candidate_failed = Some((identity.clone(), error.clone()));
                job.candidates.retire_loading();
                if let Some(mut editor) = world.get_resource_mut::<crate::resources::SceneEditorState>() {
                    editor.status = format!("场景 GLB 候选未就绪：{error}");
                }
            }
        }
        // 这里仅准备候选。尚未核对可见票据和正式回执，绝不切换原画面或开放编辑。
    });
}

/// 过期手势先等待后台任务结束并回收自己的组，再允许恢复原始实例。
fn retire_candidate_step(world: &mut World, job: &mut Job) -> bool {
    let result = job.candidates.retire_step(world, NODES_PER_FRAME);
    if matches!(result, Ok(false)) { return false; }
    if let Err(error) = result {
        if let Some(mut editor) = world.get_resource_mut::<crate::resources::SceneEditorState>() {
            editor.status = format!("场景 GLB 候选回收已停止：{error}");
        }
        return false; // 冲突组已托管，本帧先停止其余退出步骤。
    }
    true
}

fn retire_candidates(world: &mut World, job: &mut Job) -> bool {
    if !retire_candidate_step(world, job) { return false; }
    if job.candidates.loading().is_some() {
        job.candidates.retire_loading();
        return false;
    }
    if job.candidates.visible().is_some() {
        let Some(wrapped) = job.wrapped.front() else { return false; };
        let Some(primitive) = wrapped.proof.instance.node.primitives.get(&0) else { return false; };
        let node = wrapped.proof.instance.node.entity;
        if !owns_direct_surface(world, node, wrapped.surfaces.group, primitive.entity) { return false; }
        if job.candidates.restore(world, wrapped.surfaces.group).is_err() { return false; }
        job.candidates.retire_visible();
        return false;
    }
    true
}

/// 恢复时只允许移动本投影放入原组的唯一直接图元，其他实体归外部所有。
fn owns_direct_surface(world: &World, node: Entity, group: Entity, primitive: Entity) -> bool {
    let parent = world.get::<ChildOf>(primitive).map(ChildOf::parent);
    let children = world.get::<Children>(group);
    let owned_child = match (parent, children) {
        (Some(parent), Some(children)) if parent == group => children.len() == 1 && children[0] == primitive,
        (Some(parent), children) if parent == node => children.is_none_or(|children| children.is_empty()),
        _ => false,
    };
    owned_child && world.get::<NodeSurfaceGroup>(group).is_some_and(|marker| marker.node == node)
        && world.get::<ChildOf>(group).map(ChildOf::parent) == Some(node)
}

/// 取消时逐帧释放登记；候选字节、后台任务和大表始终交后台析构。
fn retire(world: &mut World, mut job: Job) -> Option<Job> {
    if !retire_candidates(world, &mut job) { return Some(job); }
    stop_primitive_watch(world, &mut job);
    if job.wrapping.is_some() || !job.wrapped.is_empty() { return Some(job); }
    match &mut job.phase {
        Phase::Freeze(task) => {
            let Some(result) = check_ready(task) else { return Some(job); };
            world.resource_mut::<AuthoringRetirement>().push(result);
        }
        Phase::Prepare(task) => {
            let Some(result) = check_ready(task) else { return Some(job); };
            world.resource_mut::<AuthoringRetirement>().push(result);
        }
        _ => {}
    }
    let phase = std::mem::replace(&mut job.phase, Phase::Retiring);
    world.resource_mut::<AuthoringRetirement>().push(phase);
    for _ in 0..NODES_PER_FRAME {
        let Some(handle) = job.watched.pop_front() else { break; };
        world.resource_mut::<MeshAssetVersions>().unwatch(handle);
    }
    if !job.watched.is_empty() { return Some(job); }
    if let Some(asset) = job.asset.take() {
        let retired = asset.retire(world.resource::<EmbeddedAssetRegistry>());
        world.resource_mut::<AuthoringRetirement>().push(retired);
    }
    let watch = world.resource_mut::<HierarchyWatch>().retire();
    world.resource_mut::<AuthoringRetirement>().push(watch);
    world.resource_mut::<AuthoringRetirement>().push(job);
    None
}

/// 取消和失败都先在传播前恢复原图元，再释放候选，外部接管的实体不强行覆盖。
fn restore_one(world: &mut World, job: &mut Job) {
    let current = job.wrapping.is_some();
    let surface = if current { job.wrapping.as_mut() } else { job.wrapped.back_mut() };
    let Some(surface) = surface else { return; };
    let direct = surface.proof.instance.node.direct_primitive();
    let owned = if let Some((primitive, _)) = direct {
        let node = surface.proof.instance.node.entity;
        let group = surface.surfaces.group;
        owns_direct_surface(world, node, group, primitive)
    } else { true };
    let restored = if owned { Ok(surface.surfaces.unwrap_step_with(world, |world, child, parent| {
        with_owned_primitive_reparent(world, child, true, |world| {
            world.entity_mut(child).insert(ChildOf(parent));
            Ok(())
        })
    })) } else { Err("表面或图元已被其他操作接管".to_owned()) };
    if matches!(restored, Ok(false)) { return; }
    let valid = restored.is_ok() && surface.surfaces.restore_valid();
    let old = if current { job.wrapping.take() } else { job.wrapped.pop_back() };
    world.resource_mut::<AuthoringRetirement>().push(old);
    if !valid && let Some(mut editor) = world.get_resource_mut::<crate::resources::SceneEditorState>() {
        editor.status = "场景实例层级在退出网格准备时变化，已保留原实体".into();
    }
}

/// 显示仍是原图元，只把它们接入共用的恒等表面组；尚未认领编辑票据。
fn wrap_step(world: &mut World) {
    world.resource_scope(|world, mut projection: Mut<SceneProjection>| {
        if let Some(job) = projection.retiring.as_mut() {
            if job.candidates.loading().is_none() && job.candidates.visible().is_none()
                && !job.candidates.retiring() { restore_one(world, job); }
            return;
        }
        let Some(job) = projection.job.as_mut() else { return; };
        if matches!(job.phase, Phase::Failed(_)) {
            if job.candidates.loading().is_some() || job.candidates.visible().is_some()
                || job.candidates.retiring() { return; }
            stop_primitive_watch(world, job);
            restore_one(world, job);
            return;
        }
        if world.resource::<HierarchyWatch>().invalidated() { return; }
        let current = desired(world).as_ref().is_some_and(|entry| same_entry(&job.entry, entry))
            && roots_current(world, job);
        if !current { return; } // 后一阶段撤销旧任务，并在下一帧传播前恢复组。
        let result = match asset_proof_current(world, job) {
            Ok(true) => wrap_one(world, job),
            Ok(false) => return,
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            if let Some(mut editor) = world.get_resource_mut::<crate::resources::SceneEditorState>() {
                editor.status = format!("场景 GLB 画面校验未完成：{error}");
            }
            let old = std::mem::replace(&mut job.phase, Phase::Failed(error));
            world.resource_mut::<AuthoringRetirement>().push(old);
        }
    });
}

fn wrap_one(world: &mut World, job: &mut Job) -> Result<(), String> {
    if job.wrapping.is_none() {
        let Phase::Compared(pending) = &mut job.phase else { return Ok(()); };
        let Some(proof) = pending.pop_front() else { return Ok(()); };
        if !proof.instance.root.matches(world, &job.entry.source.path)
            || !proof.instance.node.matches(world, job.entry.node)
        {
            world.resource_mut::<AuthoringRetirement>().push(proof);
            return Err("场景实例在接入公共表面前发生变化".into());
        }
        let node = &proof.instance.node;
        let surfaces = if let Some((primitive, index)) = node.direct_primitive() {
            NodeSurfaces::begin_direct(world, node.entity, primitive, index)
        } else {
            NodeSurfaces::begin(world, node.entity)
        };
        let Some(surfaces) = surfaces else {
            world.resource_mut::<AuthoringRetirement>().push(proof);
            return Err("源节点已失效，无法准备公共表面".into());
        };
        job.wrapping = Some(WrappedNode { proof, surfaces, wrapped: false, checked: 0,
            checked_versions: LinkedList::new() });
    }
    let current = job.wrapping.as_mut().expect("已建立当前表面");
    let node = &current.proof.instance.node;
    if !current.proof.instance.root.matches(world, &job.entry.source.path) || !node.matches_pose(world, job.entry.node) {
        return Err("场景实例在准备公共表面时换代".into());
    }
    let group = current.surfaces.group;
    if world.get::<NodeSurfaceGroup>(group).is_none_or(|marker| marker.node != node.entity)
        || world.get::<ChildOf>(group).map(ChildOf::parent) != Some(node.entity)
        || world.get::<Transform>(group) != Some(&Transform::IDENTITY)
        || world.get::<Visibility>(group) != Some(&Visibility::Inherited)
    { return Err("公共表面的归属或姿态已变化".into()); }
    if !current.wrapped {
        let wrapped = current.surfaces.wrap_step_with(world, |world, child, wrap| {
            with_owned_primitive_reparent(world, child, false, wrap)
        })?;
        if !wrapped { return Ok(()); }
        if current.surfaces.requires_unskinned || current.surfaces.originals.len() != node.primitives.len() {
            return Err("原图元与可认领的静态来源不一致".into());
        }
        current.wrapped = true;
    }
    let Some(tick) = world.get_resource_ref::<Assets<Mesh>>().map(|meshes| meshes.last_changed()) else { return Ok(()); };
    if !world.resource::<MeshAssetVersions>().caught_up(tick) { return Ok(()); }
    for _ in 0..NODES_PER_FRAME {
        let Some((original, source, expected)) = current.proof.versions.pop_front() else {
            let mut done = job.wrapping.take().expect("当前表面仍在准备中");
            done.proof.versions = std::mem::take(&mut done.checked_versions);
            // 所选实例始终在表首，手势逐帧读取时无需扫描全部同源实例。
            if done.proof.instance.node.entity == job.entry.entity { job.wrapped.push_front(done); }
            else { job.wrapped.push_back(done); }
            return Ok(());
        };
        let (&index, primitive) = node.primitives.range(current.checked..).next().ok_or("原图元索引不完整")?;
        if current.surfaces.originals.get(&index) != Some(&primitive.entity)
            || !primitive.matches_wrapped(world, group) || primitive.mesh.id() != original
            || world.resource::<MeshAssetVersions>().pair(original, source) != Some(expected)
        { return Err("公共表面中的图元或来源版本已变化".into()); }
        current.checked_versions.push_back((original, source, expected));
        current.checked = index + 1;
    }
    Ok(())
}

fn advance(world: &mut World) {
    world.resource_scope(|world, mut projection: Mut<SceneProjection>| {
        if let Some(job) = projection.retiring.take() {
            projection.retiring = retire(world, job);
            if projection.retiring.is_some() { return; }
        }
        let wanted = desired(world);
        let stale = projection.job.as_ref().is_some_and(|job| {
            wanted.as_ref().is_none_or(|entry| !same_entry(&job.entry, entry)) || !roots_current(world, job)
        });
        if stale {
            projection.retiring = projection.job.take();
            return;
        }
        if projection.job.is_none() {
            let (Some(entry), Some(index)) = (wanted, world.get_resource::<PlacementInstanceIndex>()) else { return; };
            let Some(root_revision) = index.root_revision(entry.root) else { return; };
            let Some(source_revision) = index.source_revision(&entry.object.scene_id, &entry.source.path) else { return; };
            let outer_activity_revision = index.outer_activity_revision();
            let Some(gate_ticket) = world.get_resource::<ScenePlacementGateEpoch>().map(ScenePlacementGateEpoch::ticket) else { return; };
            let visual_observers = Some(install_primitive_watch(world));
            projection.job = Some(Job { phase: Phase::Freeze(freeze(&entry)), entry, root_revision, source_revision,
                outer_activity_revision, gate_ticket,
                frozen: None, asset: None, watched: LinkedList::new(), asset_barrier: None,
                wrapping: None, wrapped: LinkedList::new(), visual_observers,
                candidates: CandidateSlot::default(), candidate_failed: None, candidate_unchanged: None });
        }
        let Some(job) = projection.job.as_mut() else { return; };
        if world.resource::<HierarchyWatch>().invalidated() && !matches!(job.phase, Phase::Failed(_)) {
            let error = "场景实例祖先在准备期间换绑".to_owned();
            if let Some(mut editor) = world.get_resource_mut::<crate::resources::SceneEditorState>() {
                editor.status = format!("场景 GLB 画面校验未完成：{error}");
            }
            let old = std::mem::replace(&mut job.phase, Phase::Failed(error));
            world.resource_mut::<AuthoringRetirement>().push(old);
        }
        if let Err(error) = step(world, job) {
            if let Some(mut editor) = world.get_resource_mut::<crate::resources::SceneEditorState>() {
                editor.status = format!("场景 GLB 画面校验未完成：{error}");
            }
            let old = std::mem::replace(&mut job.phase, Phase::Failed(error));
            world.resource_mut::<AuthoringRetirement>().push(old);
        }
    });
}

fn step(world: &mut World, job: &mut Job) -> Result<(), String> {
    if !asset_proof_current(world, job)? { return Ok(()); }
    match &mut job.phase {
        Phase::Freeze(task) => {
            let Some(frozen) = check_ready(task) else { return Ok(()); };
            let frozen = frozen?;
            let bytes = frozen.baseline_bytes.clone();
            let external = frozen.baseline_external.clone();
            job.frozen = Some(frozen);
            let node = job.entry.node;
            // 只在计算池解析和构造候选；沿用 IO 阶段冻结的字节，不重新读取外链。
            job.phase = Phase::Prepare(AsyncComputeTaskPool::get().spawn(async move {
                candidate_asset::prepare(external.preview_bytes(&bytes)?, node, false)
            }));
        }
        Phase::Prepare(task) => {
            let Some(prepared) = check_ready(task) else { return Ok(()); };
            let prepared = prepared?;
            let count = prepared.bounds.len();
            if count == 0 { return Err("所选源节点没有可编辑图元".into()); }
            let asset = MeshCandidateAsset::register(world.resource::<EmbeddedAssetRegistry>(),
                world.resource::<AssetServer>(), prepared.bytes);
            job.asset = Some(asset);
            let index = world.resource::<PlacementInstanceIndex>();
            job.phase = Phase::Scan(InstanceBatch::new(world, index, &job.entry, count)?);
            world.resource_mut::<AuthoringRetirement>().push(prepared.bounds);
        }
        Phase::Scan(scan) => {
            if let Some(nodes) = scan.advance(world, NODES_PER_FRAME)? {
                job.phase = Phase::Compare(Comparison { pending: nodes, current: None, complete: LinkedList::new() });
            }
        }
        Phase::Compare(comparison) => {
            if comparison.current.is_none() {
                let Some(instance) = comparison.pending.pop_front() else {
                    job.phase = Phase::Compared(std::mem::take(&mut comparison.complete));
                    return Ok(());
                };
                comparison.current = Some(ComparingNode { instance, next_primitive: 0, pending_mesh: None,
                    proof: None, versions: LinkedList::new() });
            }
            let current = comparison.current.as_mut().unwrap();
            if !current.instance.root.matches(world, &job.entry.source.path) {
                return Err("场景实例在比较期间换代".into());
            }
            if !current.instance.node.matches(world, job.entry.node) {
                return Err("场景源节点的姿态或层级在比较期间变化".into());
            }
            let Some((&index, primitive)) = current.instance.node.primitives.range(current.next_primitive..).next() else {
                let done = comparison.current.take().unwrap();
                comparison.complete.push_back(ProvenNode { instance: done.instance, versions: done.versions });
                return Ok(());
            };
            if !primitive.matches(world, current.instance.node.entity) {
                return Err("场景图元、材质或姿态在比较期间变化".into());
            }
            let Some(tick) = world.get_resource_ref::<Assets<Mesh>>().map(|meshes| meshes.last_changed()) else { return Ok(()); };
            if !world.resource::<MeshAssetVersions>().caught_up(tick) { return Ok(()); }
            let candidate = job.asset.as_ref().ok_or("场景网格候选已失效")?;
            let Some((count, mesh)) = candidate.primitive(world, job.entry.node, index)? else { return Ok(()); };
            if count != current.instance.node.source_primitive_count { return Err("候选图元数量已变化".into()); }
            if current.proof.is_none() {
                let original = primitive.mesh.id();
                let source = mesh.id();
                if current.pending_mesh.is_none() {
                    let mut versions = world.resource_mut::<MeshAssetVersions>();
                    versions.watch(original); versions.watch(source);
                    job.watched.push_back(original); job.watched.push_back(source);
                    current.pending_mesh = Some(mesh.clone());
                } else if current.pending_mesh.as_ref().is_none_or(|previous| previous.id() != source) {
                    return Err("候选网格在准备期间发生变化".into());
                }
                let Some(versions) = world.resource::<MeshAssetVersions>().pair(original, source) else { return Ok(()); };
                // 第一项开始后整组共享一个屏障；已完成项随后变化也必须撤销整批。
                if job.asset_barrier.is_some_and(|expected| expected != versions.barrier) {
                    return Err("已核验的场景网格在准备期间发生变化".into());
                }
                job.asset_barrier = Some(versions.barrier);
                let Some(max_attributes) = world.get_resource::<RenderDevice>().map(|device| device.limits().max_vertex_attributes as usize)
                    else { return Ok(()); };
                let meshes = world.resource::<Assets<Mesh>>();
                let (Some(a), Some(b)) = (meshes.get(original), meshes.get(source)) else { return Ok(()); };
                current.proof = Some((MeshEquivalence::begin(a, b, versions, max_attributes)?, versions, mesh));
            }
            let (proof, expected, source) = current.proof.as_mut().unwrap();
            let Some(versions) = world.resource::<MeshAssetVersions>().pair(primitive.mesh.id(), source.id()) else { return Ok(()); };
            if versions != *expected { return Err("场景图元在版本核验中发生变化".into()); }
            let meshes = world.resource::<Assets<Mesh>>();
            let (Some(a), Some(b)) = (meshes.get(&primitive.mesh), meshes.get(&*source)) else { return Ok(()); };
            if proof.advance(a, b, versions, BYTES_PER_FRAME)? {
                current.versions.push_back((primitive.mesh.id(), source.id(), versions));
                current.proof = None;
                current.pending_mesh = None;
                current.next_primitive = index + 1;
            }
        }
        Phase::Compared(_) | Phase::Failed(_) | Phase::Retiring => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gesture_receipt_requires_the_exact_source_and_ticket() {
        use crate::{authoring::source_glbs::{SourceGlbEdits, SourceGlbTarget},
            ui::scene_context_menu::{SceneObjectKey, SceneObjectTarget}};
        let entity = Entity::from_raw_u32(1).unwrap();
        let entry = SceneNativeEntry {
            object: SceneObjectTarget { scene_id: feathrise_scene_content::SceneId::parse("MAP-gesture").unwrap(),
                revision: 1, key: SceneObjectKey::Placement { index: 0, id: "a".into(), mesh: None },
                name: "对象".into(), hidden: false, locked: false, copyable: false },
            source: SourceGlbTarget { path: "gltf/a.glb".into(), node: None, world: Mat4::IDENTITY },
            edits: SourceGlbEdits::default(), hash: "version-a".into(), root: entity, node: 0,
            entity, world: Mat4::IDENTITY,
        };
        let identity = SceneCandidateIdentity { entry: entry.clone(), ticket: 7 };
        let job = Job { entry: entry.clone(), root_revision: 1, source_revision: 1,
            outer_activity_revision: 0, gate_ticket: ScenePlacementGateEpoch::default().ticket(),
            phase: Phase::Compared(LinkedList::new()), frozen: None, asset: None, watched: LinkedList::new(),
            asset_barrier: None, wrapping: None, wrapped: LinkedList::new(), visual_observers: None,
            candidates: CandidateSlot::default(), candidate_failed: None, candidate_unchanged: Some(identity.clone()) };
        let mut projection = SceneProjection { job: Some(job), retiring: None };
        assert!(matches!(projection.gesture_status(&entry, 7), Some(ModelGestureStatus::Unchanged)));
        assert!(projection.gesture_status(&entry, 8).is_none());
        let mut stale = entry.clone();
        stale.hash = "version-b".into();
        assert!(projection.gesture_status(&stale, 7).is_none());
        stale = entry.clone();
        stale.entity = Entity::from_raw_u32(2).unwrap();
        assert!(projection.gesture_status(&stale, 7).is_none());

        let job = projection.job.as_mut().unwrap();
        job.candidate_unchanged = None;
        job.candidate_failed = Some((identity, "候选失效".into()));
        assert!(matches!(projection.gesture_status(&entry, 7), Some(ModelGestureStatus::Failed(error)) if error == "候选失效"));
        assert!(projection.gesture_status(&stale, 7).is_none());
    }

    #[test]
    fn restore_only_moves_the_owned_direct_primitive() {
        let mut world = World::new();
        let node = world.spawn_empty().id();
        let other = world.spawn_empty().id();
        let group = world.spawn((NodeSurfaceGroup { node }, ChildOf(node))).id();
        let primitive = world.spawn(ChildOf(group)).id();
        assert!(owns_direct_surface(&world, node, group, primitive));

        let foreign = world.spawn(ChildOf(group)).id();
        assert!(!owns_direct_surface(&world, node, group, primitive), "不能移动外部放入的子实体");
        world.entity_mut(foreign).insert(ChildOf(other));
        world.entity_mut(primitive).insert(ChildOf(other));
        assert!(!owns_direct_surface(&world, node, group, primitive), "不能夺回已换父的图元");
        world.entity_mut(primitive).insert(ChildOf(node));
        assert!(owns_direct_surface(&world, node, group, primitive), "未包装或已恢复的图元仍可移除空组");
        world.entity_mut(group).insert(ChildOf(other));
        assert!(!owns_direct_surface(&world, node, group, primitive), "组已换父时不能修改它");
    }
}
