//! 独立 GLB 与内置配方的预览适配。公共图元和手势交接由 mesh_projection 执行。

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
pub(crate) mod instance_transition;
mod history;

use std::{collections::BTreeMap, sync::{Arc, atomic::{AtomicBool, Ordering}}};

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
    media::{AssetPreviewState, DisplayedModelDocument, DisplayedModelingBase, FailedModelingBase},
    resources::AnimationEditorState,
    types::EmbeddedPrimitive,
};

use crate::authoring::mesh_edit::MeshEditState;
use super::draft_projection;
use crate::ui::mesh_projection::{
    BUDGET, GeometrySwap, NodeSurfaceCandidate, NodeSurfaceGroup, NodeSurfaces, PrimitiveCopy,
    VisibilityPair, default_morph_matches, group_watch, mesh_asset_versions,
    mesh_equivalence, paired_group_owned, paired_visibility_matches, set_paired_visibility,
    candidate_asset::{self, MeshCandidateAsset, RetiredMeshCandidate},
    candidate_lifecycle::{CandidateLifecycle, CandidateProgress, CandidateSlot, Gesture, SurfaceProof},
};
#[cfg(test)]
use crate::ui::mesh_projection::CandidateSurface;
#[cfg(test)]
use feathrise_editor_mesh_projection::test_glb;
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
    placement_handoff: Option<Entity>,
    baseline: Option<Visible>,
    baseline_failed: bool,
    retired: Option<Retired>,
    retire_task: Option<Task<()>>,
    history: Option<history::History>,
    history_asset: Option<MeshCandidateAsset>,
    failed_document: Option<FailedVersion>,
}

impl SurfaceProjection {
    /// 内置配方核对活动实例，独立文件还要匹配工作台、根和加载代次。
    pub(crate) fn gesture(&self, candidate: &crate::authoring::mesh_edit::NativeSurfaceCandidate,
        owner: Option<&feathrise_editor_animation_model::resources::MeshGeometryTarget>) -> Gesture {
        self.slot.gesture(|request| {
            let Some((id, false)) = request else { return false; };
            Arc::ptr_eq(&id.document, &candidate.document) && id.node == candidate.node
                && id.entity == candidate.entity && id.world == candidate.world && id.ticket == candidate.ticket
                && match owner {
                    Some(owner) => id.root == owner.root && id.tab == owner.tab
                        && id.entity == owner.entity && id.generation == owner.generation,
                    None => id.root == id.entity && id.generation == id.root.to_bits(),
                }
        })
    }

    pub(crate) fn showing_gesture(&self) -> bool { self.slot.visible().is_some() }

    pub(super) fn quiescent(&self) -> bool {
        self.base.is_none() && self.slot.loading().is_none() && !self.slot.retiring()
            && !self.showing_gesture() && self.baseline.is_none()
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

pub(crate) fn install(app: &mut App) {
    app.init_resource::<SurfaceProjection>()
        .add_observer(report_gesture_failure)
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

/// 场景引用和文件共用一次失败通知，手势回执仍由各自文档的候选槽持有。
fn report_gesture_failure(event: On<crate::ui::mesh_projection::GestureFailed>,
    editor: Option<ResMut<crate::resources::SceneEditorState>>) {
    if let Some(mut editor) = editor { editor.status = format!("网格表面预览失败：{}", event.event().0); }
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

/// 输入前只采集本帧仍成立的来源证明。收回、重验和确认共用候选槽。
fn verify_visible(world: &mut World) {
    // 手势尚无候选时，输入也不能沿用上一帧的原件证明。
    if world.resource::<SurfaceProjection>().base.is_some() { group_watch::flush(world); }
    let current = world.resource::<SurfaceProjection>();
    let check = if world.get_resource::<MeshEditState>().is_some_and(MeshEditState::changing_document) {
        group_watch::Check::Authorize
    } else { group_watch::Check::Poll };
    // 笔触和 UV 松手没有几何手势候选，也必须等基础画面的资产事件收口。
    if current.base.as_ref().is_some_and(|base| base.builtin_ready(world) == Some(false))
        || current.history.is_none() && !matches!(visible_assets(world, current, check), Ok(true)) {
        world.resource_mut::<SurfaceProjection>().slot.invalidate_gesture();
        if let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() { preview.modeling_surface = None; }
        return;
    }
    let Some(candidate) = world.get_resource::<MeshEditState>().and_then(MeshEditState::native_surface_candidate) else { return; };
    let requested = identify(world, &candidate.document, candidate.node, candidate.entity, candidate.world, candidate.ticket);
    world.resource_scope(|world, mut surface: Mut<SurfaceProjection>| {
        let surface = &mut *surface;
        let identity = requested.filter(|id| !surface.baseline_failed
            && surface.identity.as_ref().is_some_and(|current| current.same_target(id))
            && world.get::<GlobalTransform>(id.entity).is_some_and(|pose| pose.to_matrix() == id.world)
            && default_morph_matches(id.document.morph_weights(id.node), world.get::<MorphWeights>(id.entity)))
            .map(|id| (id, false));
        let proof = surface.base.as_ref().filter(|_| identity.is_some()).map(|base| (base, &identity));
        // 失效画面由 prepare/adopt 负责恢复；输入阶段这里只撤回发布资格。
        let _ = surface.slot.verify_gesture(world, proof);
    });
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
    surface.slot.invalidate_gesture();
    if conflict && let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() {
        preview.status = "编辑期间表面组已被接管，已保留相关实体".into();
    }
}

fn show_original(world: &mut World, surface: &mut SurfaceProjection) {
    let conflict = restore_group_visibility(world, surface, false);
    surface.placement_handoff = None;
    release_modeling(world, surface);
    if conflict && let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() {
        preview.status = "编辑期间表面组已被接管，已保留相关实体".into();
    }
}

fn release_modeling(world: &mut World, surface: &mut SurfaceProjection) {
    surface.slot.invalidate_gesture();
    if let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() {
        preview.modeling_surface_active = false;
        preview.modeling_surface = None;
        preview.modeling_surface_failure = None;
    }
}

/// 配方首笔入栈后工具会立即转到新根，但直接网格还在后台构建。仅续显历史实际采用的完整手势。
pub(crate) fn handoff_placement(world: &mut World, owner: Entity, document: &Arc<AnimationDocument>) {
    world.try_resource_scope(|world, mut surface: Mut<SurfaceProjection>| {
        if surface.base.as_ref().is_some_and(NodeSurfaces::in_place)
            && surface.slot.visible().and_then(Visible::metadata).and_then(Option::as_ref)
                .is_some_and(|shown| Arc::ptr_eq(shown, document)) {
            surface.placement_handoff = Some(owner);
            release_modeling(world, &mut surface);
        }
    });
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

fn visible_assets(world: &World, surface: &SurfaceProjection, check: group_watch::Check) -> Result<bool, String> {
    let mut ready = match &surface.base {
        Some(base) => base.source_ready(world, check)?,
        None => true,
    };
    for candidate in [surface.baseline.as_ref(), surface.slot.visible()].into_iter().flatten() {
        ready &= candidate.watched_assets_ready(world, check)?;
    }
    Ok(ready)
}

/// 可见资产未收口时保留原画面；确认真实变更后才归还原图元并逐步退休旧候选。
fn displayed_assets_ready(world: &mut World, surface: &mut SurfaceProjection, check: group_watch::Check) -> bool {
    let error = match visible_assets(world, surface, check) {
        Ok(true) => return true,
        Ok(false) => {
            // 保留现有可见组。等待期间只落回 Projection::Assets，不能继续沿用旧输入凭据。
            surface.slot.invalidate_gesture();
            if let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() { preview.modeling_surface = None; }
            return false;
        }
        Err(error) => error,
    };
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
        if let Some(owner) = surface.placement_handoff {
            // 新根就绪、被替换或加载失败都结束续显。临时等待资产事件时仍保留最后一份完整画面。
            // 文件标签即使还没进入网格工具，也要能使用公共槽重新挂载自己的文档。
            let model_active = world.get_resource::<feathrise_editor_animation_model::host::AnimationHost>()
                .zip(world.get_resource::<feathrise_editor_animation_model::media::AssetPreviewWorkspace>())
                .is_some_and(|(host, workspace)| host.open && workspace.model_tool_target(host.tab).is_some());
            if !model_active && world.get_resource::<MeshEditState>().and_then(MeshEditState::projection_base).is_none()
                && crate::authoring::DirectMeshPreviewPending::current_group(world, owner).is_some()
                && let Some((base, shown)) = surface.base.as_ref().zip(surface.slot.visible())
                && shown.check_readiness(world, base, true, group_watch::Check::Poll).is_ok() {
                return;
            }
            surface.placement_handoff = None;
        }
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
        let confirming = mesh.is_some_and(MeshEditState::committing);
        let request = mesh.and_then(MeshEditState::projection_base);
        let candidate = mesh.and_then(MeshEditState::native_surface_candidate);
        let base_wanted = request.as_ref().and_then(|base| identify(world,
            &base.document, base.node, base.entity, base.world, 0));
        let wanted = candidate.as_ref().and_then(|candidate| identify(world,
            &candidate.document, candidate.node, candidate.entity, candidate.world, candidate.ticket));
        if request.as_ref().is_some_and(|base|
            pending_source_matches(world, &base.document, base.node, base.entity, base.world, surface.identity.as_ref())) {
            if !displayed_assets_ready(world, &mut surface, group_watch::Check::Poll) { return; }
            if base_wanted.is_none() {
                // 保持原可见组和候选，但不公布就绪、失败或新的手势回执。
                return;
            }
        }
        if let Some(candidate) = candidate.as_ref().filter(|_| wanted.is_none())
            && let Some(mut id) = surface.identity.clone() {
            id.ticket = candidate.ticket;
            surface.slot.fail_gesture(world, Some((id, false)), "模型来源或文档版本已变化，请重新进入编辑".into());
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
                if !base.restore_valid() && let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() {
                    preview.status = "编辑期间节点层级或表面归属发生变化，已保留相关实体；请检查场景层级".into();
                }
                surface.retired = Some(Retired { base: Some(base), identity: surface.identity.take(), ..default() });
                surface.baseline_failed = false;
                return;
            }
            surface.identity = None;
            surface.baseline_failed = false;
            if candidate.is_none() { surface.slot.clear_gesture(world); }
        }
        if surface.retired.is_some() { return; }

        // 静置蒙皮基准属于文件会话；普通手势和场景实例共用同一套失效与撤回逻辑。
        let preparing_baseline = surface.slot.loading().and_then(|candidate| candidate.identity().as_ref())
            .is_some_and(|(_, baseline)| *baseline);
        if !preparing_baseline && let Some(base) = surface.base.as_ref() {
            let fallback = surface.baseline.as_ref().and_then(Visible::group).unwrap_or(base.group);
            let requested = wanted.clone().map(|identity| Some((identity, false)));
            let was_visible = surface.showing_gesture();
            match surface.slot.sync_gesture(world, requested.as_ref(), same_target && confirming, fallback) {
                Ok(false) if was_visible || surface.slot.retiring() => return,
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
            surface.base = if world.resource::<MeshEditState>().placement_surface_root().is_some() {
                NodeSurfaces::begin(world, base_identity.entity)
            } else { NodeSurfaces::begin_file(world, base_identity.entity) };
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
        let ready = match surface.base.as_ref().and_then(|base| base.builtin_ready(world)) {
            Some(ready) => ready,
            None => world.get_resource::<AssetPreviewState>().is_some_and(|preview|
                preview.modeling_base_mesh_ready(&base_identity.document, base_identity.node,
                    base_identity.entity, base_identity.world)),
        };
        if !ready { return; }
        let Some(identity) = wanted else { return; };
        let Some(candidate) = candidate else { return; };
        let node = identity.node;
        let surface = &mut *surface;
        let base = surface.base.as_ref().expect("已核实的网格来源");
        let fallback = surface.baseline.as_ref().and_then(Visible::group).unwrap_or(base.group);
        surface.slot.prepare_gesture(world, base, fallback, node, Some((identity.clone(), false)),
            candidate.drag_positions(), identity.document.morph_weights(node), BUDGET,
            |cancel| candidate.clone().prepare(cancel));
    });
}

/// Transform 已传播后再核对冻结姿态；同一帧只翻转两个父级的显隐。
pub(super) fn adopt(world: &mut World) {
    world.resource_scope(|world, mut surface: Mut<SurfaceProjection>| {
        if surface.base.is_some() { group_watch::flush(world); }
        history::adopt(world, &mut surface);
        if surface.history.is_some() { return; }
        let Some(request) = world.get_resource::<MeshEditState>().and_then(MeshEditState::projection_base) else { return; };
        if pending_source_matches(world, &request.document, request.node, request.entity, request.world, surface.identity.as_ref())
            && !displayed_assets_ready(world, &mut surface, group_watch::Check::Poll) { return; }
        let Some(base_identity) = identify(world, &request.document, request.node, request.entity, request.world, 0) else { return; };
        if surface.identity.as_ref().is_none_or(|identity| !identity.same_target(&base_identity))
            || surface.base.as_ref().is_none_or(|base| base.wrapping()) || surface.baseline_failed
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
        if let Some(base) = surface.base.as_mut() {
            match base.verify_builtin(world) {
                Ok(true) => {}
                Ok(false) => {
                    surface.slot.invalidate_gesture();
                    if let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() { preview.modeling_surface = None; }
                    return;
                }
                Err(error) => {
                    surface.slot.cancel_loading();
                    show_original(world, &mut surface);
                    base_failure(world, &mut surface, error);
                    return;
                }
            }
        }
        let already_ready = world.get_resource::<AssetPreviewState>().is_some_and(|preview|
            matches!(preview.modeling_surface_result(&base_identity.document, base_identity.node,
                base_identity.entity, base_identity.world), Some(Ok(()))));
        // 已显示的静置蒙皮组在暂等后也要恢复授权，不能要求再创建一份候选。
        if !already_ready && (surface.baseline.is_some() || !surface.base.as_ref().unwrap().requires_unskinned) {
            if !displayed_assets_ready(world, &mut surface, group_watch::Check::Authorize) { return; }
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
        if !identity.same_target(&base_identity) { return; }
        let fallback = surface.baseline.as_ref().and_then(Visible::group).unwrap_or(base.group);
        if let Err(error) = surface.slot.adopt_gesture(world, base, fallback, identity.node, &Some((identity, false)), candidate.drag_positions()) {
            show_original(world, surface);
            base_failure(world, surface, error);
        }
    });
}

#[cfg(test)]
mod tests {
    mod file_candidate;

    use super::*;
    use std::path::PathBuf;
    use super::test_glb::document;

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
        assert!(surface.slot.start_with(|| PreviewCandidate::new_cancellable(Some((identity, false)), task, cancel.clone())));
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
        assert!(surface.slot.start_with(|| PreviewCandidate::new_cancellable(Some((identity, true)), task, cancel.clone())));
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
            base: Some(NodeSurfaces::for_test(node, original, default(), true)),
            baseline: Some(Visible::from_visible(None, MeshCandidateAsset::test_asset(), shown, node, None)), ..default() };
        assert!(surface.slot.start_with(|| PreviewCandidate::new_cancellable(Some((identity, true)), task, cancel.clone())));
        world.insert_resource(surface);
        for _ in 0..3 {
            prepare(&mut world);
            assert!(!cancel.load(Ordering::Acquire));
            assert_eq!(world.get::<Visibility>(shown), Some(&Visibility::Inherited));
            assert_eq!(world.get::<Visibility>(original), Some(&Visibility::Hidden));
            assert!(world.resource::<SurfaceProjection>().slot.loading().is_some());
            assert!(!world.resource::<SurfaceProjection>().showing_gesture());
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
        assert!(surfaces.restore_valid());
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
        let index = children.iter().position(|child| child == surfaces.group).unwrap();
        children.swap(index, last);
        drop(children);
        while !surfaces.unwrap_step(&mut world) {}
        assert_eq!(world.get::<ChildOf>(primitive).unwrap().parent(), node);
        assert!(unrelated.iter().all(|entity| world.get::<ChildOf>(*entity).unwrap().parent() == node));
    }

    #[test]
    fn static_file_with_no_candidate_still_checks_source_before_authorizing() {
        for count in [1, 2] {
            for material in [false, true] {
                let mut world = World::new();
                let node = world.spawn_empty().id();
                for index in 0..count {
                    world.spawn((Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(),
                        EmbeddedPrimitive { index, material: None, inverted: false }, ChildOf(node)));
                }
                let mut base = NodeSurfaces::begin(&mut world, node).unwrap();
                assert!(base.wrap_step(&mut world).unwrap());
                let primitive = base.originals[&(count - 1)];
                let mut surface = SurfaceProjection { base: Some(base), ..default() };
                assert!(displayed_assets_ready(&mut world, &mut surface, group_watch::Check::Poll));
                if material {
                    world.get_mut::<MeshMaterial3d<StandardMaterial>>(primitive).unwrap().0 =
                        Assets::<StandardMaterial>::default().reserve_handle();
                } else {
                    world.get_mut::<Mesh3d>(primitive).unwrap().0 = Assets::<Mesh>::default().reserve_handle();
                }
                assert!(!displayed_assets_ready(&mut world, &mut surface, group_watch::Check::Authorize));
                assert!(surface.baseline_failed);
            }
        }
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
        let mut swap = test_glb::swap(surface.group, None, 1);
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
            // 外来子节点仍在时保留整组，原图元被移走后只需释放空包装。
            assert_eq!(world.get_entity(surface.group).is_err(), reparent_original);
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
            assert!((test_glb::operations().prepare)(&mut candidate, &mut world, &base, &MeshCandidateAsset::test_asset(), 0, node, None, 1).is_err());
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
        assert!((test_glb::operations().prepare)(&mut candidate, &mut world, &base, &MeshCandidateAsset::test_asset(), 0, node, None, 1).is_err());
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
        let base = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY, Visibility::Inherited, ChildOf(node))).id();
        let candidate = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY, Visibility::Hidden, ChildOf(node))).id();
        let mut projection = SurfaceProjection {
            base: Some(NodeSurfaces::for_test(node, original, default(), true)),
            baseline: Some(Visible::from_visible(None, MeshCandidateAsset::test_asset(), base, node, None)),
            ..default()
        };
        projection.slot.start_with(|| Visible::from_visible(None, MeshCandidateAsset::test_asset(), candidate, node, None));
        projection.slot.publish(&mut world, base).unwrap();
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
                let base = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY, Visibility::Inherited, ChildOf(node))).id();
                let candidate = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY, Visibility::Hidden, ChildOf(node))).id();
                let mut projection = SurfaceProjection {
                    base: Some(NodeSurfaces::for_test(node, original, default(), true)),
                    baseline: Some(Visible::from_visible(None, MeshCandidateAsset::test_asset(), base, node, None)),
                    ..default()
                };
                projection.slot.start_with(|| Visible::from_visible(None, MeshCandidateAsset::test_asset(), candidate, node, None));
                projection.slot.publish(&mut world, base).unwrap();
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
