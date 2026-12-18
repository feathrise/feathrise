//! 场景来源适配共用图元管线；先在后台冻结源字节，再分帧认领实际实例。

use std::{collections::{BTreeMap, BTreeSet, HashSet, LinkedList}, ops::Bound::{Excluded, Unbounded},
    sync::{Arc, atomic::{AtomicBool, Ordering}}};

use bevy::{asset::{AssetId, io::embedded::EmbeddedAssetRegistry}, camera::{primitives::Aabb, visibility::VisibilitySystems},
    ecs::change_detection::DetectChanges, prelude::*,
    render::renderer::RenderDevice, tasks::{AsyncComputeTaskPool, IoTaskPool, Task, futures::check_ready},
    transform::TransformSystems};
use feathrise_editor_animation_model::data::GlbExternalSnapshot;
use feathrise_editor_animation_model::media::ModelGestureStatus;
use feathrise_scene::{ScenePlacementGateEpoch, ScenePlacementGateTicket};

use crate::{
    authoring::{AuthoringRetirement, mesh_edit::{MeshEditState, SceneNativeEntry}, source_glbs::{self, PreparedSceneMeshEdit, SourceGlbGeometryProjection}},
    ui::{asset_preview::surface_projection::{GeometrySwap, NodeSurfaceCandidate, NodeSurfaceGroup, NodeSurfaces, group_watch,
        paired_group_owned, paired_visibility_matches,
        candidate_asset::{self, MeshCandidateAsset, PreparedMeshAsset},
        candidate_lifecycle::{CandidateLifecycle, CandidateProgress, CandidateSlot},
        mesh_asset_versions::{self, MeshAssetVersions, MeshGroupVersion, MeshWatchGroup}, mesh_equivalence::{MeshEquivalence, MeshVersions}},
        placement_water::PlacementInstanceIndex},
};
use super::instance_batch::{CapturedInstance, InstanceBatch};
use super::instance_scan::{HierarchyWatch, InstanceNodeScan, WeightHierarchyTicket, install_primitive_watch, observe_parent_insert, observe_parent_remove, observe_weight_parent_discard,
    with_owned_primitive_reparent, with_owned_primitive_write};

const NODES_PER_FRAME: usize = 128;
const BYTES_PER_FRAME: usize = 256 * 1024;

/// 当前只记录实际来源校验结果；表面未完成交接时不能把它当作可编辑票据。
#[derive(Resource, Default)]
pub(crate) struct SceneProjection {
    job: Option<Job>,
    retiring: Option<Job>,
    // 已核实的画面因资产事件换代时，跨回收和重建保留同一目标的输入，不能作为显示凭据。
    rechecking: Option<SceneNativeEntry>,
    background_job: Option<Job>,
    background_retiring: Option<Job>,
}

/// 已交回原实体的节点按生命周期登记；历史换代只分帧检查这些实际编辑过的节点。
#[derive(Resource, Default)]
struct DisplayedIndex {
    nodes: BTreeSet<Entity>,
    retiring_sources: LinkedList<SourceMesh>,
    cursor: Option<Entity>,
    scan: bool,
    scene: Option<feathrise_scene_content::SceneId>,
    edits: Option<source_glbs::SourceGlbEdits>,
    saved: u64,
    mesh_revision: u64,
    mesh_rescan: bool,
    groups: BTreeMap<(String, usize), BroadcastGroup>,
    group_cursor: Option<(String, usize)>,
    discovery: Option<BroadcastScan>,
    recovery_scene: Option<feathrise_scene_content::SceneId>,
    recovery_edits: Option<source_glbs::SourceGlbEdits>,
    recovery_cursor: Option<(String, usize)>,
    recovery_scan: bool,
    recovery_redo: bool,
}

/// 同源节点共用一条发现任务；实例根换代或作者版本变化会重启该路径的有界遍历。
struct BroadcastGroup {
    entry: SceneNativeEntry,
    hash: String,
    primitives: usize,
    owners: HashSet<Entity>,
    revision: Option<u64>,
    cursor: usize,
    complete: bool,
}

struct BroadcastScan {
    key: (String, usize),
    root: Entity,
    root_revision: u64,
    scanner: InstanceNodeScan,
}

/// 前台和后台共用一组生命周期观察器，最后一个槽释放后才卸载。
#[derive(Resource, Default)]
struct PrimitiveWatchOwners {
    users: usize,
    observers: Option<[Entity; 4]>,
}

impl SceneProjection {
    /// 专项超时只读取当前任务与票据，不推进后台或伪造验收结果。
    #[cfg(feature = "validation")]
    pub(crate) fn validation_status(&self, world: &World) -> String {
        fn job(value: Option<&Job>) -> String {
            let Some(job) = value else { return "无".into(); };
            let phase = match &job.phase {
                Phase::Prepare(_) => "冻结来源并准备候选资产".to_owned(),
                Phase::CheckSource => "核对原始来源".to_owned(),
                Phase::PrepareSource(_) => "准备原始来源基线".to_owned(),
                Phase::CompareSource => "重新比较原始来源".to_owned(),
                Phase::Scan(scan) => format!("扫描实例，{}，草稿进度 {:?}", scan.validation_status(),
                    job.draft.as_ref().map(|draft| (draft.checked, draft.bounds.len()))),
                Phase::RetryComparison => format!("撤销旧比较，待重验图元 {:?}，待释放监听 {}", job.primitive_count, job.watched.len()),
                Phase::Compare(comparison) => format!("比较网格，待实例 {}，已完成 {}，当前图元 {:?}，句柄就绪 {}，正在比较 {}，已证明 {}",
                    comparison.pending.len(), comparison.complete.len(),
                    comparison.current.as_ref().map(|current| current.next_primitive),
                    comparison.current.as_ref().is_some_and(|current| current.pending_mesh.is_some()),
                    comparison.current.as_ref().is_some_and(|current| current.proof.is_some()),
                    comparison.current.as_ref().map_or(0, |current| current.versions.len())),
                Phase::Compared(pending) => format!("已比较，待包装 {}", pending.len()),
                Phase::Failed(error) => format!("失败：{error}"),
                Phase::Retiring => "回收中".to_owned(),
            };
            format!("{phase}，节点 {}，根 {:?}，比较来源屏障 {:?}，基础凭据 {}，等待资产 {}，已呈现 {}，包装 {}，正在包装 {}，候选加载 {}，候选可见 {}",
                job.entry.node, job.entry.root, job.asset_barrier, job.base_proof, job.base_waiting, job.presented.is_some(), job.wrapped.len(), job.wrapping.is_some(),
                job.candidates.loading().is_some(), job.candidates.visible().is_some())
        }
        let assets_tick = world.get_resource_ref::<Assets<Mesh>>().map(|assets| assets.last_changed());
        let versions = world.get_resource::<MeshAssetVersions>()
            .map_or_else(|| "无网格版本".into(), |versions| versions.validation_status(assets_tick));
        let events = world.get_resource::<Messages<bevy::asset::AssetEvent<Mesh>>>().map(Messages::len);
        let wanted = desired(world);
        let current = self.job.as_ref().zip(wanted.as_ref()).is_some_and(|(job, wanted)| same_entry(&job.entry, wanted));
        let candidate = self.job.as_ref().map(|job| {
            let request = requested_candidate(world);
            let wrapped = job.wrapped.front();
            let node = wrapped.map(|wrapped| &wrapped.proof.instance.node);
            let primitive = node.and_then(|node| node.primitives.values().next());
            format!("请求 {:?}，可见票据 {:?}，输入回执 {:?}，请求身份一致 {}，退休 {}，失败 {:?}，无变化 {:?}，层级失效 {:?}，根有效 {}，资产有效 {:?}，呈现版本一致 {}，所选表面有效 {}，来源实例有效 {}，表面所有权有效 {}，节点 {:?}，图元 {:?}，图元有效 {}",
                request.as_ref().map(|request| request.ticket),
                job.candidates.visible().map(|v| (v.identity().ticket, wrapped.is_some_and(|w| v.verified(world, &w.surfaces, true)))),
                job.visible_proof.as_ref().map(|identity| identity.ticket),
                request.as_ref().is_some_and(|request| same_entry(&job.entry, &request.entry)),
                job.candidates.retiring(), job.candidate_failed.as_ref().map(|(_, error)| error),
                job.candidate_unchanged.as_ref().map(|identity| identity.ticket),
                world.get_resource::<HierarchyWatch>().map(|watch| watch.invalidated()),
                roots_current(world, job), asset_proof_current(world, job),
                job.presented.as_ref().is_some_and(|edits| edits.verify_current(&job.entry.edits).is_ok()),
                selected_surface_identity(world, job).is_some(),
                wrapped.is_some_and(|wrapped| wrapped.proof.instance.root.matches(world, &job.entry.source.path)),
                wrapped.is_some_and(|wrapped| wrapped.surfaces.intact(world)),
                node.map(|node| (node.entity, node.source_primitive_count, node.matches_pose(world, job.entry.node))),
                primitive.map(|primitive| primitive.entity),
                wrapped.zip(primitive).is_some_and(|(wrapped, primitive)| primitive.matches_wrapped(world, &wrapped.surfaces)))
        });
        format!("前台 [{}]，前台目标一致 {}，前台回收 [{}]，后台 [{}]，后台回收 [{}]；候选门 {:?}；网格版本 [{}]，消息总数 {:?}",
            job(self.job.as_ref()), current, job(self.retiring.as_ref()),
            job(self.background_job.as_ref()), job(self.background_retiring.as_ref()), candidate, versions, events)
    }

    /// 入口只能使用当前帧核对过的真实表面及对应草稿，不能以加载完成代替显示票据。
    pub(crate) fn ready(&self, entry: &SceneNativeEntry) -> bool {
        self.job.as_ref().is_some_and(|job| job.base_proof && same_entry(&job.entry, entry))
    }

    /// 资源事件尚未收口时保留当前手势，但不能把等待态当成可发布票据。
    pub(crate) fn waiting_for_assets(&self, entry: &SceneNativeEntry) -> bool {
        self.job.as_ref().is_some_and(|job| job.base_waiting && same_entry(&job.entry, entry))
            || self.rechecking.as_ref().is_some_and(|previous| same_entry(previous, entry))
    }

    /// 失败只属于原请求；切换实例或草稿后不得显示过期错误。
    pub(crate) fn error(&self, entry: &SceneNativeEntry) -> Option<&str> {
        let job = self.job.as_ref().filter(|job| same_entry(&job.entry, entry))?;
        match &job.phase { Phase::Failed(error) => Some(error), _ => None }
    }

    /// 仅返回同一手势的最终回执；未显示或身份过期时调用方继续等待。
    pub(crate) fn gesture_status(&self, entry: &SceneNativeEntry, ticket: u64) -> Option<ModelGestureStatus> {
        let job = self.job.as_ref().filter(|job| same_entry(&job.entry, entry))?;
        if job.visible_proof.as_ref().is_some_and(|identity|
            identity.ticket == ticket && same_entry(&identity.entry, entry)) {
            return Some(ModelGestureStatus::Visible);
        }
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

    /// 点线面跟随同票据的实际显示。临时位置可以绘制，但不能授予写回草稿的回执。
    pub(crate) fn gesture_displayed(&self, entry: &SceneNativeEntry, ticket: u64) -> bool {
        self.job.as_ref().and_then(|job| job.candidates.visible()).is_some_and(|visible|
            visible.is_position_preview() && visible.identity().ticket == ticket && same_entry(&visible.identity().entry, entry))
            || matches!(self.gesture_status(entry, ticket), Some(ModelGestureStatus::Visible | ModelGestureStatus::Unchanged))
    }

    /// 只交付本帧已核对的可见候选；显示和历史将持有同一个不可变作者版本。
    pub(crate) fn prepared_gesture(&self, entry: &SceneNativeEntry, ticket: u64) -> Option<PreparedSceneMeshEdit> {
        let job = self.job.as_ref().filter(|job| same_entry(&job.entry, entry))?;
        let identity = job.visible_proof.as_ref().filter(|identity|
            identity.ticket == ticket && same_entry(&identity.entry, entry))?;
        job.candidates.visible().filter(|candidate| candidate.identity().matches(identity))?.metadata()?.clone()
    }
}

struct Job {
    entry: SceneNativeEntry,
    root_revision: u64,
    outer_activity_revision: u64,
    gate_ticket: ScenePlacementGateTicket,
    phase: Phase,
    cancel: Arc<AtomicBool>,
    frozen: Option<FrozenSource>,
    asset: Option<MeshCandidateAsset>,
    draft: Option<DraftNodeAsset>,
    watched: LinkedList<AssetId<Mesh>>,
    displayed_watch: BTreeMap<usize, AssetId<Mesh>>,
    transfer: Option<GeometrySwap>,
    source_mesh: Option<SourceMesh>,
    source_check: Option<SourceCheck>,
    asset_group: MeshWatchGroup,
    asset_barrier: Option<MeshGroupVersion>,
    primitive_count: Option<usize>,
    wrapping: Option<WrappedNode>,
    wrapped: LinkedList<WrappedNode>,
    visual_watch: bool,
    candidates: CandidateSlot<SceneCandidateIdentity, Option<PreparedSceneMeshEdit>>,
    candidate_failed: Option<(SceneCandidateIdentity, String)>,
    candidate_unchanged: Option<SceneCandidateIdentity>,
    visible_proof: Option<SceneCandidateIdentity>,
    presented: Option<source_glbs::SourceGlbEdits>,
    base_proof: bool,
    base_waiting: bool,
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

/// 保存后重新核验来源时仍需原始字节及外链，不能拿草稿冒充实际原图元。
struct FrozenSource {
    baseline_bytes: Arc<Vec<u8>>,
    baseline_external: GlbExternalSnapshot,
    baseline_hash: String,
}

/// 对象模式保留真实图元及其作者版本，重新进入时以实际显示内容为比较基线。
#[derive(Component, Clone)]
struct SceneDisplayedMesh {
    entry: SceneNativeEntry,
    primitive: Entity,
    mesh: Handle<Mesh>,
    source_mesh: SourceMesh,
    source: DisplayedSource,
    baseline_hash: String,
    saved: u64,
    primitives: usize,
}

/// 【功能设计】显示网格会随历史换代；磁盘实例首次加载的网格必须独立保活并监听。
/// 版本属于具体 AssetId，而非临时比较 GLB 或当前显示网格。
#[derive(Clone)]
struct SourceMesh {
    meshes: Arc<BTreeMap<usize, Handle<Mesh>>>,
    group: MeshWatchGroup,
    version: MeshGroupVersion,
    baseline_hash: String,
}

impl SourceMesh {
    fn new(versions: &mut MeshAssetVersions, baseline_hash: String) -> Self {
        let group = versions.new_group();
        Self { meshes: default(), group, version: versions.group_version(group).unwrap(), baseline_hash }
    }

    fn capture(&mut self, versions: &mut MeshAssetVersions, index: usize, mesh: &Handle<Mesh>) -> Result<(), String> {
        // 重入时实际显示的是草稿，原始来源仍由旧标记保活，不能拿显示网格覆盖它。
        if self.meshes.contains_key(&index) { return Ok(()); }
        let meshes = Arc::get_mut(&mut self.meshes).ok_or("场景原始图元集合已变化")?;
        versions.watch_group(self.group, mesh.id());
        meshes.insert(index, mesh.clone());
        Ok(())
    }

    fn retire(&mut self, versions: &mut MeshAssetVersions) -> bool {
        let Some(meshes) = Arc::get_mut(&mut self.meshes) else { return false; };
        for _ in 0..NODES_PER_FRAME {
            let Some((_, mesh)) = meshes.pop_first() else { break; };
            versions.unwatch_group(self.group, mesh.id());
        }
        if !meshes.is_empty() { return false; }
        versions.retire_group(self.group);
        true
    }
}

/// 只有当前任务和对象模式标记持有来源。最后一个所有者交回的监听按原预算分帧释放。
fn retire_sources(mut index: ResMut<DisplayedIndex>, mut versions: ResMut<MeshAssetVersions>) {
    if let Some(source) = index.retiring_sources.front_mut() && source.retire(&mut versions) {
        index.retiring_sources.pop_front();
    }
}

#[derive(Clone)]
enum DisplayedSource {
    Baseline { bytes: Arc<Vec<u8>>, external: GlbExternalSnapshot, hash: String },
    Draft(source_glbs::SourceGlbVersion),
}

impl DisplayedSource {
    fn hash(&self) -> &str {
        match self { Self::Baseline { hash, .. } => hash, Self::Draft(version) => &version.content_hash }
    }

    fn structure(&self) -> Result<Arc<feathrise_editor_animation_model::data::GlbStructure>, String> {
        match self {
            Self::Baseline { bytes, external, .. } => external.open_structure(bytes).map(Arc::new),
            Self::Draft(version) => version.structure(),
        }
    }

    fn changed_node(&self, node: usize) -> Result<bool, String> {
        match self {
            Self::Baseline { .. } => Ok(false),
            Self::Draft(version) => draft_changes_node(&version.geometry_projection, node),
        }
    }
}

/// 一份冻结草稿的节点网格可供该来源的不同实例复用；显示权仍须逐实例认领。
struct DraftNodeAsset {
    asset: MeshCandidateAsset,
    bounds: Arc<Vec<Aabb>>,
    checked: usize,
}

struct PreparedSources {
    frozen: FrozenSource,
    desired_hash: String,
    baseline: PreparedMeshAsset,
    draft: Option<PreparedMeshAsset>,
}

/// 仅失效来源需要重比；磁盘基线候选不复用已显示的草稿字节。
struct SourceCheck {
    asset: MeshCandidateAsset,
    next: usize,
    version: Option<MeshGroupVersion>,
    comparison: Option<SourceComparison>,
}

impl SourceCheck {
    fn clear_comparison(&mut self, world: &mut World, group: MeshWatchGroup) {
        if let Some(comparison) = self.comparison.take() {
            world.resource_mut::<MeshAssetVersions>().unwatch_group(group, comparison.mesh.id());
            world.resource_mut::<AuthoringRetirement>().push(comparison);
        }
    }
}

struct SourceComparison {
    mesh: Handle<Mesh>,
    expected: MeshVersions,
    proof: MeshEquivalence,
}

enum Phase {
    Prepare(Task<Result<PreparedSources, String>>),
    CheckSource,
    PrepareSource(Task<Result<PreparedMeshAsset, String>>),
    CompareSource,
    Scan(InstanceBatch),
    RetryComparison,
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
    a.object == b.object && a.source.same_address(&b.source) && a.hash == b.hash
        && a.root == b.root && a.node == b.node && a.entity == b.entity && a.world == b.world
        && a.edits.verify_current(&b.edits).is_ok()
}

/// 一次已确认手势可以更新同一实例的草稿版本，但不能借此改变源节点或实际实体。
fn same_location(a: &SceneNativeEntry, b: &SceneNativeEntry) -> bool {
    a.object.scene_id == b.object.scene_id && a.object.key == b.object.key
        && a.source.same_address(&b.source) && a.root == b.root && a.node == b.node
        && a.entity == b.entity && a.world == b.world
}

/// 所选实例、外层场景或共享活动门换代时撤销跨帧证明，其他同源实例不影响画面。
fn roots_current(world: &World, job: &Job) -> bool {
    world.get_resource::<PlacementInstanceIndex>().is_some_and(|index|
        index.root_revision(job.entry.root) == Some(job.root_revision)
            && index.outer_activity_revision(world, job.entry.root) == Some(job.outer_activity_revision))
        && world.get_resource::<ScenePlacementGateEpoch>()
            .is_some_and(|epoch| epoch.ticket() == job.gate_ticket)
}

fn desired(world: &World) -> Option<SceneNativeEntry> {
    let state = world.get_resource::<MeshEditState>()?;
    state.pending_scene_entry().cloned().or_else(|| state.native_scene_base())
}

/// 拖动和确认期间暂停同源刷新，空闲时继续已有进度。
fn foreground_busy(world: &World) -> bool {
    world.get_resource::<MeshEditState>().is_some_and(|state|
        state.moving() || state.pending_scene_commit().is_some())
}

fn same_instance(a: &SceneNativeEntry, b: &SceneNativeEntry) -> bool {
    a.root == b.root && a.entity == b.entity
}

/// 只有显示任务可以跨过其他文件的修改。没有草稿时仍须核对整版，防止保存换掉磁盘基线。
fn same_display_source(entry: &SceneNativeEntry, edits: &source_glbs::SourceGlbEdits) -> bool {
    entry.edits.verify_current(edits).is_ok() || (entry.edits.version(&entry.source.path).is_some()
        && !entry.edits.differs_at(edits, &entry.source.path))
}

/// 保留同一份冻结来源的准备进度，写回前仍使用作者当前的完整快照。
fn refresh_display_entry(world: &mut World, entry: &mut SceneNativeEntry) -> bool {
    let Some(draft) = world.get_resource::<crate::authoring::EditorAuthoringSession>()
        .and_then(|session| session.draft.as_ref()) else { return false; };
    if draft.scene_id != entry.object.scene_id { return false; }
    let edits = &draft.source_glb_edits;
    if entry.edits.verify_current(edits).is_ok() { return true; }
    if !same_display_source(entry, edits) { return false; }
    let old = std::mem::replace(&mut entry.edits, edits.clone());
    world.resource_mut::<AuthoringRetirement>().push(old);
    true
}

/// 已确认画面可能先于输入目标换代；只有作者会话确实回到旧目标时才按历史重新投影。
fn presented_history_rebuild(presented: Option<&source_glbs::SourceGlbEdits>,
    entry: &source_glbs::SourceGlbEdits, current: &source_glbs::SourceGlbEdits) -> bool {
    presented.is_some_and(|presented| presented.verify_current(entry).is_err())
        && current.verify_current(entry).is_ok()
}

/// 资产事件必须已经收口，且最早核验后的所有已登记图元都没有再发生变化。
fn asset_proof_current(world: &World, job: &Job) -> Result<bool, String> {
    let source_ready = source_proof_current(world, job.source_mesh.as_ref())?;
    let Some(expected) = job.asset_barrier else { return Ok(source_ready); };
    // 积压会立即撤销旧版本，不能等全部事件消费完才发现同帧 LOD 已重新写入图元。
    let versions = world.resource::<MeshAssetVersions>();
    let current = versions.group_version(job.asset_group).ok_or("场景网格监听组已失效")?;
    if current != expected {
        let error = "已核验的场景网格在准备期间发生变化";
        #[cfg(feature = "validation")]
        let error = format!("{error}：原屏障 {expected:?}，当前 {current:?}，近期 {}",
            versions.validation_barrier_history());
        return Err(error.into());
    }
    Ok(source_ready && world.get_resource_ref::<Assets<Mesh>>()
        .is_some_and(|meshes| versions.caught_up(meshes.last_changed())))
}

/// 即使暂时没有比较任务，已显示标记仍持有来源监听；异步事件未收口只能等待。
fn source_proof_current(world: &World, source: Option<&SourceMesh>) -> Result<bool, String> {
    let Some(source) = source else { return Ok(true); };
    let Some(meshes) = world.get_resource_ref::<Assets<Mesh>>() else { return Ok(false); };
    let versions = world.resource::<MeshAssetVersions>();
    if !versions.caught_up(meshes.last_changed()) { return Ok(false); }
    let current = versions.group_version(source.group)
        .ok_or("场景原始来源的网格监听已失效")?;
    if current != source.version {
        return Err("场景原始来源网格已变化，请重新载入来源；已确认草稿仍保留".into());
    }
    Ok(true)
}

/// 文件或外链冻结摘要换代时，即使 Bevy 尚未发 Mesh 事件也必须重比真实来源。
fn source_baseline_changed(source: Option<&SourceMesh>, baseline_hash: &str) -> bool {
    source.is_some_and(|source| source.baseline_hash != baseline_hash)
}

/// 仅尚未接管画面的准备阶段可以丢弃旧证明，已发布草稿必须保留原失败保护。
fn can_retry_unpublished(job: &Job) -> bool {
    matches!(job.phase, Phase::Scan(_) | Phase::Compare(_) | Phase::Compared(_)) && job.primitive_count.is_some()
        && job.wrapping.is_none() && job.wrapped.is_empty() && job.presented.is_none()
        && job.candidates.loading().is_none() && job.candidates.visible().is_none()
        && !job.candidates.retiring()
}

fn prepare_sources(entry: &SceneNativeEntry, displayed: Option<DisplayedSource>, cancel: Arc<AtomicBool>) -> Task<Result<PreparedSources, String>> {
    let (edits, path, expected) = (entry.edits.clone(), entry.source.path.clone(), entry.hash.clone());
    let node = entry.node;
    IoTaskPool::get().spawn(async move {
        let root = feathrise_editor_core::workspace_asset_root();
        let (baseline_bytes, baseline_hash, baseline_external) =
            source_glbs::freeze_baseline_async(&root, &edits, &path).await?;
        // 已显示版本与目标版本分别持有冻结来源，计算时只提取目标节点。
        let baseline = DisplayedSource::Baseline {
            bytes: baseline_bytes.clone(), external: baseline_external.clone(), hash: baseline_hash.clone(),
        };
        let displayed = displayed.or_else(|| {
            let (bytes, external, hash) = edits.scene_version(&path)?.displayed_surface(node)?;
            Some(DisplayedSource::Baseline { bytes, external, hash })
        }).unwrap_or_else(|| baseline.clone());
        let desired = edits.version(&path).cloned().map(DisplayedSource::Draft).unwrap_or(baseline);
        let hash = desired.hash().to_owned();
        // 保存后普通外部 GLB 的新基线需后台重新读取；空票据只用于该后台重投影。
        if !expected.is_empty() && hash != expected { return Err("场景源 GLB 在准备画面时已变化".into()); }
        let desired_changed = desired.changed_node(node)?;
        let different_baseline = matches!(&displayed, DisplayedSource::Baseline { hash, .. } if hash != &baseline_hash);
        let needs_projection = displayed.hash() != hash
            && (different_baseline || displayed.changed_node(node)? || desired_changed);
        // IO 冻结成功后直接交给计算池。整个准备工作共用一个任务槽，过期时仍等它结束再释放。
        AsyncComputeTaskPool::get().spawn(async move {
            if cancel.load(Ordering::Acquire) { return Err("场景网格投影已取消".into()); }
            let baseline = candidate_asset::prepare(displayed.structure()?.as_ref(), node, false, &cancel)?;
            if baseline.bounds.is_empty() { return Err("所选源节点没有可编辑图元".into()); }
            let draft = needs_projection.then(|| {
                candidate_asset::prepare(desired.structure()?.as_ref(), node, false, &cancel)
            }).transpose()?;
            if draft.as_ref().is_some_and(|draft| draft.bounds.len() != baseline.bounds.len()) {
                return Err("场景草稿图元数量与已认领来源不一致".into());
            }
            let frozen = FrozenSource { baseline_bytes, baseline_external, baseline_hash };
            Ok(PreparedSources { frozen, desired_hash: hash, baseline, draft })
        }).await
    })
}

/// 非几何草稿可能改变节点或父链，不能按旧实例的节点索引准备局部画面。
fn draft_changes_node(projection: &SourceGlbGeometryProjection, node: usize) -> Result<bool, String> {
    match projection {
        SourceGlbGeometryProjection::Geometry { changed_nodes } => Ok(changed_nodes.contains(&node)),
        SourceGlbGeometryProjection::NeedsReload => Err("场景 GLB 结构草稿需要先完成完整根重载".into()),
    }
}

pub(super) fn install(app: &mut App) {
    install_hierarchy_watch(app.world_mut());
    app.init_resource::<SceneProjection>()
        .init_resource::<DisplayedIndex>()
        .add_systems(Update, retire_sources)
        .add_observer(remember_displayed)
        .add_observer(forget_displayed)
        // 输入读取的可见回执必须来自当前帧的来源、画面及资产复核。
        .add_systems(Update, verify_visible.before(crate::authoring::mesh_edit::MeshEditInput)
            .in_set(crate::SceneEditorSystemSet::Input))
        // 候选组在变换传播前建立；场景身份和显示票据仍由后续交接核验。
        .add_systems(Update, candidate_step.after(crate::authoring::mesh_edit::MeshEditInput)
            .in_set(crate::SceneEditorSystemSet::Tasks))
        // 分组会改 ChildOf；必须在变换传播前完成本帧的部分操作。
        .add_systems(PostUpdate, wrap_step.before(TransformSystems::Propagate))
        // 姿态传播后核对并翻转完整表面，让同帧可见性传播看到两个组的最终状态。
        .add_systems(PostUpdate, adopt_candidate.after(TransformSystems::Propagate)
            .after(mesh_asset_versions::collect)
            .before(VisibilitySystems::VisibilityPropagate))
        // 比较在资产事件及姿态传播后进行；画面分组在下一帧传播前再次核对版本。
        // 不约束可见性传播：UI 布局和资产事件收口之间已有反向依赖。
        .add_systems(PostUpdate, advance.after(mesh_asset_versions::collect)
            .after(TransformSystems::Propagate));
}

/// 场景与权重预览使用同一份监听资源和父链观察器。
fn install_hierarchy_watch(world: &mut World) {
    world.init_resource::<HierarchyWatch>();
    world.init_resource::<PrimitiveWatchOwners>();
    world.add_observer(observe_parent_insert);
    world.add_observer(observe_parent_remove);
    world.add_observer(observe_weight_parent_discard);
}

/// 真实权重系统回归复用生产观察器，不重新实现父链事件处理。
#[cfg(test)]
pub(crate) fn install_hierarchy_watch_for_tests(world: &mut World) {
    world.init_resource::<AuthoringRetirement>();
    install_hierarchy_watch(world);
}

fn remember_displayed(event: On<Insert<SceneDisplayedMesh>>, mut index: ResMut<DisplayedIndex>,
    markers: Query<&SceneDisplayedMesh, bevy::ecs::query::Allow<bevy::ecs::entity_disabling::Disabled>>) {
    index.nodes.insert(event.entity);
    index.scan = true;
    let Ok(marker) = markers.get(event.entity) else { return; };
    let key = (marker.entry.source.path.clone(), marker.entry.node);
    let hash = marker.source.hash();
    let group = index.groups.entry(key).or_insert_with(|| BroadcastGroup {
        entry: marker.entry.clone(), hash: hash.to_owned(), primitives: marker.primitives, owners: HashSet::new(),
        revision: None, cursor: 0, complete: false,
    });
    group.owners.insert(event.entity);
    if group.hash != hash || group.entry.object.scene_id != marker.entry.object.scene_id
        || !same_display_source(&group.entry, &marker.entry.edits) {
        group.entry = marker.entry.clone();
        group.hash = hash.to_owned();
        group.primitives = marker.primitives;
        group.revision = None;
        group.cursor = 0;
        group.complete = false;
    }
}

fn forget_displayed(event: On<Remove<SceneDisplayedMesh>>, mut index: ResMut<DisplayedIndex>,
    markers: Query<&SceneDisplayedMesh, bevy::ecs::query::Allow<bevy::ecs::entity_disabling::Disabled>>,
    session: Res<crate::authoring::EditorAuthoringSession>,
    mut retirement: ResMut<AuthoringRetirement>) {
    index.nodes.remove(&event.entity);
    // 场景热重载或关闭可能让此标记持有最后一份大字节，转后台析构。
    if let Ok(marker) = markers.get(event.entity) {
        if Arc::strong_count(&marker.source_mesh.meshes) == 1 {
            index.retiring_sources.push_back(marker.source_mesh.clone());
        }
        let key = (marker.entry.source.path.clone(), marker.entry.node);
        let empty = index.groups.get_mut(&key).is_some_and(|group| {
            group.owners.remove(&event.entity);
            group.owners.is_empty()
        });
        let recover = session.draft.as_ref().is_some_and(|draft|
            draft.scene_id == marker.entry.object.scene_id
                && (draft.source_glb_edits.version(&key.0).is_some() || !session.redo.is_empty()));
        if empty && recover {
            // World 热重载可能同帧撤下所有实例；只保留草稿的重新发现意图，不保留旧节点凭据。
            if let Some(group) = index.groups.get_mut(&key) {
                group.revision = None; group.cursor = 0; group.complete = false;
            }
            index.recovery_scan = true;
            index.recovery_cursor = None;
        } else if empty && let Some(group) = index.groups.remove(&key) { retirement.push(group); }
        retirement.push((marker.entry.clone(), marker.source.clone()));
    }
}

fn acquire_primitive_watch(world: &mut World) {
    world.resource_scope(|world, mut owners: Mut<PrimitiveWatchOwners>| {
        if owners.users == 0 { owners.observers = Some(install_primitive_watch(world)); }
        owners.users += 1;
    });
}

fn release_primitive_watch(world: &mut World) {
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
pub(crate) fn begin_model_hierarchy_watch(world: &mut World) -> Option<super::instance_scan::ModelHierarchyTicket> {
    let ticket = world.get_resource_mut::<HierarchyWatch>()?.begin_model_history()?;
    acquire_primitive_watch(world);
    Some(ticket)
}

pub(crate) fn end_model_hierarchy_watch(world: &mut World, ticket: super::instance_scan::ModelHierarchyTicket) -> bool {
    let Some(watch) = world.resource_mut::<HierarchyWatch>().take_model_history(ticket) else { return false; };
    release_primitive_watch(world);
    world.resource_mut::<AuthoringRetirement>().push(watch);
    true
}

fn stop_primitive_watch(world: &mut World, job: &mut Job) {
    if std::mem::take(&mut job.visual_watch) { release_primitive_watch(world); }
}

/// 先确认场景批次、资产屏障与实际原图元，不能仅凭候选已经加载就认领画面。
fn selected_surface<'a>(world: &World, job: &'a Job) -> Option<&'a WrappedNode> {
    if !matches!(asset_proof_current(world, job), Ok(true)) { return None; }
    selected_surface_identity(world, job)
}

/// 资源收口等待期间仍核对真实实例及图元归属，不能据此发布或确认画面。
fn selected_surface_identity<'a>(world: &World, job: &'a Job) -> Option<&'a WrappedNode> {
    if !matches!(&job.phase, Phase::Compared(pending) if pending.is_empty())
        || job.wrapping.is_some() || world.resource::<HierarchyWatch>().invalidated()
        || !roots_current(world, job)
    { return None; }
    let wrapped = job.wrapped.front()?;
    let node = &wrapped.proof.instance.node;
    let primitive = node.primitives.values().next()?;
    (node.entity == job.entry.entity && wrapped.proof.instance.root.matches(world, &job.entry.source.path)
        && node.matches_pose(world, job.entry.node) && primitive.matches_wrapped(world, &wrapped.surfaces)
        && wrapped.surfaces.intact(world))
        .then_some(wrapped)
}

/// 仅复用仍挂在同一节点、仍持有交接网格的标记；热重载接管后按真实新来源重新验证。
fn displayed_marker(world: &World, entry: &SceneNativeEntry) -> Option<SceneDisplayedMesh> {
    let marker = world.get::<SceneDisplayedMesh>(entry.entity)?;
    (marker.entry.root == entry.root && marker.entry.node == entry.node
        && marker.entry.source.path == entry.source.path
        && world.get::<ChildOf>(marker.primitive).map(ChildOf::parent) == Some(entry.entity)
        && world.get::<Mesh3d>(marker.primitive).is_some_and(|mesh| mesh.0 == marker.mesh))
        .then(|| marker.clone())
}

fn mark_displayed(world: &mut World, job: &Job, primitive: Entity, mesh: Handle<Mesh>,
    edits: &source_glbs::SourceGlbEdits) -> Result<(), String> {
    let frozen = job.frozen.as_ref().ok_or("场景来源快照已失效")?;
    let source = edits.version(&job.entry.source.path).cloned().map(DisplayedSource::Draft)
        .unwrap_or_else(|| DisplayedSource::Baseline { bytes: frozen.baseline_bytes.clone(),
            external: frozen.baseline_external.clone(), hash: frozen.baseline_hash.clone() });
    let mut entry = job.entry.clone();
    entry.hash = source.hash().to_owned();
    entry.edits = edits.clone();
    let saved = world.get_resource::<crate::authoring::EditorAuthoringSession>()
        .map_or(0, |session| session.successful_save_sequence);
    let primitives = job.wrapped.front().ok_or("场景原表面已失效")?.proof.instance.node.source_primitive_count;
    let source_mesh = job.source_mesh.clone().ok_or("场景原始来源网格已失效")?;
    if !source_proof_current(world, Some(&source_mesh))? { return Err("场景来源网格仍在等待资产收口".into()); }
    let marker = SceneDisplayedMesh { entry, primitive, mesh, source_mesh, source,
        baseline_hash: frozen.baseline_hash.clone(), saved, primitives };
    if world.get_entity(job.entry.entity).is_err() { return Err("场景源节点已失效".into()); }
    let old = world.get::<SceneDisplayedMesh>(job.entry.entity).cloned();
    world.entity_mut(job.entry.entity).insert(marker);
    if let Some(old) = old {
        if Arc::strong_count(&old.source_mesh.meshes) == 1 {
            world.resource_mut::<DisplayedIndex>().retiring_sources.push_back(old.source_mesh);
        }
        world.resource_mut::<AuthoringRetirement>().push((old.entry, old.source));
    }
    Ok(())
}

/// 撤销、重做及保存后的草稿版本只重查已编辑节点；一次最多取有限条，空闲时不扫场景。
fn next_background(world: &mut World) -> Option<SceneNativeEntry> {
    let session = world.get_resource::<crate::authoring::EditorAuthoringSession>()?;
    if session.saving || session.source_glb_busy { return None; }
    // 整树换代时，先等摆放索引发布和资产事件收口，避免已推进的游标漏掉仍在加载的实例。
    if session.draft.is_some() && (world.get_resource::<crate::ui::gltf_browser::EditorGltfBrowserState>()
        .is_none_or(|browser| !browser.placement_index_ready(session.placement_structure_revision))
        || world.get_resource_ref::<Assets<Mesh>>().is_none_or(|meshes|
            !world.resource::<MeshAssetVersions>().caught_up(meshes.last_changed()))) { return None; }
    if world.get_resource::<DisplayedIndex>().is_some_and(|index| index.discovery.is_some()) {
        return next_broadcast(world);
    }
    let draft = session.draft.as_ref()?;
    let scene = draft.scene_id.clone();
    let edits = draft.source_glb_edits.clone();
    let revision = session.revision;
    let structure_revision = session.placement_structure_revision;
    let saved = session.successful_save_sequence;
    let mesh_revision = world.resource::<MeshAssetVersions>().revision();
    if world.get_resource::<crate::resources::SceneEditorState>()
        .is_none_or(|editor| !editor.open || editor.selected_scene_id.as_ref() != Some(&scene)) { return None; }
    let changed = world.resource_scope(|world, mut index: Mut<DisplayedIndex>| {
        if index.scene.as_ref() != Some(&scene) || index.saved != saved
            || index.edits.as_ref().is_none_or(|old| old.verify_current(&edits).is_err())
        {
            index.scene = Some(scene.clone());
            index.saved = saved;
            if let Some(old) = index.edits.replace(edits.clone()) {
                world.resource_mut::<AuthoringRetirement>().push(old);
            }
            index.cursor = None;
            index.scan = true;
        }
        if index.mesh_revision != mesh_revision {
            index.mesh_revision = mesh_revision;
            // 扫描途中继续前进，避免连续资产事件让后面的实例永远饥饿。
            if index.scan { index.mesh_rescan = true; }
            else { index.scan = true; index.cursor = None; }
        }
        if !index.scan { return None; }
        for _ in 0..16 {
            let next = match index.cursor {
                Some(cursor) => index.nodes.range((Excluded(cursor), Unbounded)).next().copied(),
                None => index.nodes.first().copied(),
            };
            let Some(node) = next else {
                index.cursor = None;
                index.scan = std::mem::take(&mut index.mesh_rescan);
                return None;
            };
            index.cursor = Some(node);
            let Some(marker) = world.get::<SceneDisplayedMesh>(node) else { continue; };
            if marker.entry.object.scene_id != scene || displayed_marker(world, &marker.entry).is_none() { continue; }
            // 原始来源变化后只能启动完整重验，不能继续使用旧标记直接广播。
            let source_changed = match source_proof_current(world, Some(&marker.source_mesh)) {
                Ok(true) => false,
                Ok(false) => continue,
                Err(_) => true,
            };
            let Some(draft) = world.resource::<crate::authoring::EditorAuthoringSession>().draft.as_ref() else { return None; };
            let mut entry = marker.entry.clone();
            let crate::ui::scene_context_menu::SceneObjectKey::Placement { index: placement, id, .. } = &mut entry.object.key else { continue; };
            if draft.placements.placements.get(*placement).is_none_or(|record| &record.id != id) {
                let Some(current) = world.get_resource::<crate::ui::gltf_browser::EditorGltfBrowserState>()
                    .and_then(|browser| browser.placement_record_index(id, structure_revision)) else { continue; };
                *placement = current;
            }
            let Ok(source) = super::resolve_source_target(&entry.object, draft, false) else { continue; };
            if source.path != entry.source.path || source.node.as_ref().map(|node| (node.scene, node.index))
                != entry.source.node.as_ref().map(|node| (node.scene, node.index)) { continue; }
            let hash = if let Some(version) = edits.version(&source.path) {
                version.content_hash.clone()
            } else if source.path == draft.placements_path() {
                edits.scene_content_hash(&source.path).unwrap_or_else(|| marker.baseline_hash.clone())
            } else if saved == marker.saved {
                marker.baseline_hash.clone()
            } else {
                String::new() // 保存可能重置外部源基线；后台读取实际版本，不猜测已写入的内容。
            };
            if !hash.is_empty() && marker.source.hash() == hash && !source_changed { continue; }
            let Some(pose) = world.get::<GlobalTransform>(entry.entity).map(GlobalTransform::to_matrix) else { continue; };
            if !pose.is_finite() || !pose.inverse().is_finite() { continue; }
            entry.object.revision = revision;
            entry.source = source;
            entry.edits = edits.clone();
            entry.hash = hash;
            entry.world = pose;
            return Some(entry);
        }
        None
    });
    changed.or_else(|| next_broadcast(world))
}

/// 发现只定位真实节点；随后仍由公共表面管线重新核验实例及完整网格。
fn retire_discovery(world: &mut World, scan: BroadcastScan) {
    let watch = {
        let mut watch = world.resource_mut::<HierarchyWatch>();
        watch.activate_background(true);
        let retired = watch.retire();
        watch.activate_background(false);
        retired
    };
    release_primitive_watch(world);
    world.resource_mut::<AuthoringRetirement>().push((scan, watch));
}

fn begin_broadcast(world: &mut World, index: &mut DisplayedIndex) -> Option<BroadcastScan> {
    use bevy::world_serialization::{WorldInstance, WorldInstanceSpawner};
    let key = match &index.group_cursor {
        Some(cursor) => index.groups.range((Excluded(cursor), Unbounded)).next().map(|(key, _)| key.clone())
            .or_else(|| index.groups.keys().next().cloned()),
        None => index.groups.keys().next().cloned(),
    }?;
    index.group_cursor = Some(key.clone());
    let group = index.groups.get_mut(&key)?;
    if !broadcast_source_current(world, group) { return None; }
    let roots = world.get_resource::<PlacementInstanceIndex>()?;
    let revision = roots.source_revision(&key.0);
    if group.revision != revision {
        group.revision = revision;
        group.cursor = 0;
        group.complete = false;
    }
    if group.complete { return None; }
    for _ in 0..16 {
        let Some(&root) = roots.roots_for_source(&key.0).get(group.cursor) else {
            group.complete = true;
            return None;
        };
        group.cursor += 1;
        if root == group.entry.root && displayed_marker(world, &group.entry).is_some() { continue; }
        let Some(placement) = world.get::<feathrise_scene::ScenePlacementInstance>(root) else { continue; };
        if !placement.is_active() || placement.scene_id() != &group.entry.object.scene_id
            || placement.asset_path() != key.0 || !placement.asset_target().is_scene0() { continue; }
        let Some(instance) = world.get::<WorldInstance>(root) else { continue; };
        if world.get_resource::<WorldInstanceSpawner>().is_none_or(|spawner| !spawner.instance_is_ready(**instance)) { continue; }
        let Some(root_revision) = roots.root_revision(root) else { continue; };
        let scanner = InstanceNodeScan::new(root, group.entry.node, group.primitives);
        acquire_primitive_watch(world);
        return Some(BroadcastScan { key, root, root_revision, scanner });
    }
    None
}

fn next_broadcast(world: &mut World) -> Option<SceneNativeEntry> {
    world.resource_mut::<HierarchyWatch>().activate_background(true);
    let result = world.resource_scope(|world, mut index: Mut<DisplayedIndex>| {
        let mut scan = index.discovery.take().or_else(|| begin_broadcast(world, &mut index))?;
        let current = index.groups.get(&scan.key).is_some_and(|group| {
            broadcast_source_current(world, group) &&
            world.get_resource::<PlacementInstanceIndex>().is_some_and(|roots|
                roots.source_revision(&scan.key.0) == group.revision
                    && roots.root_revision(scan.root) == Some(scan.root_revision))
        });
        if !current {
            // 原网格改写可能先于完整重验；该根仍是本轮最后一次领取的对象时归还它。
            if let Some(group) = index.groups.get_mut(&scan.key) {
                group.cursor = group.cursor.saturating_sub(1);
            }
            retire_discovery(world, scan);
            return None;
        }
        match scan.scanner.advance(world, NODES_PER_FRAME) {
            Ok(None) => { index.discovery = Some(scan); None }
            Err(_) => { retire_discovery(world, scan); None }
            Ok(Some(captured)) => {
                let root = scan.root;
                let key = scan.key.clone();
                retire_discovery(world, scan);
                let group = index.groups.get(&key)?;
                let entry = broadcast_entry(world, group, root, captured.entity, captured.world);
                world.resource_mut::<AuthoringRetirement>().push(captured);
                entry
            }
        }
    });
    world.resource_mut::<HierarchyWatch>().activate_background(false);
    result
}

/// 同源广播必须从一个仍持有真实来源票据的标记出发；关闭的实例不占用该来源。
fn broadcast_source_current(world: &World, group: &BroadcastGroup) -> bool {
    let Some(draft) = world.get_resource::<crate::authoring::EditorAuthoringSession>()
        .and_then(|session| session.draft.as_ref()) else { return false; };
    if draft.scene_id != group.entry.object.scene_id
        || !same_display_source(&group.entry, &draft.source_glb_edits) { return false; }
    if let Some(marker) = group.owners.iter().filter_map(|entity| world.get::<SceneDisplayedMesh>(*entity)).next()
        && displayed_marker(world, &marker.entry).is_some() {
        return matches!(source_proof_current(world, Some(&marker.source_mesh)), Ok(true));
    }
    // 所有旧节点被热重载移除时，仅启动重新发现；正式任务仍须冻结磁盘并重新比较新实例。
    draft.source_glb_edits.version(&group.entry.source.path).is_some()
}

fn broadcast_entry(world: &World, group: &BroadcastGroup, root: Entity, node: Entity, pose: Mat4) -> Option<SceneNativeEntry> {
    let placement = world.get::<feathrise_scene::ScenePlacementInstance>(root)?;
    let session = world.get_resource::<crate::authoring::EditorAuthoringSession>()?;
    let draft = session.draft.as_ref()?;
    let browser = world.get_resource::<crate::ui::gltf_browser::EditorGltfBrowserState>()?;
    let placement_index = browser.placement_record_index(placement.id(), session.placement_structure_revision)?;
    let record = draft.placements.placements.get(placement_index).filter(|record|
        record.id == placement.id() && record.asset_path == group.entry.source.path)?;
    let mut entry = group.entry.clone();
    let crate::ui::scene_context_menu::SceneObjectKey::Placement { index, id, mesh: Some(mesh) } = &mut entry.object.key else { return None; };
    *index = placement_index;
    *id = record.id.clone();
    mesh.placement_id = record.id.clone();
    entry.object.revision = session.revision;
    entry.object.hidden = record.editor.hidden;
    entry.object.locked = record.editor.locked;
    entry.source = super::resolve_source_target(&entry.object, draft, false).ok()?;
    entry.root = root;
    entry.entity = node;
    entry.world = pose;
    entry.edits = draft.source_glb_edits.clone();
    entry.hash = group.hash.clone();
    if displayed_marker(world, &entry).is_some_and(|marker| marker.source.hash() == entry.hash) { return None; }
    Some(entry)
}

fn requested_candidate(world: &World) -> Option<SceneCandidateIdentity> {
    world.get_resource::<MeshEditState>()?.native_scene_surface_candidate()
        .map(|candidate| SceneCandidateIdentity { entry: candidate.entry(), ticket: candidate.ticket })
}

/// 事务排队或已产生同内容草稿时，暂留手势画面等待正式交接；失败则恢复原图元。
fn retain_visible_for_commit(world: &World, job: &Job) -> bool {
    let Some(visible) = job.candidates.visible() else { return false; };
    let pending = world.get_resource::<MeshEditState>().is_some_and(|state|
        state.pending_scene_commit().is_some() && state.native_scene_base()
            .is_some_and(|entry| same_entry(&entry, &job.entry)));
    let inflight = world.get_resource::<super::Editing>().and_then(|editing| editing.0.as_ref())
        .is_some_and(|pending| pending.receipt.as_ref().is_some_and(|guard| guard.target == job.entry.object)
            && visible.metadata().and_then(Option::as_ref).is_some_and(|edit| pending.before.verify_current(&edit.before).is_ok()));
    pending || inflight || world.get_resource::<crate::authoring::EditorAuthoringSession>()
        .and_then(|session| session.draft.as_ref())
        .filter(|draft| draft.scene_id == job.entry.object.scene_id)
        .is_some_and(|draft| visible.metadata().and_then(Option::as_ref).is_some_and(|edit|
            draft.source_glb_edits.verify_current(&edit.after).is_ok()))
}

/// 读取确认输入前重新核验当前票据，任何来源、实体或可见组变化立即撤销回执。
fn verify_visible(world: &mut World) {
    let requested = requested_candidate(world);
    world.resource_scope(|world, mut projection: Mut<SceneProjection>| {
        let Some(job) = projection.job.as_mut() else { return; };
        if job.primitive_count.is_some_and(|count| count > 1) { group_watch::flush(world); }
        job.visible_proof = None;
        let presented = job.presented.as_ref().is_some_and(|edits| edits.verify_current(&job.entry.edits).is_ok())
            && !matches!(job.phase, Phase::Failed(_));
        let assets_ready = matches!(asset_proof_current(world, job), Ok(true));
        job.base_proof = presented && assets_ready && selected_surface_identity(world, job).is_some();
        // 仅保留同一目标上的输入。活动门或资产批次变化后，新的显示凭据仍须重新核对。
        job.base_waiting = presented && !job.base_proof && (!assets_ready || !roots_current(world, job));
        if !job.base_proof { return; }
        let Some(identity) = requested.as_ref().filter(|identity| same_entry(&job.entry, &identity.entry)) else { return; };
        let wrapped = job.wrapped.front().expect("显示凭据已验证所选实例");
        let Some(visible) = job.candidates.visible().filter(|candidate| candidate.identity().matches(identity)) else { return; };
        if !visible.is_position_preview() && visible.verified(world, &wrapped.surfaces, true) {
            job.visible_proof = Some(identity.clone());
        }
    });
}

/// 显示网格换代后，来源组只保留当前正在使用的显示资产。
fn displayed_watch_matches(job: &Job, index: usize, original: AssetId<Mesh>, compared: AssetId<Mesh>) -> bool {
    match job.displayed_watch.get(&index).copied() {
        Some(current) => current == original,
        // 首次按索引依次消费每一对比较监听，句柄别名也分别计数。
        None => job.watched.front() == Some(&original) && job.watched.iter().nth(1) == Some(&compared),
    }
}

fn adopt_displayed_watch(world: &mut World, job: &mut Job, index: usize, mesh: AssetId<Mesh>) {
    // 新网格已先登记；只释放本任务上一份显示引用，不影响其他任务或公共候选。
    if let Some(previous) = job.displayed_watch.insert(index, mesh) {
        world.resource_mut::<MeshAssetVersions>().unwatch_group(job.asset_group, previous);
    } else {
        // 比较的两次引用已完成；原始来源另有强引用和独立监听，不能随显示网格退休。
        // 来源、比较和新显示即使共享句柄，也只归还各自登记的引用。
        for _ in 0..2 {
            let previous = job.watched.pop_front().expect("写回前已核对完整比较监听");
            world.resource_mut::<MeshAssetVersions>().unwatch_group(job.asset_group, previous);
        }
    }
}

/// 在传播前构造草稿候选，沿用手势的图元复制、资产保护和退休槽。
fn prepare_draft(world: &mut World, job: &mut Job) -> Result<(), String> {
    if job.presented.is_some() || job.candidates.visible().is_some() { return Ok(()); }
    let Some(draft) = &job.draft else { return Ok(()); };
    if selected_surface(world, job).is_none() { return Ok(()); }
    let entry = &job.entry;
    if job.candidates.loading().is_none() {
        job.candidates.start_with(|| CandidateLifecycle::from_asset(world,
            SceneCandidateIdentity { entry: entry.clone(), ticket: 0 }, draft.asset.clone(),
            entry.entity, draft.bounds.clone(), None));
    }
    if let Some(loading) = job.candidates.loading_mut() {
        loading.advance(world, &job.wrapped.front().unwrap().surfaces, entry.node, entry.entity, None, NODES_PER_FRAME)?;
    }
    Ok(())
}

/// 手势确认与重入已有草稿使用同一个可见候选和隐藏写回事务。
fn transfer_step(world: &mut World, job: &mut Job) -> Result<(), String> {
    if job.candidates.retiring() { return Ok(()); }
    let Some(wrapped) = selected_surface(world, job) else { return Ok(()); };
    let group = wrapped.surfaces.group;
    let initial = job.presented.is_none() && job.draft.is_some();
    let after = if initial {
        job.entry.edits.clone()
    } else {
        let Some(edit) = job.candidates.visible().and_then(|v| v.metadata()).and_then(Option::as_ref)
            else { return Ok(()); };
        edit.after.clone()
    };
    if world.get_resource::<crate::authoring::EditorAuthoringSession>().and_then(|session| session.draft.as_ref())
        .is_none_or(|draft| draft.scene_id != job.entry.object.scene_id
            || draft.source_glb_edits.verify_current(&after).is_err()) { return Ok(()); }
    if initial && job.candidates.visible().is_none() {
        let Some(loading) = job.candidates.loading().filter(|loading| loading.ready()) else { return Ok(()); };
        if !loading.verified(world, &wrapped.surfaces, false) { return Err("场景草稿候选已变化".into()); }
        job.candidates.publish(world, group)?;
    }
    let wrapped = job.wrapped.front().unwrap();
    let visible = job.candidates.visible().ok_or("已确认画面缺少候选")?;
    if !visible.verified(world, &wrapped.surfaces, true) { return Err("场景候选在写回前被接管".into()); }
    let swap = job.transfer.get_or_insert_with(|| wrapped.surfaces.swap());
    let node = &wrapped.proof.instance.node;
    let mut remaining = NODES_PER_FRAME;
    while swap.recorded() < swap.count() {
        if remaining == 0 { return Ok(()); }
        let index = wrapped.surfaces.primitive_index(swap.recorded()).ok_or("原图元索引不连续")?;
        let primitive = node.primitives.get(&index).ok_or("原图元索引已变化")?;
        let (mesh, bounds) = visible.geometry(index).ok_or("候选缺少图元")?;
        if !primitive.matches_wrapped(world, &wrapped.surfaces) { return Err("原图元已被其他操作修改".into()); }
        swap.record(world, primitive.entity, mesh, bounds)?;
        remaining -= 1;
    }
    if swap.applied() == 0 { swap.verify(world, false)?; }
    let count = swap.count();
    // 逐项借用原实体写权；任一回调失败时，退休流程先逆序回滚，再恢复原组。
    while job.transfer.as_ref().unwrap().applied() < count {
        if remaining == 0 { return Ok(()); }
        write_primitive(world, job)?;
        remaining -= 1;
    }
    group_watch::flush(world);
    job.transfer.as_mut().unwrap().verify(world, true)?;
    if !asset_proof_current(world, job)? { return Ok(()); }
    let wrapped = selected_surface(world, job).ok_or("交接期间场景实例已变化")?;
    let first = wrapped.proof.instance.node.primitives.values().next().ok_or("原图元已失效")?;
    let (entity, mesh) = (first.entity, first.mesh.clone());
    job.candidates.restore(world, group)?;
    mark_displayed(world, job, entity, mesh, &after)?;
    job.presented = Some(after);
    job.base_proof = false;
    world.resource_mut::<AuthoringRetirement>().push(job.transfer.take().unwrap());
    job.candidates.retire_visible();
    Ok(())
}

fn write_primitive(world: &mut World, job: &mut Job) -> Result<(), String> {
    let cursor = job.transfer.as_ref().unwrap().applied();
    let wrapped = job.wrapped.front().unwrap();
    let index = wrapped.surfaces.primitive_index(cursor).ok_or("原图元索引已变化")?;
    let primitive = wrapped.proof.instance.node.primitives.get(&index).ok_or("原图元已失效")?;
    let entity = primitive.entity;
    let compared = wrapped.proof.versions.front().map(|pair| pair.1).unwrap_or(primitive.mesh.id());
    if !displayed_watch_matches(job, index, primitive.mesh.id(), compared) {
        return Err("原图元显示监听已变化".into());
    }
    let (mesh, bounds) = job.candidates.visible().and_then(|candidate| candidate.geometry(index)).ok_or("候选图元已失效")?;
    let swap = job.transfer.as_mut().unwrap();
    with_owned_primitive_write(world, entity, |world| swap.apply(world, 1))?;
    let wrapped = job.wrapped.front_mut().unwrap();
    wrapped.proof.instance.node.primitives.get_mut(&index).unwrap().accept_written_mesh(world, &mesh, bounds)?;
    wrapped.proof.versions.pop_front();
    world.resource_mut::<MeshAssetVersions>().watch_group(job.asset_group, mesh.id());
    adopt_displayed_watch(world, job, index, mesh.id());
    Ok(())
}

/// 表面加载完成不等于显示；只在同一独占操作中复核身份后发布当前手势。
fn adopt_candidate(world: &mut World) {
    let projection = world.resource::<SceneProjection>();
    if projection.job.is_none() && projection.background_job.is_none() { return; }
    group_watch::flush(world);
    let requested = requested_candidate(world);
    let foreground = desired(world);
    if !foreground_busy(world) {
        world.resource_mut::<HierarchyWatch>().activate_background(true);
        world.resource_scope(|world, mut projection: Mut<SceneProjection>| {
            let Some(job) = projection.background_job.as_mut() else { return; };
            if foreground.as_ref().is_some_and(|entry| same_instance(entry, &job.entry)) { return; }
            if let Err(error) = transfer_step(world, job) {
                let old = std::mem::replace(&mut job.phase, Phase::Failed(error.clone()));
                world.resource_mut::<AuthoringRetirement>().push(old);
                if let Some(mut editor) = world.get_resource_mut::<crate::resources::SceneEditorState>() {
                    editor.status = format!("场景 GLB 后台画面交接失败：{error}");
                }
            }
        });
        world.resource_mut::<HierarchyWatch>().activate_background(false);
    }
    world.resource_scope(|world, mut projection: Mut<SceneProjection>| {
        let Some(job) = projection.job.as_mut() else { return; };
        if let Err(error) = transfer_step(world, job) {
            job.base_proof = false;
            job.visible_proof = None;
            let old = std::mem::replace(&mut job.phase, Phase::Failed(error.clone()));
            world.resource_mut::<AuthoringRetirement>().push(old);
            if let Some(mut editor) = world.get_resource_mut::<crate::resources::SceneEditorState>() {
                editor.status = format!("场景 GLB 画面交接失败：{error}");
            }
            return;
        }
        if job.transfer.is_some() { return; }
        let Some(wrapped) = selected_surface(world, job) else { return; };
        // 资产事件已收口。失效候选不能永久占着可见槽，也不能给下一次确认留下旧回执。
        if job.candidates.visible().is_some_and(|visible| !visible.verified(world, &wrapped.surfaces, true)) {
            job.visible_proof = None;
            fail_job(world, job, "场景可见候选已被其他操作修改".into());
            return;
        }
        let Some(identity) = requested.as_ref().filter(|identity| same_entry(&job.entry, &identity.entry)) else { return; };
        if job.candidates.retiring() { return; }
        if job.candidates.loading().is_none() {
            let base = &job.wrapped.front().expect("已核验当前表面").surfaces;
            if job.candidate_failed.as_ref().is_none_or(|(failed, _)| !failed.matches(identity))
                && let Some(Err(error)) = job.candidates.catch_up_positions(world, base, job.entry.node, identity.clone(),
                    |shown| shown.matches(identity))
            {
                job.candidate_failed = Some((identity.clone(), error));
            }
            return;
        }
        let Some(loading) = job.candidates.loading().filter(|candidate|
            candidate.ready() && candidate.identity().matches(identity)) else { return; };
        let group = wrapped.surfaces.group;
        let result = if loading.verified(world, &wrapped.surfaces, false) {
            job.candidates.publish(world, group)
        } else { Err("候选图元或来源在准备期间已变化".into()) };
        if let Err(error) = result {
            job.visible_proof = None;
            job.candidate_failed = Some((identity.clone(), error.clone()));
            job.candidates.retire_loading();
            if let Some(mut editor) = world.get_resource_mut::<crate::resources::SceneEditorState>() {
                editor.status = format!("场景 GLB 候选发布失败：{error}");
            }
        }
    });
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
        if !matches!(job.phase, Phase::Failed(_)) && (job.transfer.is_some() || job.presented.is_none() && job.draft.is_some()) { return; }
        let current = requested.as_ref().filter(|(identity, _)| same_entry(&job.entry, &identity.entry));
        let source_changed = job.wrapped.front().filter(|wrapped| wrapped.proof.instance.node.entity == job.entry.entity)
            .and_then(|wrapped| wrapped.proof.instance.node.primitives.values().next()
                .map(|primitive| !wrapped.surfaces.intact(world) || !primitive.matches_wrapped(world, &wrapped.surfaces)))
            .unwrap_or(false);
        if source_changed && !matches!(job.phase, Phase::Failed(_)) {
            // 原位改写不会触发生命周期观察器；立刻收回票据及仍归本事务的候选画面。
            job.visible_proof = None;
            if let Some(wrapped) = job.wrapped.front()
                && let Some(primitive) = wrapped.proof.instance.node.primitives.values().next() {
                let _ = restore_owned_candidate(world, &mut job.candidates, &wrapped.surfaces,
                    wrapped.proof.instance.node.entity, primitive.entity);
            }
            let error = "场景源图元在预览期间被其他操作修改".to_owned();
            let old = std::mem::replace(&mut job.phase, Phase::Failed(error.clone()));
            world.resource_mut::<AuthoringRetirement>().push(old);
            if let Some(mut editor) = world.get_resource_mut::<crate::resources::SceneEditorState>() {
                editor.status = format!("场景 GLB 画面校验未完成：{error}");
            }
        }
        let stale = job.candidates.loading().is_some_and(|candidate|
            current.is_none_or(|(identity, _)| !candidate.identity().matches(identity)));
        if stale && !job.candidates.retire_loading() { return; }
        if job.candidates.retiring() && !retire_candidate_step(world, job) { return; }
        if current.is_none() || matches!(job.phase, Phase::Failed(_)) {
            // 同步回执可能先于树选择换代；已提交画面不能在此间闪回磁盘版本。
            if matches!(job.phase, Phase::Failed(_)) || !retain_visible_for_commit(world, job) {
                if !retire_candidates(world, job) { return; }
            }
        }
        let Some((identity, input)) = current else { return; };
        if matches!(job.phase, Phase::Failed(_)) { return; }
        if job.candidate_failed.as_ref().is_some_and(|(failed, _)| failed.matches(identity))
            || job.candidate_unchanged.as_ref().is_some_and(|unchanged| unchanged.matches(identity)) { return; }
        if let Some(old) = job.candidate_failed.take() { world.resource_mut::<AuthoringRetirement>().push(old); }
        if let Some(old) = job.candidate_unchanged.take() { world.resource_mut::<AuthoringRetirement>().push(old); }
        // 手势只预览已认领的实例，确认后再通过原有广播更新同源实例。
        if !matches!(&job.phase, Phase::Compared(pending) if pending.is_empty())
            || job.wrapping.is_some() || job.wrapped.is_empty()
            || world.resource::<HierarchyWatch>().invalidated()
            || !roots_current(world, job)
            || !matches!(asset_proof_current(world, job), Ok(true))
        { return; }
        let wrapped = job.wrapped.front().expect("已核对所选实例");
        let node = &wrapped.proof.instance.node;
        if node.entity != job.entry.entity { return; }
        let Some(primitive) = node.primitives.values().next() else { return; };
        if !wrapped.proof.instance.root.matches(world, &job.entry.source.path)
            || !node.matches_pose(world, job.entry.node) || !primitive.matches_wrapped(world, &wrapped.surfaces)
        { return; }
        // 连续平移不为每个落点排一次完整 GLB 读写和加载。复用已核对的图元组，
        // 只给选中实例换私有顶点。确认时即使票据相同也要用完整的源事务替换临时显示。
        if job.candidates.visible().is_some_and(|visible| visible.identity().matches(identity)
            && (!visible.is_position_preview() || world.resource::<MeshEditState>().drag_positions().is_some())) { return; }
        let result = if let Some(result) = job.candidates.try_preview_positions(world, &wrapped.surfaces, job.entry.node, identity.clone()) {
            result
        } else {
            if job.candidates.loading().is_none() {
                let input = input.clone();
                let root = feathrise_editor_core::workspace_asset_root();
                let identity = identity.clone();
                job.candidates.start_with(|| {
                    let cancel = Arc::new(AtomicBool::new(false));
                    let task_cancel = cancel.clone();
                    let task = IoTaskPool::get().spawn(async move {
                        let Some(edit) = input.prepare(&root, task_cancel.clone()).await? else { return Ok(None); };
                        AsyncComputeTaskPool::get().spawn(async move {
                            if task_cancel.load(Ordering::Acquire) { return Err("场景网格候选已取消".into()); }
                            let version = edit.after.version(&input.source.path).ok_or("场景候选的来源已变化")?;
                            let prepared = candidate_asset::prepare(version.structure()?.as_ref(), input.node, false, &task_cancel)?;
                            Ok(Some((prepared, Some(edit))))
                        }).await
                    });
                    CandidateLifecycle::new_cancellable(identity, task, cancel)
                });
            }
            job.candidates.loading_mut().unwrap().advance(world, &wrapped.surfaces,
                job.entry.node, job.entry.entity, None, NODES_PER_FRAME)
        };
        match result {
            Ok(CandidateProgress::Pending | CandidateProgress::Ready) => {}
            Ok(CandidateProgress::Unchanged) => {
                // 无变化也要先回到已确认画面，不能让上一手势的可见候选冒充草稿。
                if job.candidates.visible().is_some() {
                    if !wrapped.surfaces.intact(world)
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
        // 这里只准备候选；发布与可见回执在传播阶段和下一次输入前分别核验。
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
    if let Some(transfer) = job.transfer.as_mut() {
        if matches!(transfer.rollback(world, NODES_PER_FRAME), Ok(false)) { return false; }
        world.resource_mut::<AuthoringRetirement>().push(job.transfer.take().unwrap());
    }
    job.candidates.cancel_loading();
    if !retire_candidate_step(world, job) { return false; }
    if job.candidates.loading().is_some() {
        job.candidates.retire_loading();
        return false;
    }
    if job.candidates.visible().is_some() {
        let Some(wrapped) = job.wrapped.front() else { return false; };
        let Some(primitive) = wrapped.proof.instance.node.primitives.values().next() else { return false; };
        let node = wrapped.proof.instance.node.entity;
        if restore_owned_candidate(world, &mut job.candidates, &wrapped.surfaces, node, primitive.entity).is_err() { return false; }
        job.candidates.retire_visible();
        return false;
    }
    true
}

/// 恢复画面可以先于退休槽空闲；重复调用只认领仍属于本次事务的两个组。
fn restore_owned_candidate<I: Send + Sync + 'static, M: Send + Sync + 'static>(world: &mut World,
    candidates: &mut CandidateSlot<I, M>, surfaces: &NodeSurfaces, node: Entity, primitive: Entity) -> Result<(), String> {
    let Some(visible) = candidates.visible() else { return Ok(()); };
    // 重载已销毁整棵旧树，直接交给候选回收流程。仍存活的节点继续核对组归属。
    if world.get_entity(node).is_err() { return Ok(()); }
    if surfaces.originals.len() == 1 && !owns_direct_surface(world, node, surfaces.group, primitive)
        && surfaces.primitive_group(world, primitive).is_none() {
        return Err("原表面或图元已被其他操作接管".into());
    }
    let group = visible.group().ok_or("候选表面已失效")?;
    if world.get::<NodeSurfaceCandidate>(group).is_some_and(|marker| marker.node == node)
        && world.get::<ChildOf>(group).map(ChildOf::parent) == Some(node)
        && world.get::<Transform>(group) == Some(&Transform::IDENTITY)
        && paired_visibility_matches(world, group, Visibility::Hidden)
        && paired_visibility_matches(world, surfaces.group, surfaces.display_visibility())
    { return Ok(()); }
    candidates.restore(world, surfaces.group)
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
        && world.get::<ChildOf>(group).map(ChildOf::parent) == Some(node) && paired_group_owned(world, group)
}

/// 在变换传播前按预算回滚并回收候选。候选归还后即可恢复原图元，换父完成前保留监听。
fn retire(world: &mut World, mut job: Job) -> Option<Job> {
    job.cancel.store(true, Ordering::Release);
    if !retire_candidates(world, &mut job) { return Some(job); }
    restore_one(world, &mut job);
    if job.wrapping.is_some() || !job.wrapped.is_empty() { return Some(job); }
    stop_primitive_watch(world, &mut job);
    match &mut job.phase {
        Phase::Prepare(task) => {
            let Some(result) = check_ready(task) else { return Some(job); };
            world.resource_mut::<AuthoringRetirement>().push(result);
        }
        Phase::PrepareSource(task) => {
            let Some(result) = check_ready(task) else { return Some(job); };
            world.resource_mut::<AuthoringRetirement>().push(result);
        }
        _ => {}
    }
    let phase = std::mem::replace(&mut job.phase, Phase::Retiring);
    world.resource_mut::<AuthoringRetirement>().push(phase);
    for _ in 0..NODES_PER_FRAME {
        let Some(handle) = job.watched.pop_front() else { break; };
        world.resource_mut::<MeshAssetVersions>().unwatch_group(job.asset_group, handle);
    }
    if !job.watched.is_empty() { return Some(job); }
    for _ in 0..NODES_PER_FRAME {
        let Some((_, handle)) = job.displayed_watch.pop_first() else { break; };
        world.resource_mut::<MeshAssetVersions>().unwatch_group(job.asset_group, handle);
    }
    if !job.displayed_watch.is_empty() { return Some(job); }
    if let Some(mut check) = job.source_check.take() {
        check.clear_comparison(world, job.asset_group);
        let retired = check.asset.retire(world.resource::<EmbeddedAssetRegistry>());
        world.resource_mut::<AuthoringRetirement>().push(retired);
    }
    if let Some(source) = job.source_mesh.take() {
        if Arc::strong_count(&source.meshes) == 1 {
            world.resource_mut::<DisplayedIndex>().retiring_sources.push_back(source);
        }
    }
    world.resource_mut::<MeshAssetVersions>().retire_group(job.asset_group);
    if let Some(asset) = job.asset.take() {
        let retired = asset.retire(world.resource::<EmbeddedAssetRegistry>());
        world.resource_mut::<AuthoringRetirement>().push(retired);
    }
    if let Some(draft) = job.draft.take() {
        let retired = draft.asset.retire(world.resource::<EmbeddedAssetRegistry>());
        world.resource_mut::<AuthoringRetirement>().push((retired, draft.bounds));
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

/// 两个槽复用同一包装事务；每帧先推进用户操作，再推进其他实例。
fn wrap_step(world: &mut World) {
    let wanted = desired(world);
    let busy = foreground_busy(world);
    world.resource_scope(|world, mut projection: Mut<SceneProjection>| {
        if let Some(job) = projection.retiring.take() { projection.retiring = retire(world, job); }
        else if let Some(job) = projection.job.as_mut() {
            let current = wanted.as_ref().is_some_and(|entry| same_entry(&job.entry, entry));
            wrap_active(world, job, current);
        }
        world.resource_mut::<HierarchyWatch>().activate_background(true);
        if let Some(job) = projection.background_retiring.take() { projection.background_retiring = retire(world, job); }
        else if !busy && let Some(job) = projection.background_job.as_mut()
            && wanted.as_ref().is_none_or(|entry| !same_instance(entry, &job.entry)) {
            let current = refresh_display_entry(world, &mut job.entry);
            wrap_active(world, job, current);
        }
        world.resource_mut::<HierarchyWatch>().activate_background(false);
    });
}

fn wrap_active(world: &mut World, job: &mut Job, current: bool) {
    if matches!(job.phase, Phase::Failed(_)) {
        if job.candidates.loading().is_none() && job.candidates.visible().is_none()
            && !job.candidates.retiring() {
            stop_primitive_watch(world, job);
            restore_one(world, job);
        }
        return;
    }
    if matches!(job.phase, Phase::Prepare(_) | Phase::CheckSource
        | Phase::PrepareSource(_) | Phase::CompareSource | Phase::RetryComparison) { return; }
    if !current || world.resource::<HierarchyWatch>().invalidated() || !roots_current(world, job) { return; }
    let result = match asset_proof_current(world, job) {
        Ok(true) => wrap_one(world, job).and_then(|()| prepare_draft(world, job)),
        Ok(false) => return,
        // 资产事件收口后的 advance 统一决定已显示任务的重新校验，避免先报错并丢弃手势。
        Err(_) if job.presented.is_some() => return,
        Err(_) if can_retry_unpublished(job) => return,
        Err(error) => Err(error),
    };
    if let Err(error) = result { fail_job(world, job, error); }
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
        || !paired_visibility_matches(world, group, current.surfaces.display_visibility())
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
            if job.draft.is_none() && world.get_resource::<crate::authoring::EditorAuthoringSession>()
                .and_then(|session| session.draft.as_ref()).is_some_and(|draft|
                    draft.scene_id == job.entry.object.scene_id && draft.source_glb_edits.verify_current(&job.entry.edits).is_ok())
            {
                if world.get::<SceneDisplayedMesh>(job.entry.entity).is_some()
                    && let Some(primitive) = job.wrapped.front().and_then(|wrapped|
                        wrapped.proof.instance.node.primitives.values().next())
                {
                    mark_displayed(world, job, primitive.entity, primitive.mesh.clone(), &job.entry.edits)?;
                }
                job.presented = Some(job.entry.edits.clone());
            }
            return Ok(());
        };
        let (&index, primitive) = node.primitives.range(current.checked..).next().ok_or("原图元索引不完整")?;
        if current.surfaces.originals.get(&index) != Some(&primitive.entity)
            || !primitive.matches_wrapped(world, &current.surfaces) || primitive.mesh.id() != original
            || world.resource::<MeshAssetVersions>().pair(original, source) != Some(expected)
        { return Err("公共表面中的图元或来源版本已变化".into()); }
        current.checked_versions.push_back((original, source, expected));
        current.checked = index + 1;
    }
    Ok(())
}

/// 实例被前台选中、来源换代或根失效后，按最新草稿重新发现。
fn retry_background(world: &mut World, entry: &SceneNativeEntry) {
    let mut index = world.resource_mut::<DisplayedIndex>();
    index.scan = true;
    index.cursor = None;
    if let Some(group) = index.groups.get_mut(&(entry.source.path.clone(), entry.node)) {
        group.cursor = 0;
        group.complete = false;
    }
}

fn new_job(world: &mut World, entry: SceneNativeEntry) -> Option<Job> {
    let index = world.get_resource::<PlacementInstanceIndex>()?;
    let root_revision = index.root_revision(entry.root)?;
    let outer_activity_revision = index.outer_activity_revision(world, entry.root)?;
    let gate_ticket = world.get_resource::<ScenePlacementGateEpoch>()?.ticket();
    acquire_primitive_watch(world);
    let asset_group = world.resource_mut::<MeshAssetVersions>().new_group();
    let marker = displayed_marker(world, &entry);
    let source_mesh = marker.as_ref().map(|marker| marker.source_mesh.clone());
    let cancel = Arc::new(AtomicBool::new(false));
    Some(Job { phase: Phase::Prepare(prepare_sources(&entry, marker.map(|value| value.source), cancel.clone())), cancel, entry, root_revision,
        outer_activity_revision, gate_ticket,
        frozen: None, asset: None, draft: None, watched: LinkedList::new(), displayed_watch: BTreeMap::new(), transfer: None,
        source_mesh, source_check: None, asset_group, asset_barrier: None, primitive_count: None,
        wrapping: None, wrapped: LinkedList::new(), visual_watch: true,
        candidates: CandidateSlot::default(), candidate_failed: None, candidate_unchanged: None,
        visible_proof: None, presented: None, base_proof: false, base_waiting: false })
}

fn fail_job(world: &mut World, job: &mut Job, error: String) {
    if let Some(mut editor) = world.get_resource_mut::<crate::resources::SceneEditorState>() {
        editor.status = format!("场景 GLB 画面校验未完成：{error}");
    }
    let old = std::mem::replace(&mut job.phase, Phase::Failed(error));
    world.resource_mut::<AuthoringRetirement>().push(old);
}

fn advance_job(world: &mut World, job: &mut Job) {
    if world.resource::<HierarchyWatch>().invalidated() && !matches!(job.phase, Phase::Failed(_)) {
        fail_job(world, job, "场景实例层级或图元在准备期间发生变化".into());
    }
    if matches!(job.phase, Phase::Failed(_)) { return; }
    if job.wrapped.front().is_some_and(|wrapped| !wrapped.surfaces.intact(world)) {
        fail_job(world, job, "原图元在交接时已被接管".into());
        return;
    }
    // 完成准备、来源核对或实例扫描后可直接交给下一阶段。等待中的阶段不重复轮询。
    loop {
        let preparing = matches!(job.phase, Phase::Prepare(_));
        let checking = matches!(job.phase, Phase::CheckSource);
        let scanning = matches!(job.phase, Phase::Scan(_));
        if let Err(error) = step(world, job) { fail_job(world, job, error); break; }
        if !(preparing && matches!(job.phase, Phase::CheckSource)
            || checking && matches!(job.phase, Phase::Scan(_))
            || scanning && matches!(job.phase, Phase::Compare(_))) { break; }
    }
}

/// 无旧节点的恢复意图只随当前场景草稿存活；保存、撤销和场景换代均有界收口。
fn refresh_recovery_groups(world: &mut World) {
    let session = world.get_resource::<crate::authoring::EditorAuthoringSession>();
    let redo = session.is_some_and(|session| !session.redo.is_empty());
    let (scene, edits) = session.and_then(|session| session.draft.as_ref())
        .map_or((None, None), |draft| (Some(draft.scene_id.clone()), Some(draft.source_glb_edits.clone())));
    world.resource_scope(|world, mut index: Mut<DisplayedIndex>| {
        let same_edits = match (&index.recovery_edits, &edits) {
            (Some(old), Some(current)) => old.verify_current(current).is_ok(),
            (None, None) => true,
            _ => false,
        };
        if index.recovery_scene != scene || !same_edits || index.recovery_redo != redo {
            index.recovery_scene = scene.clone();
            index.recovery_redo = redo;
            if let Some(old) = std::mem::replace(&mut index.recovery_edits, edits.clone()) {
                world.resource_mut::<AuthoringRetirement>().push(old);
            }
            index.recovery_cursor = None;
            index.recovery_scan = true;
        }
        if !index.recovery_scan { return; }
        for _ in 0..16 {
            let next = match &index.recovery_cursor {
                Some(cursor) => index.groups.range((Excluded(cursor), Unbounded)).next().map(|(key, _)| key.clone()),
                None => index.groups.keys().next().cloned(),
            };
            let Some(key) = next else { index.recovery_cursor = None; index.recovery_scan = false; break; };
            index.recovery_cursor = Some(key.clone());
            let Some(group) = index.groups.get_mut(&key) else { continue; };
            if !group.owners.is_empty() { continue; }
            let current = scene.as_ref().filter(|scene| **scene == group.entry.object.scene_id)
                .and_then(|_| edits.as_ref()).and_then(|edits| edits.version(&key.0).map(|version| (edits, version)));
            let Some((edits, version)) = current else {
                // 所有旧节点已消失而用户恰好撤销到磁盘版。保留地址供重做发现，不留旧几何。
                if redo && scene.as_ref() == Some(&group.entry.object.scene_id) {
                    let old = std::mem::take(&mut group.entry.edits);
                    world.resource_mut::<AuthoringRetirement>().push(old);
                    continue;
                }
                if let Some(group) = index.groups.remove(&key) { world.resource_mut::<AuthoringRetirement>().push(group); }
                continue;
            };
            if !same_display_source(&group.entry, edits) || group.hash != version.content_hash {
                let old = std::mem::replace(&mut group.entry.edits, edits.clone());
                world.resource_mut::<AuthoringRetirement>().push(old);
                group.hash = version.content_hash.clone();
                group.entry.hash = group.hash.clone();
                group.revision = None; group.cursor = 0; group.complete = false;
            }
        }
    });
}

fn advance(world: &mut World) {
    refresh_recovery_groups(world);
    let wanted = desired(world);
    let busy = foreground_busy(world);
    // 传播前已完成回收的槽可以当帧继续，不在此重复推进未完成的回滚或解包。
    let may_scan = !busy && world.get_resource::<SceneProjection>().is_some_and(|projection|
        projection.background_job.is_none() && projection.background_retiring.is_none());
    let next = may_scan.then(|| next_background(world)).flatten();
    world.resource_scope(|world, mut projection: Mut<SceneProjection>| {
        let projection = &mut *projection; // 将各实际槽拆成独立字段借用，避免后台结果占住整份资源。
        world.resource_mut::<HierarchyWatch>().activate_background(true);
        if let Some(entry) = next
            && wanted.as_ref().is_none_or(|selected| !same_instance(&entry, selected))
            && projection.retiring.as_ref().is_none_or(|job| !same_instance(&entry, &job.entry))
        {
            projection.background_job = new_job(world, entry);
        }
        // 手势只暂停其他实例；真正换源或换根才撤回旧画面，避免每次拖动都从首个摆放重扫。
        if let Some(job) = projection.background_job.as_mut() {
            if wanted.as_ref().is_some_and(|selected| same_instance(&job.entry, selected))
                || !roots_current(world, job) || !refresh_display_entry(world, &mut job.entry)
            {
                retry_background(world, &job.entry);
                projection.background_retiring = projection.background_job.take();
            } else if !busy {
                advance_job(world, job);
                if matches!(job.phase, Phase::Failed(_)) || job.presented.as_ref().is_some_and(|edits|
                    same_display_source(&job.entry, edits) && selected_surface(world, job).is_some())
                {
                    projection.background_retiring = projection.background_job.take();
                }
            }
        }
        world.resource_mut::<HierarchyWatch>().activate_background(false);
        advance_foreground(world, projection, wanted);
    });
}

/// 前台持有用户的手势。切换目标时丢弃输入，仅校验失效时跨表面交接保留输入。
fn advance_foreground(world: &mut World, projection: &mut SceneProjection, wanted: Option<SceneNativeEntry>) {
    if projection.rechecking.as_ref().is_some_and(|previous|
        wanted.as_ref().is_none_or(|entry| !same_entry(previous, entry))) {
        projection.rechecking = None;
    }
    if projection.retiring.is_some() { return; }
    if let (Some(job), Some(entry)) = (projection.job.as_mut(), wanted.as_ref())
        && !same_entry(&job.entry, entry) && same_location(&job.entry, entry)
        && job.presented.as_ref().is_some_and(|edits| edits.verify_current(&entry.edits).is_ok())
    {
        // 已确认草稿继续使用同一实际表面，避免退出时闪回磁盘版本。
        let previous = std::mem::replace(&mut job.entry, entry.clone());
        job.base_proof = false;
        world.resource_mut::<AuthoringRetirement>().push(previous);
    }
    if let Some(job) = projection.job.as_ref() {
        let failed = matches!(job.phase, Phase::Failed(_));
        let history = !failed && world.get_resource::<crate::authoring::EditorAuthoringSession>()
            .and_then(|session| session.draft.as_ref()).is_some_and(|draft|
                draft.scene_id == job.entry.object.scene_id
                    && presented_history_rebuild(job.presented.as_ref(), &job.entry.edits, &draft.source_glb_edits));
        let same_target = !history && wanted.as_ref().is_some_and(|entry| same_entry(&job.entry, entry));
        let published = job.presented.is_some() && !failed;
        if !same_target || !roots_current(world, job) || published && asset_proof_current(world, job).is_err() {
            if retain_visible_for_commit(world, job) && selected_surface(world, job).is_some() { return; }
            // 活动门换代也可能来自其他实例。仅在对象、实际节点、变换和草稿都未变时
            // 保留手势，按已显示标记重比来源和草稿。新任务的真实校验失败仍会报告。
            if same_target && published { projection.rechecking = Some(job.entry.clone()); }
            projection.retiring = projection.job.take();
            return;
        }
    }
    if projection.job.is_none() && let Some(entry) = wanted {
        let background_owns = projection.background_retiring.as_ref().is_some_and(|job| same_instance(&entry, &job.entry))
            || projection.background_job.as_ref().is_some_and(|job| same_instance(&entry, &job.entry));
        if !background_owns { projection.job = new_job(world, entry); }
    }
    if let Some(job) = projection.job.as_mut() {
        advance_job(world, job);
        if job.presented.is_some() || matches!(job.phase, Phase::Failed(_)) {
            projection.rechecking = None;
        }
    }
}

/// 重新认领失效的磁盘来源，按预算逐片比较真实 Mesh 与重新加载的完整磁盘基线。
fn advance_source_check(world: &mut World, job: &mut Job, max_attributes: usize) -> Result<(), String> {
    let original = job.source_mesh.as_ref().ok_or("场景原始来源网格已失效")?;
    let check = job.source_check.as_mut().ok_or("场景原始来源比较任务已失效")?;
    if !check.asset.upload_step(world)? { return Ok(()); }
    let (&index, source) = original.meshes.range(check.next..).next().ok_or("场景来源图元缺失")?;
    let source = source.clone();
    let Some((count, baseline)) = check.asset.primitive(world, job.entry.node, index)? else { return Ok(()); };
    if Some(count) != job.primitive_count { return Err("场景原始来源图元数量已变化".into()); }
    let Some(tick) = world.get_resource_ref::<Assets<Mesh>>().map(|meshes| meshes.last_changed()) else { return Ok(()); };
    if !world.resource::<MeshAssetVersions>().caught_up(tick) { return Ok(()); }
    let version = world.resource::<MeshAssetVersions>().group_version(original.group).ok_or("场景来源监听已失效")?;
    // 新基线登记和上一批的回收也会改变资产版本。屏障换代后撤销整批进度，
    // 仍从首个真实图元重比磁盘基线，不能沿用之前通过的部分或直接判定文件已变化。
    if check.version.replace(version).is_some_and(|previous| previous != version) {
        check.clear_comparison(world, job.asset_group);
        check.next = 0;
        return Ok(());
    }
    if check.comparison.is_none() {
        if world.resource::<Assets<Mesh>>().get(&source).is_none() {
            return Err("场景原始来源网格已移除，等待实例重新加载".into());
        }
        if world.resource::<Assets<Mesh>>().get(&baseline).is_none() { return Ok(()); }
        world.resource_mut::<MeshAssetVersions>().watch_group(job.asset_group, baseline.id());
        let expected = world.resource::<MeshAssetVersions>().pair(source.id(), baseline.id());
        let Some(expected) = expected else {
            world.resource_mut::<MeshAssetVersions>().unwatch_group(job.asset_group, baseline.id());
            return Ok(());
        };
        let proof = {
            let meshes = world.resource::<Assets<Mesh>>();
            MeshEquivalence::begin(meshes.get(&source).unwrap(), meshes.get(&baseline).unwrap(), expected, max_attributes)
        };
        let proof = match proof {
            Ok(proof) => proof,
            Err(error) => {
                world.resource_mut::<MeshAssetVersions>().unwatch_group(job.asset_group, baseline.id());
                return Err(format!("场景原始来源与磁盘基线不同：{error}"));
            }
        };
        check.comparison = Some(SourceComparison { mesh: baseline, expected, proof });
    }
    let comparison = check.comparison.as_mut().expect("已建立原始来源比较");
    if advance_source_comparison(world, &source, comparison, BYTES_PER_FRAME)?.is_none() { return Ok(()); }
    check.clear_comparison(world, job.asset_group);
    check.next = index + 1;
    if original.meshes.range(check.next..).next().is_some() { return Ok(()); }
    let source = job.source_mesh.as_mut().unwrap();
    source.version = version;
    source.baseline_hash = job.frozen.as_ref().ok_or("场景磁盘基线已失效")?.baseline_hash.clone();
    let check = job.source_check.take().unwrap();
    let retired = check.asset.retire(world.resource::<EmbeddedAssetRegistry>());
    world.resource_mut::<AuthoringRetirement>().push(retired);
    let index = world.resource::<PlacementInstanceIndex>();
    let count = job.primitive_count.ok_or("场景候选图元数量已失效")?;
    job.phase = Phase::Scan(InstanceBatch::new(world, index, &job.entry, count)?);
    Ok(())
}

/// 比较期间继续核对两个资产和全局事件屏障；只交出整份已完成的新来源版本。
fn advance_source_comparison(world: &World, source: &Handle<Mesh>, comparison: &mut SourceComparison,
    budget: usize) -> Result<Option<MeshVersions>, String> {
    let Some(meshes) = world.get_resource_ref::<Assets<Mesh>>() else { return Ok(None); };
    let versions = world.resource::<MeshAssetVersions>();
    if !versions.caught_up(meshes.last_changed()) { return Ok(None); }
    let current = versions.pair(source.id(), comparison.mesh.id()).ok_or("场景原始来源比较版本已失效")?;
    if current != comparison.expected { return Err("场景原始来源在重新比较期间变化".into()); }
    let original = meshes.get(source).ok_or("场景原始来源网格已移除")?;
    let baseline = meshes.get(&comparison.mesh).ok_or("场景磁盘基线网格已移除")?;
    if !comparison.proof.advance(original, baseline, current, budget)? { return Ok(None); }
    versions.pair(source.id(), source.id()).map(Some).ok_or_else(|| "场景原始来源版本已失效".into())
}

/// 小图元共用当前帧剩余的字节与项数。尚未加载、资产未收口或比较未完成时保留游标。
fn compare_ready_primitives(count: usize, mut compare: impl FnMut(&mut usize) -> Result<bool, String>) -> Result<(), String> {
    let mut bytes = BYTES_PER_FRAME;
    for _ in 0..count.min(NODES_PER_FRAME) {
        if bytes == 0 || !compare(&mut bytes)? { break; }
    }
    Ok(())
}

fn step(world: &mut World, job: &mut Job) -> Result<(), String> {
    // 旧来源票据失效后只允许准备和比较磁盘基线，绝不能用它发布交互画面。
    let preparing_source = matches!(job.phase, Phase::Prepare(_) | Phase::CheckSource
        | Phase::PrepareSource(_) | Phase::CompareSource | Phase::RetryComparison);
    if !preparing_source { match asset_proof_current(world, job) {
        Ok(true) => {}
        Ok(false) => return Ok(()),
        Err(error) => {
            // 【功能设计】旧比较尚未接管画面时，只撤销整批证据并复用已加载候选。
            // 重新扫描后仍会比较真实原网格；若来源确实不同，不能把旧结果当成成功。
            if !can_retry_unpublished(job) {
                return Err(error);
            }
            let old = std::mem::replace(&mut job.phase, Phase::RetryComparison);
            job.asset_barrier = None;
            let watch = world.resource_mut::<HierarchyWatch>().retire();
            world.resource_mut::<AuthoringRetirement>().push((old, watch));
            return Ok(());
        }
    }}
    if matches!(job.phase, Phase::CompareSource) {
        let Some(limit) = world.get_resource::<RenderDevice>().map(|device| device.limits().max_vertex_attributes) else { return Ok(()); };
        return advance_source_check(world, job, limit as usize);
    }
    match &mut job.phase {
        Phase::Prepare(task) => {
            let Some(prepared) = check_ready(task) else { return Ok(()); };
            let PreparedSources { frozen, desired_hash, baseline, draft } = prepared?;
            if job.entry.hash.is_empty() { job.entry.hash = desired_hash; }
            job.frozen = Some(frozen);
            let count = baseline.bounds.len();
            job.primitive_count = Some(count);
            job.asset = Some(baseline.asset);
            job.draft = draft.map(|draft| DraftNodeAsset {
                asset: draft.asset, bounds: Arc::new(draft.bounds), checked: 0,
            });
            job.phase = Phase::CheckSource;
            world.resource_mut::<AuthoringRetirement>().push(baseline.bounds);
        }
        Phase::CheckSource => {
            if !job.asset.as_mut().ok_or("缺少原始节点图元")?.upload_step(world)? { return Ok(()); }
            if let Some(draft) = job.draft.as_mut() && !draft.asset.upload_step(world)? { return Ok(()); }
            let frozen = job.frozen.as_ref().ok_or("场景磁盘基线已失效")?;
            let baseline_changed = source_baseline_changed(job.source_mesh.as_ref(), &frozen.baseline_hash);
            match (baseline_changed, source_proof_current(world, job.source_mesh.as_ref())) {
                (_, Ok(false)) => return Ok(()),
                (false, Ok(true)) => {
                    let index = world.resource::<PlacementInstanceIndex>();
                    let count = job.primitive_count.ok_or("场景候选图元数量已失效")?;
                    job.phase = Phase::Scan(InstanceBatch::new(world, index, &job.entry, count)?);
                }
                _ => {
                    let frozen = job.frozen.as_ref().ok_or("场景磁盘基线已失效")?;
                    let bytes = frozen.baseline_bytes.clone();
                    let external = frozen.baseline_external.clone();
                    let node = job.entry.node;
                    // 保存后的重验必须读取磁盘原版，不能用旧草稿显示资产冒充来源。
                    let cancel = job.cancel.clone();
                    job.phase = Phase::PrepareSource(AsyncComputeTaskPool::get().spawn(async move {
                        candidate_asset::prepare(&external.open_structure(&bytes)?, node, false, &cancel)
                    }));
                }
            }
        }
        Phase::PrepareSource(task) => {
            let Some(prepared) = check_ready(task) else { return Ok(()); };
            let prepared = prepared?;
            let asset = prepared.asset;
            world.resource_mut::<AuthoringRetirement>().push(prepared.bounds);
            job.source_check = Some(SourceCheck { asset, next: 0, version: None, comparison: None });
            job.phase = Phase::CompareSource;
        }
        Phase::Scan(scan) => {
            if let Some(draft) = job.draft.as_mut() {
                // 一份候选服务同节点实例；图元都真正加载后才继续认领场景画面。
                for _ in 0..NODES_PER_FRAME {
                    if draft.checked == draft.bounds.len() { break; }
                    let Some((count, _)) = draft.asset.primitive(world, job.entry.node, draft.checked)? else { return Ok(()); };
                    if count != draft.bounds.len() { return Err("已加载的场景草稿图元数量发生变化".into()); }
                    draft.checked += 1;
                }
                if draft.checked != draft.bounds.len() { return Ok(()); }
            }
            if let Some(nodes) = scan.advance(world, NODES_PER_FRAME)? {
                job.phase = Phase::Compare(Comparison { pending: nodes, current: None, complete: LinkedList::new() });
            }
        }
        Phase::RetryComparison => {
            for _ in 0..NODES_PER_FRAME {
                let Some(handle) = job.watched.pop_front() else { break; };
                world.resource_mut::<MeshAssetVersions>().unwatch_group(job.asset_group, handle);
            }
            if job.watched.is_empty() {
                // 扫描或草稿比较期间，真实来源也可能再次换代。须重新核对原版，
                // 不能只重扫当前显示的草稿，或让失效证明挡住监听的释放。
                if source_proof_current(world, job.source_mesh.as_ref()).is_err() {
                    job.phase = Phase::CheckSource;
                    return Ok(());
                }
                let index = world.resource::<PlacementInstanceIndex>();
                let count = job.primitive_count.ok_or("场景候选图元数量已失效")?;
                job.phase = Phase::Scan(InstanceBatch::new(world, index, &job.entry, count)?);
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
            let candidate = job.asset.as_ref().ok_or("场景网格候选已失效")?;
            let Some(tick) = world.get_resource_ref::<Assets<Mesh>>().map(|meshes| meshes.last_changed()) else { return Ok(()); };
            if !world.resource::<MeshAssetVersions>().caught_up(tick) { return Ok(()); }
            let count = current.instance.node.primitives.len();
            compare_ready_primitives(count - current.versions.len(), |bytes| {
                let (&index, primitive) = current.instance.node.primitives.range(current.next_primitive..).next()
                    .ok_or("场景网格缺少待比较的图元")?;
                if !primitive.matches(world, current.instance.node.entity) {
                    return Err("场景图元、材质或姿态在比较期间变化".into());
                }
                let Some((count, mesh)) = candidate.primitive(world, job.entry.node, index)? else { return Ok(false); };
                if count != current.instance.node.source_primitive_count { return Err("候选图元数量已变化".into()); }
                if current.proof.is_none() {
                    let original = primitive.mesh.id();
                    let source = mesh.id();
                    if current.pending_mesh.is_none() {
                        let mut versions = world.resource_mut::<MeshAssetVersions>();
                        versions.watch_group_caught_up(job.asset_group, &[original, source], tick)
                            .ok_or("场景网格资产尚未收口")?;
                        // 共享来源缺少该图元时 capture 会拒绝接管，已登记的两个监听仍要随任务释放。
                        job.watched.extend([original, source]);
                        let originals = job.source_mesh.get_or_insert_with(|| SourceMesh::new(&mut versions,
                            job.frozen.as_ref().expect("比较前已冻结来源").baseline_hash.clone()));
                        originals.capture(&mut versions, index, &primitive.mesh)?;
                        current.pending_mesh = Some(mesh.clone());
                    } else if current.pending_mesh.as_ref().is_none_or(|previous| previous.id() != source) {
                        return Err("候选网格在准备期间发生变化".into());
                    }

                    let Some(versions) = world.resource::<MeshAssetVersions>().pair(original, source) else { return Ok(false); };
                    // 第一项开始后整组共享一个屏障；已完成项随后变化也必须撤销整批。
                    let group_version = world.resource::<MeshAssetVersions>().group_version(job.asset_group)
                        .ok_or("场景网格监听组已失效")?;
                    if job.asset_barrier.is_some_and(|expected| expected != group_version) {
                        return Err("已核验的场景网格在准备期间发生变化".into());
                    }
                    job.asset_barrier = Some(group_version);
                    let Some(max_attributes) = world.get_resource::<RenderDevice>().map(|device| device.limits().max_vertex_attributes as usize)
                        else { return Ok(false); };
                    let meshes = world.resource::<Assets<Mesh>>();
                    let (Some(a), Some(b)) = (meshes.get(original), meshes.get(source)) else { return Ok(false); };
                    current.proof = Some((MeshEquivalence::begin(a, b, versions, max_attributes)?, versions, mesh));
                } else if current.proof.as_ref().is_some_and(|(_, _, previous)| previous.id() != mesh.id()) {
                    return Err("候选网格在版本核验中发生变化".into());
                }
                let (proof, expected, source) = current.proof.as_mut().unwrap();
                let Some(versions) = world.resource::<MeshAssetVersions>().pair(primitive.mesh.id(), source.id()) else { return Ok(false); };
                if versions != *expected { return Err("场景图元在版本核验中发生变化".into()); }
                let meshes = world.resource::<Assets<Mesh>>();
                let (Some(a), Some(b)) = (meshes.get(&primitive.mesh), meshes.get(&*source)) else { return Ok(false); };
                if !proof.advance_budgeted(a, b, versions, bytes)? { return Ok(false); }
                current.versions.push_back((primitive.mesh.id(), source.id(), versions));
                current.proof = None;
                current.pending_mesh = None;
                current.next_primitive = index + 1;
                Ok(true)
            })?;
            if current.versions.len() == count {
                let done = comparison.current.take().unwrap();
                comparison.complete.push_back(ProvenNode { instance: done.instance, versions: done.versions });
                if comparison.pending.is_empty() {
                    job.phase = Phase::Compared(std::mem::take(&mut comparison.complete));
                }
            }
        }
        Phase::CompareSource => unreachable!("来源比较已在任务入口推进"),
        Phase::Compared(_) | Phase::Failed(_) | Phase::Retiring => {}
    }
    Ok(())
}

#[cfg(test)]
#[path = "projection_source_tests.rs"]
mod source_tests;
#[cfg(test)]
#[path = "reload_baseline_tests.rs"]
mod reload_baseline_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weight_and_scene_share_observers_without_retiring_each_others_ticket() {
        use bevy::ecs::entity_disabling::Disabled;

        let mut world = World::new();
        install_hierarchy_watch_for_tests(&mut world);
        acquire_primitive_watch(&mut world); // 场景前台已在使用观察器。
        let observers = world.resource::<PrimitiveWatchOwners>().observers.unwrap();
        let first = begin_weight_hierarchy_watch(&mut world).unwrap();
        assert_eq!(world.resource::<PrimitiveWatchOwners>().users, 2);
        assert!(begin_weight_hierarchy_watch(&mut world).is_none());
        let root = world.spawn_empty().id();
        assert!(world.resource_mut::<HierarchyWatch>().watch_weight_ancestor(first, root));
        world.entity_mut(root).insert(Disabled);
        assert!(!world.resource::<HierarchyWatch>().weight_current(first));
        assert!(end_weight_hierarchy_watch(&mut world, first));
        assert_eq!(world.resource::<PrimitiveWatchOwners>().users, 1);
        assert!(observers.into_iter().all(|observer| world.get_entity(observer).is_ok()));

        let next = begin_weight_hierarchy_watch(&mut world).unwrap();
        assert_ne!(first, next);
        assert!(!end_weight_hierarchy_watch(&mut world, first), "迟到的旧票据不能释放当前观察器");
        assert!(world.resource::<HierarchyWatch>().weight_current(next));
        assert!(end_weight_hierarchy_watch(&mut world, next));
        release_primitive_watch(&mut world);
        assert_eq!(world.resource::<PrimitiveWatchOwners>().users, 0);
        assert!(observers.into_iter().all(|observer| world.get_entity(observer).is_err()));
    }

    #[derive(Resource)]
    struct ScheduledRetry { job: Job, observed_stale: bool }

    #[derive(Resource, Default)]
    struct ScheduledAssetWrite {
        candidate: bool,
        changed: Vec<Handle<Mesh>>,
        retained: Option<Handle<Mesh>>,
        observed_wait: bool,
    }

    fn scheduled_preupdate_write(mut write: Option<ResMut<ScheduledAssetWrite>>, mut meshes: ResMut<Assets<Mesh>>) {
        let Some(write) = write.as_mut() else { return; };
        if std::mem::take(&mut write.candidate) {
            // 模拟异步候选加载在 PreUpdate 真实写入 Assets<Mesh>，而非直接改等待标记。
            write.retained = Some(meshes.add(Mesh::from(Cuboid::default())));
        }
        for handle in std::mem::take(&mut write.changed) {
            meshes.get_mut(&handle).unwrap().insert_attribute(
                Mesh::ATTRIBUTE_POSITION, vec![[2.0, 0.0, 0.0]; 24]);
        }
    }

    fn scheduled_asset_wait_probe(world: &mut World) {
        let Some(job) = world.get_resource::<ScheduledRetry>() else { return; };
        let waiting = matches!(asset_proof_current(world, &job.job), Ok(false));
        if let Some(mut write) = world.get_resource_mut::<ScheduledAssetWrite>() {
            write.observed_wait = waiting;
        }
    }

    fn scheduled_wrap(world: &mut World) {
        if !world.contains_resource::<ScheduledRetry>() { return; }
        world.resource_scope(|world, mut scheduled: Mut<ScheduledRetry>| {
            scheduled.observed_stale = roots_current(world, &scheduled.job)
                && asset_proof_current(world, &scheduled.job).is_err();
            wrap_active(world, &mut scheduled.job, true);
        });
    }

    fn scheduled_advance(world: &mut World) {
        if !world.contains_resource::<ScheduledRetry>() { return; }
        world.resource_scope(|world, mut scheduled: Mut<ScheduledRetry>| advance_job(world, &mut scheduled.job));
    }

    #[test]
    fn real_asset_change_discards_old_comparison_and_rechecks_from_scan() {
        use bevy::asset::{AssetApp, AssetEventSystems};
        use crate::{authoring::{EditorAuthoringSession, source_glbs::SourceGlbTarget},
            ui::{placement_water::register_placement_instance_root,
                scene_context_menu::{SceneObjectKey, SceneObjectTarget}},
            viewport::placement_move::interaction_tests as fixture};

        let (mut app, _, _) = fixture::app();
        app.init_asset::<Mesh>().init_resource::<MeshAssetVersions>().init_resource::<HierarchyWatch>()
            .init_resource::<AuthoringRetirement>().init_resource::<ScenePlacementGateEpoch>()
            .add_observer(register_placement_instance_root)
            .add_systems(PreUpdate, scheduled_preupdate_write)
            .add_systems(Update, scheduled_asset_wait_probe)
            .add_systems(PostUpdate, mesh_asset_versions::before_flush.before(AssetEventSystems))
            .add_systems(PostUpdate, mesh_asset_versions::collect.after(AssetEventSystems))
            // 同帧先执行包装入口，再推进任务；真实事件收口后仍不能提前把准备态标记为失败。
            .add_systems(PostUpdate, (scheduled_wrap, scheduled_advance).chain().after(mesh_asset_versions::collect));
        let session = app.world().resource::<EditorAuthoringSession>();
        let draft = session.draft.as_ref().unwrap();
        let scene = draft.scene_id.clone();
        let edits = draft.source_glb_edits.clone();
        let revision = session.revision;
        let mut record = fixture::record();
        record.id = "retry-source".into();
        record.asset_path = "gltf/retry-source.glb".into();
        let root = app.world_mut().spawn(feathrise_scene::ScenePlacementInstance::new(&scene, &record)).id();
        let entry = SceneNativeEntry {
            object: SceneObjectTarget { scene_id: scene, revision,
                key: SceneObjectKey::Placement { index: 0, id: record.id.clone(), mesh: None },
                name: "网格".into(), hidden: false, locked: false, copyable: true },
            source: SourceGlbTarget { path: record.asset_path.clone(), node: None, world: Mat4::IDENTITY },
            edits, hash: "baseline".into(), root, node: 0, entity: root, world: Mat4::IDENTITY,
        };
        let (a, b) = {
            let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
            (meshes.add(Cuboid::default()), meshes.add(Cuboid::default()))
        };
        app.update(); // 真实 AssetEventSystems 发布初次加载，之后才开始监听比较。
        let index = app.world().resource::<PlacementInstanceIndex>();
        let root_revision = index.root_revision(root).unwrap();
        let outer_activity_revision = index.outer_activity_revision(app.world(), root).unwrap();
        let gate_ticket = app.world().resource::<ScenePlacementGateEpoch>().ticket();
        let asset_group = {
            let mut versions = app.world_mut().resource_mut::<MeshAssetVersions>();
            let group = versions.new_group();
            versions.watch_group(group, a.id()); versions.watch_group(group, b.id());
            group
        };
        let first_group = app.world().resource::<MeshAssetVersions>().group_version(asset_group).unwrap();
        let job = Job { entry: entry.clone(), root_revision, outer_activity_revision, cancel: Arc::default(),
            gate_ticket,
            phase: Phase::Compare(Comparison { pending: LinkedList::new(),
                current: None, complete: LinkedList::new() }),
            frozen: None, asset: None, draft: None, watched: LinkedList::from([a.id(), b.id()]),
            displayed_watch: BTreeMap::new(), transfer: None, source_mesh: None, source_check: None, asset_group, asset_barrier: Some(first_group), primitive_count: Some(1),
            wrapping: None, wrapped: LinkedList::new(), visual_watch: false,
            candidates: CandidateSlot::default(), candidate_failed: None, candidate_unchanged: None,
            visible_proof: None, presented: None, base_proof: false, base_waiting: false };

        // 候选加载只能短暂阻止认领，事件收口后无关来源不应撤销旧比较。
        app.insert_resource(ScheduledAssetWrite { candidate: true, ..default() });
        app.insert_resource(ScheduledRetry { job, observed_stale: false });
        app.update();
        let probe = app.world_mut().remove_resource::<ScheduledAssetWrite>().unwrap();
        assert!(probe.observed_wait, "输入阶段必须看到实际资源待收口，而不是沿用旧票据");
        let scheduled = app.world_mut().remove_resource::<ScheduledRetry>().unwrap();
        assert!(!scheduled.observed_stale);
        let mut job = scheduled.job;
        assert!(matches!(asset_proof_current(app.world(), &job), Ok(true)));
        {
            let mut versions = app.world_mut().resource_mut::<MeshAssetVersions>();
            let mut source = SourceMesh::new(&mut versions, "baseline".into());
            source.capture(&mut versions, 0, &a).unwrap();
            job.source_mesh = Some(source);
        }

        // 模拟连续确认的正式监听交接：旧候选仍被公共槽持有时回收，当前组也不能受影响。
        let (old_display, new_display) = {
            let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
            (meshes.add(Cuboid::default()), meshes.add(Cuboid::default()))
        };
        app.update();
        {
            let mut versions = app.world_mut().resource_mut::<MeshAssetVersions>();
            versions.watch(old_display.id());
            versions.watch_group(asset_group, old_display.id());
        }
        assert!(displayed_watch_matches(&job, 0, a.id(), b.id()));
        adopt_displayed_watch(app.world_mut(), &mut job, 0, old_display.id());
        assert!(job.watched.is_empty());
        let old_comparison = app.world_mut().resource_mut::<Assets<Mesh>>().remove(b.id()).unwrap();
        app.update(); // 只退休临时冻结副本；真实原始来源仍有独立监听。
        assert!(matches!(asset_proof_current(app.world(), &job), Ok(true)));
        app.world_mut().resource_mut::<Assets<Mesh>>().insert(b.id(), old_comparison).unwrap();
        app.update();
        app.world_mut().resource_mut::<MeshAssetVersions>().watch_group(asset_group, new_display.id());
        assert!(displayed_watch_matches(&job, 0, old_display.id(), b.id()));
        adopt_displayed_watch(app.world_mut(), &mut job, 0, new_display.id());
        assert!(app.world_mut().resource_mut::<Assets<Mesh>>().remove(old_display.id()).is_some());
        app.update();
        assert!(matches!(asset_proof_current(app.world(), &job), Ok(true)));
        let mut versions = app.world_mut().resource_mut::<MeshAssetVersions>();
        versions.unwatch(old_display.id());
        versions.unwatch_group(asset_group, job.displayed_watch.remove(&0).unwrap());
        assert!(job.source_mesh.take().unwrap().retire(&mut versions));
        versions.watch_group(asset_group, a.id());
        versions.watch_group(asset_group, b.id());
        drop(versions);
        job.watched = LinkedList::from([a.id(), b.id()]);
        app.update(); // 最后一份旧监听已释放，新一批必须重新经过资产事件收口。
        let versions = app.world().resource::<MeshAssetVersions>().pair(a.id(), b.id()).unwrap();
        let meshes = app.world().resource::<Assets<Mesh>>();
        let mut proof = MeshEquivalence::begin(meshes.get(&a).unwrap(), meshes.get(&b).unwrap(), versions, 16).unwrap();
        assert!(!proof.advance(meshes.get(&a).unwrap(), meshes.get(&b).unwrap(), versions, 4).unwrap());

        // 原图元、比较来源和新显示允许共用句柄；每次交接只释放自己的引用。
        for alias in 0..5 {
            let (one, two, three) = {
                let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
                (meshes.add(Cuboid::default()), meshes.add(Cuboid::default()), meshes.add(Cuboid::default()))
            };
            app.update();
            let (original, compared, display) = match alias {
                0 => (&one, &two, &three),
                1 => (&one, &one, &three),
                2 => (&one, &two, &one),
                3 => (&one, &two, &two),
                _ => (&one, &one, &one),
            };
            let group = {
                let mut versions = app.world_mut().resource_mut::<MeshAssetVersions>();
                let group = versions.new_group();
                versions.watch_group(group, original.id());
                versions.watch_group(group, compared.id());
                versions.watch_group(group, display.id());
                group
            };
            let expected = app.world().resource::<MeshAssetVersions>().group_version(group).unwrap();
            let mut source = SourceMesh::new(&mut app.world_mut().resource_mut::<MeshAssetVersions>(), "baseline".into());
            source.capture(&mut app.world_mut().resource_mut::<MeshAssetVersions>(), 0, original).unwrap();
            let mut promoted = Job { entry: entry.clone(), root_revision, outer_activity_revision, cancel: Arc::default(),
                gate_ticket: app.world().resource::<ScenePlacementGateEpoch>().ticket(),
                phase: Phase::Compared(LinkedList::new()), frozen: None, asset: None, draft: None,
                watched: LinkedList::from([original.id(), compared.id()]), displayed_watch: BTreeMap::new(), transfer: None,
                source_mesh: Some(source),
                source_check: None, asset_group: group, asset_barrier: Some(expected), primitive_count: Some(1),
                wrapping: None, wrapped: LinkedList::new(), visual_watch: false,
                candidates: CandidateSlot::default(), candidate_failed: None, candidate_unchanged: None,
                visible_proof: None, presented: None, base_proof: false, base_waiting: false };
            assert!(displayed_watch_matches(&promoted, 0, original.id(), compared.id()));
            adopt_displayed_watch(app.world_mut(), &mut promoted, 0, display.id());
            assert!(promoted.watched.is_empty());
            {
                let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
                if compared.id() != display.id() && compared.id() != original.id() {
                    assert!(meshes.remove(compared.id()).is_some());
                }
            }
            app.update();
            assert_eq!(app.world().resource::<MeshAssetVersions>().group_version(group), Some(expected));

            // 再确认一次相当于历史换代；旧显示退休不应影响新的当前来源。
            let replacement = app.world_mut().resource_mut::<Assets<Mesh>>().add(Cuboid::default());
            app.update();
            app.world_mut().resource_mut::<MeshAssetVersions>().watch_group(group, replacement.id());
            assert!(displayed_watch_matches(&promoted, 0, display.id(), compared.id()));
            adopt_displayed_watch(app.world_mut(), &mut promoted, 0, replacement.id());
            if display.id() != original.id() {
                assert!(app.world_mut().resource_mut::<Assets<Mesh>>().remove(display.id()).is_some());
            }
            app.update();
            assert_eq!(app.world().resource::<MeshAssetVersions>().group_version(group), Some(expected));
            assert!(matches!(source_proof_current(app.world(), promoted.source_mesh.as_ref()), Ok(true)));
            app.world_mut().resource_mut::<Assets<Mesh>>().get_mut(&replacement).unwrap()
                .insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[7.0, 0.0, 0.0]; 24]);
            app.update();
            assert_ne!(app.world().resource::<MeshAssetVersions>().group_version(group), Some(expected));
            assert!(matches!(source_proof_current(app.world(), promoted.source_mesh.as_ref()), Ok(true)));
            if alias % 2 == 0 {
                app.world_mut().resource_mut::<Assets<Mesh>>().get_mut(original).unwrap()
                    .insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[3.0, 0.0, 0.0]; 24]);
            } else {
                assert!(app.world_mut().resource_mut::<Assets<Mesh>>().remove(original.id()).is_some());
            }
            app.update(); // 已退出比较的真实来源 Modified/Removed 均必须撤销票据。
            assert!(source_proof_current(app.world(), promoted.source_mesh.as_ref()).is_err());
            let mut versions = app.world_mut().resource_mut::<MeshAssetVersions>();
            versions.unwatch_group(group, promoted.displayed_watch.remove(&0).unwrap());
            assert!(promoted.source_mesh.take().unwrap().retire(&mut versions));
            versions.retire_group(group);
        }

        // 同一真实调度下修改已监听的来源，收口后必须撤销旧比较而非继续等待。
        app.insert_resource(ScheduledAssetWrite { changed: vec![a.clone(), b.clone()], ..default() });
        app.insert_resource(ScheduledRetry { job, observed_stale: false });
        app.update();
        let probe = app.world_mut().remove_resource::<ScheduledAssetWrite>().unwrap();
        assert!(probe.observed_wait);
        let scheduled = app.world_mut().remove_resource::<ScheduledRetry>().unwrap();
        assert!(scheduled.observed_stale, "包装系统必须观察到来源有效但资产屏障已变化");
        let mut job = scheduled.job;
        let changed = app.world().resource::<MeshAssetVersions>().pair(a.id(), b.id()).unwrap();
        let meshes = app.world().resource::<Assets<Mesh>>();
        assert!(proof.advance(meshes.get(&a).unwrap(), meshes.get(&b).unwrap(), changed, 4).is_err());
        assert!(matches!(job.phase, Phase::RetryComparison));
        assert!(job.asset_barrier.is_none() && !job.base_proof);
        step(app.world_mut(), &mut job).unwrap();
        assert!(matches!(job.phase, Phase::Scan(_)) && job.watched.is_empty());
        assert!(app.world().resource::<MeshAssetVersions>().pair(a.id(), b.id()).is_none());

        // 重新监听后必须从头比较新的完整内容，不能恢复旧的半份证明。
        {
            let mut versions = app.world_mut().resource_mut::<MeshAssetVersions>();
            versions.watch_group(asset_group, a.id()); versions.watch_group(asset_group, b.id());
        }
        app.update(); // 重新监听不能复用上一批的收口票据。
        let second = app.world().resource::<MeshAssetVersions>().pair(a.id(), b.id()).unwrap();
        let meshes = app.world().resource::<Assets<Mesh>>();
        proof = MeshEquivalence::begin(meshes.get(&a).unwrap(), meshes.get(&b).unwrap(), second, 16).unwrap();
        while !proof.advance(meshes.get(&a).unwrap(), meshes.get(&b).unwrap(), second, 64).unwrap() {}

        // 每次资产继续变化都必须再次撤销来源屏障，不能发布这份上一帧的证明。
        for index in 0..3 {
            job.phase = if index == 1 { Phase::Compared(LinkedList::new()) } else {
                Phase::Compare(Comparison { pending: LinkedList::new(), current: None, complete: LinkedList::new() })
            };
            job.watched = LinkedList::from([a.id(), b.id()]);
            let previous = app.world().resource::<MeshAssetVersions>().group_version(asset_group).unwrap();
            job.asset_barrier = Some(previous);
            app.world_mut().resource_mut::<Assets<Mesh>>().get_mut(&a).unwrap()
                .insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[index as f32, 1.0, 0.0]; 24]);
            app.insert_resource(ScheduledRetry { job, observed_stale: false });
            app.update();
            let scheduled = app.world_mut().remove_resource::<ScheduledRetry>().unwrap();
            assert!(scheduled.observed_stale);
            job = scheduled.job;
            assert!(matches!(job.phase, Phase::RetryComparison) && !job.base_proof);
            step(app.world_mut(), &mut job).unwrap();
            assert!(matches!(job.phase, Phase::Scan(_)) && job.watched.is_empty());
            let mut versions = app.world_mut().resource_mut::<MeshAssetVersions>();
            versions.watch_group(asset_group, a.id()); versions.watch_group(asset_group, b.id());
        }
        // 已发布的草稿不能走准备阶段的重试路径，也不能丢掉画面所有权。
        let previous = app.world().resource::<MeshAssetVersions>().group_version(asset_group).unwrap();
        job.phase = Phase::Compared(LinkedList::new());
        job.presented = Some(entry.edits.clone());
        job.asset_barrier = Some(previous);
        app.world_mut().resource_mut::<Assets<Mesh>>().get_mut(&a).unwrap()
            .insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[9.0, 0.0, 0.0]; 24]);
        app.insert_resource(ScheduledRetry { job, observed_stale: false });
        app.update();
        let scheduled = app.world_mut().remove_resource::<ScheduledRetry>().unwrap();
        assert!(scheduled.observed_stale);
        assert!(matches!(scheduled.job.phase, Phase::Failed(_)) && scheduled.job.presented.is_some());
    }

    #[test]
    fn draft_node_preparation_tracks_changed_nodes_and_rejects_structural_versions() {
        use std::collections::BTreeSet;

        let geometry = SourceGlbGeometryProjection::Geometry { changed_nodes: Arc::new(BTreeSet::from([2, 5])) };
        assert!(!draft_changes_node(&SourceGlbGeometryProjection::default(), 2).unwrap());
        assert!(draft_changes_node(&geometry, 2).unwrap());
        assert!(draft_changes_node(&geometry, 5).unwrap());
        assert!(!draft_changes_node(&geometry, 3).unwrap());
        assert!(draft_changes_node(&SourceGlbGeometryProjection::NeedsReload, 2).is_err());
    }

    pub(super) fn compared_job(entity: Entity, asset_group: MeshWatchGroup) -> Job {
        use crate::{authoring::source_glbs::{SourceGlbEdits, SourceGlbTarget},
            ui::scene_context_menu::{SceneObjectKey, SceneObjectTarget}};
        let entry = SceneNativeEntry {
            object: SceneObjectTarget { scene_id: feathrise_scene_content::SceneId::parse("MAP-gesture").unwrap(),
                revision: 1, key: SceneObjectKey::Placement { index: 0, id: "a".into(), mesh: None },
                name: "对象".into(), hidden: false, locked: false, copyable: false },
            source: SourceGlbTarget { path: "gltf/a.glb".into(), node: None, world: Mat4::IDENTITY },
            edits: SourceGlbEdits::default(), hash: "version-a".into(), root: entity, node: 0,
            entity, world: Mat4::IDENTITY,
        };
        Job { entry, root_revision: 1, cancel: Arc::default(),
            outer_activity_revision: 0, gate_ticket: ScenePlacementGateEpoch::default().ticket(),
            phase: Phase::Compared(LinkedList::new()), frozen: None, asset: None, draft: None, watched: LinkedList::new(),
            displayed_watch: BTreeMap::new(), transfer: None, source_mesh: None, source_check: None, asset_group, asset_barrier: None, primitive_count: None,
            wrapping: None, wrapped: LinkedList::new(), visual_watch: false,
            candidates: CandidateSlot::default(), candidate_failed: None, candidate_unchanged: None,
            visible_proof: None, presented: None, base_proof: false, base_waiting: false }
    }

    #[test]
    fn background_retirement_uses_one_budget_and_releases_the_slot_before_propagation() {
        use bevy::{asset::{AssetApp, AssetPlugin}, gltf::Gltf};

        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default())).init_asset::<Gltf>()
            .init_resource::<MeshAssetVersions>().init_resource::<DisplayedIndex>();
        let world = app.world_mut();
        install_hierarchy_watch_for_tests(world);
        let node = world.spawn_empty().id();
        let group = world.spawn((NodeSurfaceCandidate { node }, Visibility::Hidden, ChildOf(node))).id();
        // 从父节点末尾定位候选组，第一帧的预算恰好只够扫描后面的无关兄弟。
        for _ in 0..NODES_PER_FRAME { world.spawn(ChildOf(node)); }
        let asset_group = world.resource_mut::<MeshAssetVersions>().new_group();
        let mut job = compared_job(node, asset_group);
        acquire_primitive_watch(world);
        job.visual_watch = true;
        let identity = SceneCandidateIdentity { entry: job.entry.clone(), ticket: 0 };
        let asset = MeshCandidateAsset::register(world.resource::<EmbeddedAssetRegistry>(), world.resource::<AssetServer>(), Vec::new());
        assert!(job.candidates.retire_owned(CandidateLifecycle::from_visible(identity, asset, group, node, None)).is_ok());
        world.insert_resource(SceneProjection { background_retiring: Some(job), ..default() });
        wrap_step(world);
        advance(world);
        assert!(world.get_entity(group).is_ok());
        assert_eq!(world.resource::<PrimitiveWatchOwners>().users, 1);
        wrap_step(world);
        assert!(world.resource::<SceneProjection>().background_retiring.is_none());
        assert_eq!(world.resource::<PrimitiveWatchOwners>().users, 0);
        assert!(world.resource::<MeshAssetVersions>().group_version(asset_group).is_none());
        assert!(world.get_entity(group).is_err());
        assert_eq!(world.get::<Children>(node).unwrap().len(), NODES_PER_FRAME);
    }

    #[test]
    fn rechecking_keeps_only_the_same_input_without_authorizing_a_commit() {
        let mut world = World::new();
        let mut job = compared_job(world.spawn_empty().id(), MeshAssetVersions::default().new_group());
        let entry = job.entry.clone();
        job.presented = Some(entry.edits.clone());
        job.base_proof = true;
        let mut projection = SceneProjection { job: Some(job), ..default() };
        // 旧根凭据不再可用，但同一实例仍在请求编辑。走真实交接逻辑撤回显示授权。
        advance_foreground(&mut world, &mut projection, Some(entry.clone()));
        assert!(projection.job.is_none() && projection.retiring.is_some());
        assert!(projection.waiting_for_assets(&entry));
        assert!(!projection.ready(&entry));
        assert!(projection.gesture_status(&entry, 1).is_none());
        let mut other = entry.clone();
        other.object.revision += 1;
        assert!(!projection.waiting_for_assets(&other));
        other = entry.clone();
        other.root = Entity::from_raw_u32(2).unwrap();
        assert!(!projection.waiting_for_assets(&other));
        other = entry.clone();
        other.hash = "changed".into();
        assert!(!projection.waiting_for_assets(&other));
        advance_foreground(&mut world, &mut projection, Some(other));
        assert!(!projection.waiting_for_assets(&entry));
    }

    #[test]
    fn gesture_receipt_requires_the_exact_source_and_ticket() {
        let mut job = compared_job(Entity::from_raw_u32(1).unwrap(), MeshAssetVersions::default().new_group());
        let entry = job.entry.clone();
        let identity = SceneCandidateIdentity { entry: entry.clone(), ticket: 7 };
        job.candidate_unchanged = Some(identity.clone());
        let mut projection = SceneProjection { job: Some(job), ..default() };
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
        job.candidate_failed = Some((identity.clone(), "候选失效".into()));
        assert!(matches!(projection.gesture_status(&entry, 7), Some(ModelGestureStatus::Failed(error)) if error == "候选失效"));
        assert!(projection.gesture_status(&stale, 7).is_none());

        let job = projection.job.as_mut().unwrap();
        job.candidate_failed = None;
        job.visible_proof = Some(identity);
        assert!(matches!(projection.gesture_status(&entry, 7), Some(ModelGestureStatus::Visible)));
        assert!(projection.gesture_status(&entry, 8).is_none());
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

    #[test]
    fn source_visibility_takeover_restores_owned_surface_before_retirement() {
        use bevy::{asset::{AssetApp, AssetPlugin}, gltf::Gltf};

        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default())).init_asset::<Gltf>();
        let world = app.world_mut();
        let node = world.spawn_empty().id();
        let source = world.spawn((Mesh3d::default(), Visibility::Visible, ChildOf(node))).id();
        let mut surfaces = NodeSurfaces::begin_direct(world, node, source, 0).unwrap();
        assert!(surfaces.wrap_step(world).unwrap());
        assert_eq!(surfaces.display_visibility(), Visibility::Visible);
        let group = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY,
            Visibility::Hidden, ChildOf(node))).id();
        let asset = MeshCandidateAsset::register(world.resource::<EmbeddedAssetRegistry>(),
            world.resource::<AssetServer>(), Vec::new());
        let mut candidates = CandidateSlot::<(), ()>::default();
        assert!(candidates.start_with(|| CandidateLifecycle::from_visible_with((), asset, group, node,
            Visibility::Visible, ())));
        candidates.publish(world, surfaces.group).unwrap();
        assert_eq!(world.get::<Visibility>(surfaces.group), Some(&Visibility::Hidden));
        assert_eq!(world.get::<Visibility>(group), Some(&Visibility::Visible));
        let retiring_group = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY,
            Visibility::Hidden, ChildOf(node))).id();
        let retiring_asset = MeshCandidateAsset::register(world.resource::<EmbeddedAssetRegistry>(),
            world.resource::<AssetServer>(), Vec::new());
        assert!(candidates.retire_owned(CandidateLifecycle::from_visible_with((), retiring_asset,
            retiring_group, node, Visibility::Visible, ())).is_ok());
        assert!(candidates.retiring());

        // 外部原位接管图元后，原值保留且候选立即隐藏，不等待退休槽释放。
        *world.get_mut::<Visibility>(source).unwrap() = Visibility::Visible;
        assert!(surfaces.source_visibility(world, source).is_none());
        restore_owned_candidate(world, &mut candidates, &surfaces, node, source).unwrap();
        assert_eq!(world.get::<Visibility>(source), Some(&Visibility::Visible));
        assert_eq!(world.get::<Visibility>(surfaces.group), Some(&Visibility::Visible));
        assert_eq!(world.get::<Visibility>(group), Some(&Visibility::Hidden));
        restore_owned_candidate(world, &mut candidates, &surfaces, node, source).unwrap();

        let other = world.spawn_empty().id();
        world.entity_mut(group).insert(ChildOf(other));
        assert!(restore_owned_candidate(world, &mut candidates, &surfaces, node, source).is_err());
        assert_eq!(world.get::<ChildOf>(group).map(ChildOf::parent), Some(other));

        // 真正移除旧树后，已不存在的表面不能永久阻止后续候选退休。
        world.entity_mut(group).insert(ChildOf(node));
        world.despawn(node);
        assert!(world.get_entity(group).is_err());
        world.init_resource::<AuthoringRetirement>();
        world.init_resource::<MeshAssetVersions>();
        restore_owned_candidate(world, &mut candidates, &surfaces, node, source).unwrap();
        assert!(candidates.retire_step(world, 1).unwrap());
        assert!(candidates.retire_visible());
        assert!(candidates.retire_step(world, 1).unwrap());
        assert!(!candidates.retiring() && candidates.visible().is_none());
    }
}
