//! 只改当前摆放。确认前冻结目标与引用，发布后等 Bevy 加载再走原有的单笔摆放事务。

use super::{
    Author, BlenderMeshAction, EditorSceneDraft, LaunchTarget, PlacementState, ScenePlacementRecord,
    TargetKind, adoption, copy_file::Plan, report, scene_drafts,
};
use crate::{
    authoring::{EditorAuthoringSession, blender_mesh::model_drafts, mesh_edit::MeshEditState},
    resources::SceneEditorState,
    ui::{
        file_manager::{FileWriteReservations, extend_blender, reserve_blender},
        gltf_browser::EditorGltfBrowserState,
        scene_documents::SceneDocuments,
        scene_inspector::single_placement,
    },
    viewport::{LayerCandidateState, LayerTarget, multi_select::PlacementSelectionSet},
};
use bevy::{
    ecs::{change_detection::DetectChanges, message::MessageCursor, system::SystemState},
    gltf::{Gltf, GltfAssetLabel}, prelude::*,
    tasks::{IoTaskPool, Task, futures::check_ready}, world_serialization::WorldAsset,
};
use feathrise_editor_core::{PresetWorkspaceState, PresetWorkspaceTab};
use feathrise_editor_thumbnails_model::ThumbnailSourceChanged;
use feathrise_editor_ui::localization::EditorLocale;
use feathrise_scene::SceneDirectMeshBuilder;
use feathrise_scene_content::SceneId;
use feathrise_scene_core::mesh_asset_versions::{self, MeshAssetVersions, MeshGroupVersion, MeshWatchGroup};
use std::{collections::LinkedList, path::{Path, PathBuf}, sync::{Arc, atomic::{AtomicBool, Ordering}}};

#[cfg(test)]
#[path = "copy_tests.rs"]
mod tests;

pub(in crate::authoring::blender_mesh) fn install(app: &mut App) {
    mesh_asset_versions::install(app);
    app.init_resource::<PlacementCopyState>()
        .add_message::<PlacementCopyAction>()
        // 本帧最终选择和取消消息先于回填。换签或关闭时也要回收任务，不能跟着面板一起停用。
        .add_systems(Update, advance
            .after(super::update)
            .after(crate::ui::scene_inspector::sync_instance)
            .run_if(has_work));
}

fn has_work(actions: MessageReader<PlacementCopyAction>, state: Res<PlacementCopyState>) -> bool {
    on_message(actions) || state.job.is_some() || state.retiring.is_some()
}

pub(crate) fn can_preview(draft: &EditorSceneDraft, record: &ScenePlacementRecord) -> bool {
    record.terrain_patch.is_none() && record.building_preset_id.is_none()
        && !record.asset_target.is_builtin()
        && Path::new(&record.asset_path).extension().is_some_and(|extension| extension.eq_ignore_ascii_case("glb"))
        && !scene_drafts::matches_path(&record.asset_path, &draft.placements_path())
}

#[derive(Clone, Message)]
pub(crate) enum PlacementCopyAction {
    Preview { scene_id: SceneId, placement_id: String },
    Confirm,
    Cancel,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PlacementCopyPhase {
    #[default]
    Idle,
    Checking,
    Ready,
    Writing,
    Loading,
    Applied,
    Failed,
    Cancelled,
}
use PlacementCopyPhase as Phase;

#[derive(Default, Resource)]
pub(crate) struct PlacementCopyState {
    pub(crate) scene_id: Option<SceneId>,
    pub(crate) placement_id: String,
    pub(crate) source: String,
    pub(crate) destination: String,
    pub(crate) shared: Vec<String>,
    pub(crate) phase: Phase,
    pub(crate) error: Option<String>,
    // 预览分配的路径可能被其他文件占用。只能凭本任务的独占发布回执说明副本已写入。
    published: bool,
    // 只跟随关工程时已经确认的这一笔。取消关闭、重新预览或宿主签收失败后撤销。
    awaited_by_close: bool,
    document: Option<Arc<()>>,
    applied_save_sequence: u64,
    job: Option<Job>,
    retiring: Option<CheckedMeshes>,
}

impl PlacementCopyState {
    pub(crate) fn busy(&self) -> bool { self.phase == Phase::Checking || self.write_pending() }
    pub(crate) fn write_pending(&self) -> bool { matches!(self.phase, Phase::Writing | Phase::Loading) }

    pub(crate) fn set_close_waiting(&mut self, waiting: bool) {
        self.awaited_by_close = waiting && self.write_pending() && self.job.is_some();
    }

    pub(crate) fn close_failure(&self) -> Option<String> {
        (self.awaited_by_close && self.phase == Phase::Failed).then(|| self.notice())
    }

    pub(crate) fn can_confirm(&self) -> bool { self.phase == Phase::Ready }
    pub(crate) fn can_cancel(&self) -> bool {
        self.job.as_ref().is_some_and(|job| !job.cancel.load(Ordering::Acquire))
    }

    /// 撤销时撤下提示，重做时按真实路径恢复。一次成功保存或同名重开后旧回执不再属于当前文档。
    pub(crate) fn visible_phase(
        &self, session: &EditorAuthoringSession, record: &ScenePlacementRecord, scenes: Option<&SceneDocuments>,
    ) -> Phase {
        let Some(draft) = &session.draft else { return Phase::Idle; };
        let identity = scenes.and_then(|docs| docs.sessions.identity(&draft.scene_id));
        if self.scene_id.as_ref() != Some(&draft.scene_id) || self.placement_id != record.id
            || !scene_drafts::same_identity(self.document.as_ref(), identity)
        {
            return Phase::Idle;
        }
        let current = if self.phase == Phase::Applied {
            record.asset_path == self.destination && session.successful_save_sequence == self.applied_save_sequence
        } else {
            record.asset_path == self.source
        };
        if current { self.phase } else { Phase::Idle }
    }
}

struct Job {
    target: LaunchTarget,
    selection: Selection,
    inspection: Option<scene_drafts::CopyInspection>,
    cancel: Arc<AtomicBool>,
    lease: Option<Arc<()>>,
    stage: Stage,
}

enum Stage {
    Checking(Task<Result<(Plan, Vec<String>), String>>),
    Ready(Arc<Plan>),
    Writing(Arc<Plan>, Task<Result<(), String>>),
    Loading(Arc<Plan>, Option<Load>),
    CheckingLoaded(Task<Result<(), String>>, Load),
}

enum Load {
    Scene(Handle<WorldAsset>),
    Mesh(Handle<Gltf>, SceneDirectMeshBuilder, Option<CheckedMeshes>),
}

/// 多图元校验和写盘复核会跨帧。只监听已通过的副本网格，其他模型的修改不撤销当前证明。
struct CheckedMeshes {
    group: MeshWatchGroup,
    version: MeshGroupVersion,
    handles: LinkedList<Handle<Mesh>>,
}

impl CheckedMeshes {
    fn retire(&mut self, versions: &mut MeshAssetVersions) -> bool {
        for _ in 0..feathrise_editor_mesh_projection_model::BUDGET {
            let Some(mesh) = self.handles.pop_front() else { break; };
            versions.unwatch_group(self.group, mesh.id());
        }
        if !self.handles.is_empty() { return false; }
        versions.retire_group(self.group);
        true
    }
}

impl Load {
    fn for_copy(server: &AssetServer, original: &ScenePlacementRecord, destination: &str) -> Result<Self, String> {
        let path = PathBuf::from(destination);
        if original.asset_target.is_scene0() {
            return Ok(Self::Scene(server.load(GltfAssetLabel::Scene(0).from_asset(path))));
        }
        // 只替换候选地址，正式摆放仍指向原件。图元与材质编号沿用原绑定，不降级成 Scene0。
        let copy = ScenePlacementRecord { asset_path: destination.to_owned(), ..original.clone() };
        let builder = SceneDirectMeshBuilder::for_record(&copy).ok_or("网格图元已失效")?;
        Ok(Self::Mesh(server.load(path), builder, None))
    }

    fn caught_up(&self, world: &World) -> bool {
        matches!(self, Self::Scene(_)) || world.get_resource_ref::<Assets<Mesh>>().is_some_and(|meshes|
            world.resource::<MeshAssetVersions>().caught_up(meshes.last_changed()))
    }

    fn ready(&mut self, world: &mut World) -> Result<bool, String> {
        if !self.caught_up(world) { return Ok(false); }
        match self {
            Self::Scene(handle) => adoption::mesh_loaded(world, handle),
            Self::Mesh(root, builder, checked) => {
                let server = world.resource::<AssetServer>();
                if !adoption::load_state(server, root.id())? { return Ok(false); }
                if checked.as_ref().is_some_and(|proof|
                    world.resource::<MeshAssetVersions>().group_version(proof.group) != Some(proof.version))
                {
                    return Err("副本在回填前重新加载，请重新检查".into());
                }
                // 根文件就绪不保证标签可用。逐帧沿用正式摆放加载器核对网格、材质和蒙皮。
                let meshes = world.get_resource_ref::<Assets<Mesh>>().unwrap();
                let tick = meshes.last_changed();
                let (done, mesh) = builder.validate_next(server, &meshes)?;
                if let Some(mesh) = mesh {
                    let mut versions = world.resource_mut::<MeshAssetVersions>();
                    let group = checked.as_ref().map_or_else(|| versions.new_group(), |proof| proof.group);
                    let version = versions.watch_group_caught_up(group, &[mesh.id()], tick).expect("同一轮独占核对已收口");
                    checked.get_or_insert_with(|| CheckedMeshes { group, version, handles: default() }).handles.push_back(mesh);
                }
                Ok(done)
            }
        }
    }
}

/// 每次明确换选都会使旧票据失效。即使又切回同一场景、同名摆放，也不能复活原授权。
#[derive(PartialEq, Eq)]
struct Selection {
    workspace: Option<u64>,
    layer: Option<u64>,
    multi: Option<u64>,
    structure: u64,
    source: Option<(AssetId<WorldAsset>, u64)>,
}

impl Selection {
    fn capture(world: &World, target: &LaunchTarget) -> Result<Self, String> {
        let TargetKind::Placement(p) = &target.kind else { return Err("摆放来源无效".into()); };
        if !matches!(target.placement_state(world)?, PlacementState::Active) {
            return Err("原场景不再活动或正在切换".into());
        }
        let session = world.resource::<EditorAuthoringSession>();
        let editor = world.resource::<SceneEditorState>();
        if session.saving || session.source_glb_busy || session.vegetation_cross_busy || editor.save_requested
            || editor.new_scene_dialog_open || editor.unsaved_changes_confirmation_open()
        {
            return Err("当前场景正在保存或编辑，请完成后再试".into());
        }
        let browser = world.resource::<EditorGltfBrowserState>();
        let layer = world.get_resource::<LayerCandidateState>();
        let multi = world.get_resource::<PlacementSelectionSet>();
        let workspace = world.get_resource::<PresetWorkspaceState>();
        let id = p.action.placement_id.as_str();
        if single_placement(browser, session, multi) != Some(id)
            || editor.selected_scene_id.as_ref() != Some(&p.scene.id)
            || workspace.is_some_and(|w| w.active_tab != PresetWorkspaceTab::Scene)
            || layer.and_then(|s| s.selected.as_ref()).is_some_and(|t| !matches!(t, LayerTarget::Placement(found) if found == id))
            || world.get_resource::<MeshEditState>().is_some_and(|mesh| mesh.active())
        {
            return Err("请重新选中一个可编辑的完整摆放".into());
        }
        Ok(Self {
            workspace: workspace.map(|w| w.ui_revision),
            layer: layer.map(|s| s.selection_revision),
            multi: multi.map(|s| s.revision),
            structure: session.placement_structure_revision,
            source: browser.ready_source_revision(&p.basis.asset_path),
        })
    }
}

fn check_model(world: &World, path: &Path) -> Result<(), String> {
    if model_drafts::inspect(world, path)?.is_some() {
        return Err("请先保存或放弃此 GLB 的模型、动画或蒙皮草稿".into());
    }
    Ok(())
}

impl Job {
    fn begin(world: &World, target: LaunchTarget) -> Result<Self, String> {
        let selection = Selection::capture(world, &target)?;
        scene_drafts::verify_source_access(world, &target.path)?;
        check_model(world, &target.path)?;
        if let Some(reason) = world.get_resource::<FileWriteReservations>().and_then(|files| files.write_blocker(&target.path)) {
            return Err(reason.into());
        }
        let TargetKind::Placement(p) = &target.kind else { return Err("摆放来源无效".into()); };
        let cancel = Arc::new(AtomicBool::new(false));
        let stage = Stage::Checking(IoTaskPool::get().spawn(Plan::preview(
            target.root.clone(), p.basis.asset_path.clone(), p.basis.asset_target.clone(), cancel.clone(),
        )));
        Ok(Self { target, selection, inspection: None, cancel, lease: None, stage })
    }

    fn current(&mut self, world: &World, destination: &str) -> Result<bool, String> {
        if self.selection != Selection::capture(world, &self.target)? {
            return Err("原选区、标签或来源已变化，请重新预览".into());
        }
        if let Some(lease) = &self.lease
            && !world.get_resource::<FileWriteReservations>().is_some_and(|files|
                files.owned_by_blender(&self.target.path, lease)
                && files.owned_by_blender(&self.target.root.join(destination), lease))
        {
            return Err("源 GLB 或副本的文件占用已变化".into());
        }
        match &mut self.inspection {
            Some(inspection) => inspection.poll(world),
            None => scene_drafts::verify_source_access(world, &self.target.path).map(|()| false),
        }
    }
}

fn advance(world: &mut World, mut cursor: Local<MessageCursor<PlacementCopyAction>>, author: &mut SystemState<Author<'static, 'static>>) {
    let mut messages = cursor.read(world.resource::<Messages<PlacementCopyAction>>());
    let action = messages.next().cloned();
    let cancel = messages.fold(matches!(action, Some(PlacementCopyAction::Cancel)), |stop, m| stop || matches!(m, PlacementCopyAction::Cancel));
    world.resource_scope(|world, mut state: Mut<PlacementCopyState>| {
        let previous = (state.phase, state.can_cancel());
        let data = state.bypass_change_detection();
        if data.retiring.as_mut().is_some_and(|proof| proof.retire(&mut world.resource_mut::<MeshAssetVersions>())) {
            data.retiring = None;
        }
        if data.job.is_none() && !cancel && let Some(PlacementCopyAction::Preview { scene_id, placement_id }) = &action {
            scene_drafts::retire(world, std::mem::take(&mut data.shared));
            *data = PlacementCopyState { scene_id: Some(scene_id.clone()), placement_id: placement_id.clone(),
                retiring: data.retiring.take(), ..default() };
            let request = BlenderMeshAction { scene_id: scene_id.clone(), placement_id: placement_id.clone() };
            match LaunchTarget::for_placement(world, request).and_then(|target| {
                if let TargetKind::Placement(p) = &target.kind {
                    data.source.clone_from(&p.basis.asset_path);
                    data.document.clone_from(&p.scene.document);
                }
                Job::begin(world, target)
            }) {
                Ok(job) => { data.phase = Phase::Checking; data.job = Some(job); }
                Err(error) => {
                    data.phase = Phase::Failed;
                    data.error = Some(error);
                    if let Some(mut editor) = world.get_resource_mut::<SceneEditorState>() { editor.status = data.notice(); }
                    state.set_changed();
                    return;
                }
            }
        }
        if let Some(mut job) = data.job.take() {
            if cancel { job.cancel.store(true, Ordering::Release); }
            match data.poll(world, author, &mut job, matches!(action, Some(PlacementCopyAction::Confirm))) {
                Ok(false) => data.job = Some(job),
                result => {
                    data.finish(result, job.cancel.load(Ordering::Acquire));
                    data.awaited_by_close &= data.phase == Phase::Failed
                        && job.target.owns(world.get_resource::<crate::workbench::WorkbenchModel>());
                    report(world, &job.target, data.notice());
                    // 成功、取消、失败共用同一退订出口，仍持有监听的句柄不能交给后台析构。
                    if let Stage::Loading(_, Some(Load::Mesh(_, _, checked))) | Stage::CheckingLoaded(_, Load::Mesh(_, _, checked))
                        = &mut job.stage && checked.is_some() {
                        data.retiring = checked.take();
                    }
                    scene_drafts::retire(world, (job.stage, job.inspection));
                }
            }
        }
        if previous != (data.phase, data.can_cancel()) { state.set_changed(); }
    });
}

impl PlacementCopyState {
    fn poll(
        &mut self, world: &mut World, author: &mut SystemState<Author<'static, 'static>>, job: &mut Job, confirm: bool,
    ) -> Result<bool, String> {
        let drafts_ready = !job.cancel.load(Ordering::Acquire) && job.current(world, &self.destination).unwrap_or_else(|error| {
            job.cancel.store(true, Ordering::Release);
            self.error = Some(error);
            false
        });
        let stopped = job.cancel.load(Ordering::Acquire);
        // 发布与取消可能交错。写入任务必须收回最终回执，明确告知是否已有独占创建的副本。
        if stopped && !matches!(job.stage, Stage::Writing(..) | Stage::Checking(_)) { return Ok(true); }
        // 只忽略本次关闭浮层派生的鼠标门。普通菜单、取消关闭和真正的指针捕获仍受保护。
        let closing = self.awaited_by_close
            && world.get_resource::<feathrise_editor_core::EditorHostOverlay>().is_some_and(|overlay| overlay.active);
        let target = &mut job.target;
        let cancel = job.cancel.clone();
        job.stage = match &mut job.stage {
            Stage::Checking(task) => {
                let Some(result) = check_ready(task) else { return Ok(false); };
                let (plan, shared) = result?;
                self.shared = shared;
                self.destination.clone_from(&plan.destination);
                job.inspection = Some(scene_drafts::CopyInspection::new(
                    &target.root, &target.path, &target.root.join(&self.destination),
                ));
                Stage::Ready(Arc::new(plan))
            }
            Stage::Ready(plan) => {
                // 草稿可能在点击确认的同一帧换代。保留已确认的意图，重新盘点通过前不发布。
                if confirm && self.phase == Phase::Ready { self.phase = Phase::Writing; }
                if !drafts_ready {
                    if self.phase == Phase::Ready { self.phase = Phase::Checking; }
                    return Ok(false);
                }
                if self.phase == Phase::Ready { return Ok(false); }
                check_model(world, &target.path)?;
                let destination = target.root.join(&self.destination);
                check_model(world, &destination)?;
                if self.phase == Phase::Checking {
                    self.phase = Phase::Ready;
                    return Ok(false);
                }
                // 写盘之前先走与最终换源相同的作者权限检查，避免已知不能采用时仍产生文件。
                if adoption::placement_author(world, author, target, closing)?.is_none() {
                    return Err("当前场景正在保存或编辑，请完成后再试".into());
                }
                let lease = reserve_blender(world, &target.path)?;
                extend_blender(world, &destination, &lease)?;
                job.lease = Some(lease);
                let pending = plan.clone();
                Stage::Writing(plan.clone(), IoTaskPool::get().spawn(async move { pending.publish(&cancel) }))
            }
            Stage::Writing(plan, task) => {
                let Some(result) = check_ready(task) else { return Ok(false); };
                result?;
                self.published = true;
                self.phase = Phase::Loading;
                if target.owns(world.get_resource::<crate::workbench::WorkbenchModel>()) {
                    world.trigger(ThumbnailSourceChanged(self.destination.clone()));
                }
                if stopped { return Ok(true); }
                let TargetKind::Placement(p) = &target.kind else { return Err("摆放来源无效".into()); };
                let load = Load::for_copy(world.resource::<AssetServer>(), &p.basis, &self.destination)?;
                Stage::Loading(plan.clone(), Some(load))
            }
            Stage::Loading(plan, handle) => {
                // 只保留一个退订槽。新模型可预览和加载，开始登记下一组前归还上一组。
                if self.retiring.is_some() && matches!(handle, Some(Load::Mesh(..))) { return Ok(false); }
                if !handle.as_mut().unwrap().ready(world)? { return Ok(false); }
                // 与校验任务一道移交同一组强句柄，直到正式采用前都不能释放根或丢失图元进度。
                let handle = handle.take().unwrap();
                let plan = plan.clone();
                Stage::CheckingLoaded(IoTaskPool::get().spawn(async move { plan.verify_loaded(&cancel) }), handle)
            }
            Stage::CheckingLoaded(task, handle) => {
                if !drafts_ready || !handle.caught_up(world) { return Ok(false); }
                let Some(result) = check_ready(task) else { return Ok(false); };
                result?;
                check_model(world, &target.path)?;
                check_model(world, &target.root.join(&self.destination))?;
                if !handle.ready(world)? { return Err("副本在回填前重新加载，请重新检查".into()); }
                if !adoption::adopt_mesh(world, author, target, &self.destination, closing)? {
                    return Err("当前场景正在保存或编辑，请完成后再试".into());
                }
                self.applied_save_sequence = world.resource::<EditorAuthoringSession>().successful_save_sequence;
                self.phase = Phase::Applied;
                return Ok(true);
            }
        };
        Ok(stopped)
    }

    fn finish(&mut self, result: Result<bool, String>, stopped: bool) {
        if self.phase == Phase::Applied { return; }
        if stopped && self.error.is_none() {
            self.phase = Phase::Cancelled;
            return;
        }
        self.phase = Phase::Failed;
        // 选区失效触发后台取消时保留失效原因。只存原始诊断，属性栏切换语言时重新排整句。
        self.error.get_or_insert_with(|| result.err().unwrap_or_else(|| "无法创建摆放副本".into()));
    }

    /// 底栏和属性栏共用同一条中文回执，由显示端按当前语言渲染，切换语言不必再执行复制。
    pub(crate) fn notice(&self) -> String {
        let key = match (self.phase, self.published) {
            (Phase::Applied, _) => "placement.copy.applied",
            (Phase::Cancelled, false) => "placement.copy.cancelled",
            (Phase::Cancelled, true) => "placement.copy.cancelled_written",
            (Phase::Failed, false) => "placement.copy.failed",
            (Phase::Failed, true) => "placement.copy.failed_written",
            _ => return String::new(),
        };
        // 复用保存器核对外链，但复制并未保存场景或提交草稿。只替换该条诊断，原错误仍保留在回执中。
        const LINK_CHANGED: &str = "GLB 的外部资源已被修改，保存已停止；原草稿已保留";
        let locale = EditorLocale::Chinese;
        let error = self.error.as_deref().unwrap_or_default();
        let reason = if error == LINK_CHANGED {
            locale.text("placement.copy.external_changed").to_owned()
        } else if let Some(path) = error.strip_prefix(LINK_CHANGED)
            .and_then(|tail| tail.strip_prefix("。源 GLB 已在外部修改，请重开后再编辑："))
        {
            // 同时换代时，底层会合并两条诊断。保留原件路径，不能只提示外链变化。
            locale.format("placement.copy.both_changed", &[("file", path.into())])
        } else { error.into() };
        locale.format(key, &[("file", self.destination.clone()), ("reason", reason)])
    }
}
