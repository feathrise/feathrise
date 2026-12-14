//! 调权入口、目标身份、单槽任务、历史及保存回执。

use feathrise_editor_glb_model::weights::{EditRequest, Operation, PoseSample, Tool, WeightOperations};
use feathrise_editor_animation_model::{data::AnimationDocument, resources::{Edit, ModelEditOwner, StructureOrigin}};
use super::{
    super::{
        AssetPreviewNavigation, AssetPreviewState, AssetPreviewWorkspace, DocumentState,
        animation::{AnimationEditorState, AnimationPreviewRuntime, WeightBinding},
        gltf_tree,
        types::{AssetPreviewContent, AssetPreviewModelTarget, AssetPreviewPhase},
    },
    panel::Action,
    posed::{Bookmark, Capture, Captured, Readback},
    preview::WeightPreview,
    resources::*,
    restore::SurfaceChunks,
};
use crate::{
    resources::{SceneEditorLayoutState, SceneEditorNumericScrubMouseGuard, SceneEditorState},
    ui::{
        sidebars::{EditorNavigatorTab, EditorRightSidebarTab, SceneEditorSidebarState},
        vegetation_preset_editor::VegetationPresetEditorState,
    },
};
use bevy::{
    ecs::system::SystemParam,
    gltf::Gltf,
    prelude::*,
    tasks::{AsyncComputeTaskPool, futures::check_ready},
};
use feathrise_editor_ui::EditorButtonClick;
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

// 限制单帧冻结的图元引用数，不限制模型或骨骼总量。
const RESTORE_SURFACES_PER_FRAME: usize = 256;

#[derive(SystemParam)]
pub(super) struct Target<'w> {
    pub preview: Res<'w, AssetPreviewState>,
    media: Res<'w, AssetPreviewWorkspace>,
    workspace: Res<'w, VegetationPresetEditorState>,
    documents: Res<'w, DocumentState>,
}

impl Target<'_> {
    pub fn host(&self) -> crate::viewport::components::ViewportHost {
        use crate::viewport::components::ViewportHost;
        if self.preview.scene_tool_active() { ViewportHost::Scene } else { ViewportHost::Asset }
    }

    pub fn world_from_model(&self) -> Mat4 {
        self.media.scene_animation.as_ref().filter(|_| self.preview.scene_tool_active())
            .map_or(Mat4::IDENTITY, |target| target.world)
    }

    pub fn path(&self) -> Option<&str> {
        self.media.model_tool_target(self.workspace.active_tab).map(|(_, path)| path)
    }

    pub fn root(&self) -> &Path {
        self.documents.asset_root()
    }

    pub fn matches(&self, key: &Key) -> bool {
        matches_key(key, &self.media, &self.workspace, &self.documents)
    }

    fn ready_path(&self) -> Option<&str> {
        let path = self.path()?;
        if self.preview.selected_path.as_deref() != Some(path)
            || self.preview.external_preview.is_some()
            || !matches!(
                self.preview.content,
                AssetPreviewContent::Model {
                    phase: AssetPreviewPhase::Ready,
                    ..
                }
            )
            || !self
                .preview
                .model
                .as_ref()
                .is_some_and(|model| model.target == AssetPreviewModelTarget::Scene0)
        {
            return None;
        }
        Some(path)
    }

    pub fn key(&self) -> Option<Key> {
        let path = self.ready_path()?;
        Some(Key {
            root: self.root().to_owned(),
            path: path.to_owned(),
            tab: self.media.model_tool_target(self.workspace.active_tab)?.0,
        })
    }

    pub fn owner(&self, key: &Key) -> Option<ModelEditOwner> {
        (self.key().as_ref() == Some(key)).then_some(ModelEditOwner {
            tab: key.tab,
            root: self.preview.scene_root()?,
            generation: self.preview.model.as_ref()?.generation,
        })
    }

    /// 笔刷和骨骼拾取必须认领同一份文档生成的完整画布根和 GLTF。
    pub fn projection_ready(&self, session: &Session) -> bool {
        self.preview.displayed_model_document(&session.source).is_some_and(|shown|
            shown.root == session.owner.root && shown.generation == session.owner.generation && shown.gltf == session.gltf)
    }

    pub fn visible(&self, session: &Session) -> bool {
        self.matches(&session.key) && self.preview.model_document_visible()
    }

    /// 动作容器必须由同一份完整 Scene0 实例化；只凭模型路径或骨骼数量不能证明同版。
    pub fn pose_projection_ready(&self, source: &Arc<AnimationDocument>, binding: &WeightBinding) -> bool {
        let AssetPreviewContent::Model { handle, .. } = &self.preview.content else { return false };
        let Some(shown) = self.preview.displayed_model_document(source) else { return false };
        (binding.embedded() && binding.identity.as_ref().is_some_and(|identity|
            identity.embedded_generation == Some(shown.generation))
            || binding.identity.as_ref().is_some_and(|identity| identity.retarget
            && identity.target.as_ref().is_some_and(|target| target.matches(source, shown.root, shown.generation))))
            && binding.ready() && binding.active
            && binding.handle.as_ref() == Some(handle)
    }

    pub fn entry(&self, gltfs: Option<&Assets<Gltf>>) -> Option<&str> {
        // 根 GLTF 可先于完整场景就绪。可点击入口必须和实际加载的目标使用同一个就绪条件。
        let path = self.ready_path()?;
        let model = self.preview.model.as_ref()?;
        let gltf = gltfs?.get(&model.catalog.gltf)?;
        (!gltf.skins.is_empty() && !gltf.meshes.is_empty()).then_some(path)
    }
}

pub(super) fn matches_key(
    key: &Key,
    media: &AssetPreviewWorkspace,
    workspace: &VegetationPresetEditorState,
    documents: &DocumentState,
) -> bool {
    documents.asset_root() == key.root
        && media.model_tool_target(workspace.active_tab) == Some((key.tab, key.path.as_str()))
}

#[derive(SystemParam)]
pub(super) struct Gate<'w> {
    layout: Option<Res<'w, SceneEditorLayoutState>>,
    guard: Option<Res<'w, SceneEditorNumericScrubMouseGuard>>,
    host: Option<Res<'w, crate::workbench::WorkbenchModel>>,
    settings: Option<Res<'w, crate::resources::SceneEditorSettingsState>>,
    files: Option<Res<'w, crate::ui::file_manager::FileWriteReservations>>,
}

impl Gate<'_> {
    pub fn open(&self, editor: &SceneEditorState) -> bool {
        editor.open
            && !editor.close_requested
            && !editor.new_scene_dialog_open
            && !editor.unsaved_changes_confirmation_open()
            && editor.pending_scene_transition.is_none()
            && self
                .layout
                .as_ref()
                .is_none_or(|layout| layout.inspector_shown())
            && self
                .host
                .as_ref()
                .is_none_or(|host| host.visible && !host.modal && !host.busy)
            && self.settings.as_ref().is_none_or(|settings| !settings.open)
    }

    pub fn can_press(&self, editor: &SceneEditorState) -> bool {
        self.open(editor) && self.guard.as_ref().is_none_or(|guard| !guard.blocked())
    }

    pub fn source_available(&self, key: &Key) -> bool {
        !self.files.as_ref().is_some_and(|files| files.blocks_write(&key.root.join(&key.path)))
    }
}

fn reveal_weights(sidebar: &mut SceneEditorSidebarState) {
    sidebar.weight_available = true;
    sidebar.right = EditorRightSidebarTab::Weights;
    sidebar.navigator = EditorNavigatorTab::SceneTree;
}

fn activate_weights(state: &mut WeightEditor, sidebar: &mut SceneEditorSidebarState) {
    if let Some(entry) = &state.pose_return {
        let session = state.session.as_mut().expect("调权文档已就绪");
        let Some((surface, joint)) = session.locate_joint(entry.model_node) else {
            state.pose_return = None;
            state.notice = "所选骨骼没有可编辑的蒙皮图元".into();
            return;
        };
        session.original = false;
        session.set_tool(Tool::Point);
        state.select_joint(surface, joint);
        state.notice.clear();
    }
    reveal_weights(sidebar);
}

/// 空间索引和权重数组只属于建立它们的同一模型文档，动作源可为另一文件。
pub(super) fn source_conflict(animation: Option<&AnimationEditorState>, session: &Session) -> bool {
    let Some(animation) = animation else { return true; };
    let source = session.key.root.join(&session.key.path);
    animation.active.as_deref() != Some(source.as_path())
        || animation.model_generation.as_ref().is_none_or(|(path, generation)| path != &source || *generation != session.owner.generation)
        || animation.sessions.get(&source).is_none_or(|model|
            model.source_changed || !Arc::ptr_eq(&model.document, &session.source))
}

pub(super) fn frozen_source(animation: &AnimationEditorState, key: &Key, owner: ModelEditOwner) -> Option<Arc<AnimationDocument>> {
    let path = key.root.join(&key.path);
    if animation.busy() || animation.active.as_deref() != Some(path.as_path())
        || animation.model_generation.as_ref().is_none_or(|(current, generation)| current != &path || *generation != owner.generation)
    { return None; }
    animation.sessions.get(&path).filter(|session|
        !session.source_changed && !session.document.read_only && session.pose.is_none())
        .map(|session| session.document.clone())
}

fn can_open(state: &mut WeightEditor, root: &Path, path: &str) -> bool {
    if let Some(session) = &state.session
        && (session.stale || session.key.root != root || session.key.path != path)
        && session.dirty()
    {
        state.notice = format!("请先保存或丢弃 {} 的调权草稿", session.key.path);
        state.opening = None;
        state.bump();
        return false;
    }
    true
}

fn load_asset(
    key: Key, gltf: Handle<Gltf>, source: Arc<AnimationDocument>, owner: ModelEditOwner,
    operations: WeightOperations, token: Arc<AtomicBool>, retired: Option<Session>,
    snapshot: Option<super::restore::Snapshot>, pose_motion: Option<Arc<AnimationDocument>>,
    pick: Option<TreePick>,
) -> bevy::tasks::Task<Result<Outcome, String>> {
    AsyncComputeTaskPool::get().spawn(async move {
        drop(retired);
        let pose_sources_verified = if let Some(motion) = pose_motion {
            // 书签不得仅凭同路径或 Arc 认领换代；模型与外部动作的磁盘和外链都需后台复验。
            if token.load(Ordering::Acquire) { return Err("权重读取已取消".into()); }
            if !source.disk_unchanged(source.source_path())?
                || !Arc::ptr_eq(&source, &motion) && !motion.disk_unchanged(motion.source_path())?
            { return Err("模型或动作源已被外部修改，权重草稿仍保留".into()); }
            if token.load(Ordering::Acquire) { return Err("权重读取已取消".into()); }
            true
        } else { false };
        // 动画、材质、形态及网格草稿统一编码后，再由原调权解析器建立索引。
        let structure = Arc::new(source.inspect_structure(|structure| Ok(structure.clone()))?);
        let doc = (operations.load_structure)(structure, 0, token.clone()).await?;
        let mut prepared = PreparedSession::new(doc, &token)?;
        if let Some(snapshot) = snapshot { super::restore::prepare(snapshot, &mut prepared, &token)?; }
        if let Some(TreePick::Mesh { node, mesh, primitive }) = pick {
            prepared.select_scene_surface(node, mesh, primitive, &token)?;
        }
        prepared.pose_sources_verified = pose_sources_verified;
        Ok(Outcome::Open { key, gltf, prepared, source, owner })
    })
}

fn open(
    state: &mut WeightEditor,
    key: Key,
    owner: ModelEditOwner,
    pose_return: Option<PoseReturn>,
    target: &Target,
    sidebar: &mut SceneEditorSidebarState,
    operations: WeightOperations,
    animation: Option<&AnimationEditorState>,
    background_refresh: bool,
    pick: Option<TreePick>,
) {
    if !can_open(state, &key.root, &key.path) { return; }
    if let Some(session) = state.session.as_mut()
        && session.key.root == key.root && session.key.path == key.path && !session.stale
        && session.owner == owner && !source_conflict(animation, session)
        && target.projection_ready(session)
    {
        if pose_return.is_some() || session.key.tab != key.tab {
            state.problem = None;
        }
        session.key = key;
        if !background_refresh {
            if let Some(TreePick::Mesh { node, mesh, primitive }) = pick {
                let Some(surface) = session.locate_surface(node, mesh, primitive) else {
                    state.notice = "所选场景节点没有可编辑的蒙皮图元".into();
                    state.bump();
                    return;
                };
                if surface != session.surface { state.select_joint(surface, 0); }
            }
            state.pose_return = pose_return;
            activate_weights(state, sidebar);
        }
        state.opening = None;
        state.bump();
        return;
    }
    let Some(animation) = animation else {
        state.notice = "模型作者文档尚未就绪".into();
        state.bump();
        return;
    };
    let source = frozen_source(animation, &key, owner);
    let Some(source) = source else {
        state.notice = "请等待模型作者文档完成加载、外部校验或当前操作".into();
        state.opening = Some((key, owner, pick));
        state.bump();
        return;
    };
    if state.session.as_ref().is_some_and(Session::dirty) {
        state.notice = "权重草稿尚未写入模型文档，请先处理原草稿".into();
        state.bump();
        return;
    }
    let Some(shown) = target.preview.displayed_model_document(&source)
        .filter(|shown| shown.root == owner.root && shown.generation == owner.generation)
    else {
        if pose_return.is_none() {
            state.opening = Some((key, owner, pick));
        }
        state.notice = "正在等待模型和骨架的同版本画布".into();
        state.bump();
        return;
    };
    let gltf = shown.gltf.clone();
    // 同模型换代时保留旧会话，读取失败绝不丢失作者的设置或草稿。
    let refreshing = state.session.as_ref().is_some_and(|session| session.key == key)
        && (background_refresh || sidebar.right == EditorRightSidebarTab::Weights);
    let snapshot = state.session.as_ref().filter(|session| refreshing && !session.stale
        && state.refresh_selection && state.asset_selection_source.as_ref()
            .is_some_and(|expected| std::ptr::eq(expected.as_ptr(), Arc::as_ptr(&source))))
        .map(super::restore::Snapshot::new);
    let reload = snapshot.as_ref().and_then(|_| state.session.as_ref()).map(|session| ReloadIdentity {
        source: Arc::downgrade(&source), document: Arc::downgrade(&session.doc), gltf: gltf.clone(), owner,
        revision: state.revision.wrapping_add(1), // 本次打开完成时会发布一次修订。
    });
    let retired = if refreshing { None } else { state.session.take() };
    let cancel = Arc::new(AtomicBool::new(false));
    let pose_motion = state.pose_handoff.as_ref().filter(|handoff| handoff.key == key
        && std::ptr::eq(handoff.model.as_ptr(), Arc::as_ptr(&source)))
        .and_then(|handoff| handoff.motion.upgrade());
    let phase = if let Some(snapshot) = snapshot {
        WorkPhase::SnapshotReload(Some(ReloadSnapshot { source, gltf, owner, snapshot, pose_motion, pick }))
    } else {
        WorkPhase::Compute(load_asset(key.clone(), gltf, source, owner, operations, cancel.clone(), retired, None, None, pick))
    };
    state.work = Some(Work {
        key,
        cancel,
        phase,
        reload,
    });
    state.opening = None;
    if !refreshing {
        state.pose_return = pose_return;
        state.problem = None;
    }
    state.notice = "正在读取蒙皮并建立选点索引…".into();
    // 属性入口等数据确认骨骼有可编辑图元再切页，加载失败时作者仍在原动作里。
    if !background_refresh && state.pose_return.is_none() {
        reveal_weights(sidebar);
    }
    state.bump();
}

/// 小批冻结旧会话中已有的共享权重，读取与关节重映射仍由同一后台任务完成。
fn advance_reload(session: Option<&Session>, work: &mut Option<Work>, draw: &WeightPreview,
    operations: WeightOperations) -> Result<(), String> {
    let Some(Work { key, cancel, phase: WorkPhase::SnapshotReload(reload), .. }) = work.as_mut() else { return Ok(()) };
    let session = session.filter(|session| session.key == *key).ok_or("权重会话已切换")?;
    let pending = reload.as_mut().ok_or("权重恢复快照已失效")?;
    if !pending.snapshot.advance(session, draw, cancel, RESTORE_SURFACES_PER_FRAME)? { return Ok(()) }
    let ReloadSnapshot { source, gltf, owner, snapshot, pose_motion, pick } = reload.take().expect("已完成冻结的权重会话");
    let task = load_asset(key.clone(), gltf, source, owner, operations, cancel.clone(), None, Some(snapshot), pose_motion, pick);
    work.as_mut().expect("恢复工作仍占用单槽").phase = WorkPhase::Compute(task);
    Ok(())
}

/// 姿态图元先按帧冻结成块，只有进入原有后台工作槽后才拼成 GLB 编辑器所需数组。
pub(super) enum PendingOperation {
    Ready(Operation),
    Posed { action: Captured, geometry: SurfaceChunks<PoseSample> },
}

impl PendingOperation {
    pub(super) fn prepare(self, cancel: &AtomicBool) -> Result<Operation, String> {
        self.prepare_with(cancel, || {})
    }

    #[cfg(test)]
    pub(super) fn prepare_observed(self, cancel: &AtomicBool, after_batch: impl FnMut()) -> Result<Operation, String> {
        self.prepare_with(cancel, after_batch)
    }

    fn prepare_with(self, cancel: &AtomicBool, mut after_batch: impl FnMut()) -> Result<Operation, String> {
        match self {
            Self::Ready(operation) => Ok(operation),
            Self::Posed { action, geometry } => {
                if cancel.load(Ordering::Acquire) { return Err("权重姿态采样已取消".into()); }
                let mut pose = Vec::new();
                pose.try_reserve_exact(geometry.len()).map_err(|_| "无法为姿态采样分配空间")?;
                for batch in geometry.into_batches() {
                    if cancel.load(Ordering::Acquire) { return Err("权重姿态采样已取消".into()); }
                    pose.extend(batch);
                    after_batch();
                }
                if cancel.load(Ordering::Acquire) { return Err("权重姿态采样已取消".into()); }
                Ok(match action {
                    Captured::Problem(selection) => Operation::Select(selection, Some(pose)),
                    Captured::Paint { view, dabs, brush } => Operation::Paint { view, dabs, brush, pose: Some(pose) },
                })
            }
        }
    }
}

pub(super) fn queue(state: &mut WeightEditor, operation: Operation, reason: Reason) {
    if let Some(session) = state.session.as_ref().filter(|s| s.doc.has_position_morphs()) {
        let action = match operation {
            Operation::Select(selection, None) => Captured::Problem(selection),
            Operation::Paint { view, dabs, brush, pose: None } => Captured::Paint { view, dabs, brush },
            other => {
                let _ = queue_pending(state, PendingOperation::Ready(other), reason);
                return;
            }
        };
        state.capture = Some(super::posed::Sampling::rest(session, action));
        state.bump();
        return;
    }
    let _ = queue_pending(state, PendingOperation::Ready(operation), reason);
}

/// 拒绝迟到姿态时也由后台回收已采集的所有图元和权重引用。
pub(super) fn queue_pose(state: &mut WeightEditor, action: Captured, geometry: SurfaceChunks<PoseSample>,
    reason: Reason, retirement: Option<&mut crate::authoring::AuthoringRetirement>) -> bool {
    match queue_pending(state, PendingOperation::Posed { action, geometry }, reason) {
        Ok(()) => true,
        Err(rejected) => { retire(rejected, retirement); false }
    }
}

fn queue_pending(state: &mut WeightEditor, operation: PendingOperation, reason: Reason)
    -> Result<(), (PendingOperation, Reason)> {
    let Some(session) = state.session.as_ref() else {
        return Err((operation, reason));
    };
    if state.work.is_some() || session.stale {
        return Err((operation, reason));
    }
    let doc = session.doc.clone();
    let surface = session.surface;
    let joint = session.joint;
    let draft = &session.drafts[surface];
    let weights = draft.weights.clone();
    let selection = draft.selection.clone();
    let skin = doc.surface(surface).skin.index;
    let existing = session.heatmap.as_ref().filter(|map| map.skin == skin && map.joint == joint);
    let identity = ApplyIdentity { document: Arc::downgrade(&doc), before: Arc::downgrade(&weights),
        full_heat: existing.is_none() };
    let indices = session.skin_surfaces.get(&skin).expect("读取时已建立蒙皮图元索引").clone();
    let cancel = Arc::new(AtomicBool::new(false));
    let phase = if existing.is_some() || indices.len() <= 1 {
        // 选中另一图元时只需清除旧图元的选区着色。连续笔画不重建其他图元。
        let heat_peers = existing.and_then(|map| (map.surface != surface)
            .then(|| (map.surface, session.drafts[map.surface].weights.clone()))).into_iter().collect();
        let token = cancel.clone();
        WorkPhase::Compute(AsyncComputeTaskPool::get().spawn(async move {
            let operation = operation.prepare(&token)?;
            let request = EditRequest { surface, before: weights, selection, joint, operation, heat_peers };
            calculate_apply(doc, request, reason, identity, &token)
        }))
    } else {
        // 首次切骨时可能有很多图元；不能在交互帧复制整套权重引用。
        WorkPhase::SnapshotPeers(Some(PeerSnapshot { doc, revision: session.weights_revision(),
            surface, joint, before: weights, selection, operation, reason, identity, indices,
            peers: Default::default() }))
    };
    state.work = Some(Work {
        key: session.key.clone(),
        cancel,
        phase,
        reload: None,
    });
    state.bump();
    Ok(())
}

fn calculate_apply(doc: Arc<dyn feathrise_editor_glb_model::weights::WeightDocument>, request: EditRequest,
    reason: Reason, identity: ApplyIdentity, cancel: &AtomicBool) -> Result<Outcome, String> {
    let result = doc.prepare(request, cancel)?;
    Ok(Outcome::Apply { result, reason, identity })
}

fn advance_peers(session: Option<&Session>, work: &mut Option<Work>) -> Result<(), String> {
    let Some(Work { key, cancel, phase: WorkPhase::SnapshotPeers(slot), .. }) = work.as_mut() else { return Ok(()); };
    let pending = slot.as_mut().ok_or("权重图元快照已失效")?;
    let session = session.filter(|session| session.key == *key && !session.stale
        && session.weights_revision() == pending.revision && Arc::ptr_eq(&session.doc, &pending.doc))
        .ok_or("权重图元换代，原草稿仍保留")?;
    if cancel.load(Ordering::Acquire) { return Err("权重图元准备已取消".into()); }
    let indices = &pending.indices;
    let surface = pending.surface;
    if !pending.peers.advance(indices.len(), RESTORE_SURFACES_PER_FRAME, |offset| {
        let index = indices[offset];
        if index == surface { return Ok(None); }
        let draft = session.drafts.get(index).ok_or("关联图元已变化")?;
        Ok(Some((index, draft.weights.clone())))
    })? { return Ok(()); }
    let token = cancel.clone();
    let PeerSnapshot { doc, surface, joint, before, selection, operation, reason, identity, indices, peers, .. } =
        slot.take().expect("已完成的图元冻结");
    let task = AsyncComputeTaskPool::get().spawn(async move {
        let mut heat_peers = Vec::new();
        heat_peers.try_reserve_exact(indices.len().saturating_sub(1)).map_err(|_| "无法为关联图元分配空间")?;
        for batch in peers.into_batches() {
            if token.load(Ordering::Acquire) { return Err("权重图元准备已取消".into()); }
            heat_peers.extend(batch.into_iter().flatten());
        }
        let operation = operation.prepare(&token)?;
        let request = EditRequest { surface, before, selection, joint, operation, heat_peers };
        calculate_apply(doc, request, reason, identity, &token)
    });
    work.as_mut().expect("图元计算仍占用工作槽").phase = WorkPhase::Compute(task);
    Ok(())
}

/// 每次完成笔画或数值操作后，把权重写入同一模型文档的结构历史。
pub(super) fn commit_weights(state: &mut WeightEditor, target: &Target, animation: &mut AnimationEditorState) {
    if state.processing() || state.commit_failed || animation.busy() { return; }
    let Some(session) = state.session.as_ref().filter(|session| session.dirty()) else { return; };
    let path = session.key.root.join(&session.key.path);
    if target.documents.file_writes.blocks_write(&path) { return; }
    if session.stale || source_conflict(Some(animation), session) || target.owner(&session.key) != Some(session.owner)
    {
        state.commit_failed = true;
        state.notice = "模型或骨架版本已变化，权重草稿仍保留".into();
        state.bump();
        return;
    }
    if !target.projection_ready(session) { return; }
    let Some(model) = animation.sessions.get(&path) else { return; };
    let pose = state.confirmed_pose_stroke.as_ref().map(|confirmed| confirmed.gesture.clone());
    let snapshot = CommitSnapshot { document: session.doc.clone(), revision: session.weights_revision(),
        surfaces: Default::default(), source: session.source.clone(), owner: session.owner, cursor: model.cursor, pose };
    state.work = Some(Work { key: session.key.clone(), cancel: Arc::new(AtomicBool::new(false)),
        phase: WorkPhase::SnapshotCommit(Some(snapshot)), reload: None });
    state.notice = "正在分批冻结模型权重，完成后加入文档历史…".into();
    state.bump();
}

/// 只有共同历史确认采用同一源版本后才收起局部笔画草稿。
fn poll_commit(state: &mut WeightEditor, animation: &AnimationEditorState,
    retired: &mut Vec<Arc<[feathrise_editor_glb_model::weights::VertexWeights]>>) {
    let (key, source, adopted, revision) = match state.commit.as_ref() {
        Some(Commit::Asset { key, source, cursor, revision }) => {
            let adopted = animation.sessions.get(&key.root.join(&key.path)).filter(|model|
                model.cursor == *cursor + 1 && matches!(model.history.get(*cursor),
                    Some(Edit::Structure { before, origin: StructureOrigin::Weights, .. }) if Arc::ptr_eq(before, source)))
                .map(|model| (model.document.clone(), model.cursor));
            (key.clone(), source.clone(), adopted, Some(*revision))
        }
        Some(Commit::History { key, source, cursor, undo, before, after }) => {
            let index = if *undo { cursor.checked_sub(1) } else { Some(*cursor) };
            let expected = if *undo { cursor.checked_sub(1) } else { cursor.checked_add(1) };
            let adopted = animation.sessions.get(&key.root.join(&key.path)).filter(|model|
                Some(model.cursor) == expected && !Arc::ptr_eq(&model.document, source)
                    && index.and_then(|index| model.history.get(index)).is_some_and(|edit| matches!(edit,
                        Edit::Structure { before: old, after: new, origin: StructureOrigin::Weights }
                            if std::ptr::eq(Arc::as_ptr(old), before.as_ptr()) && std::ptr::eq(Arc::as_ptr(new), after.as_ptr()))))
                .map(|model| (model.document.clone(), model.cursor));
            (key.clone(), source.clone(), adopted, None)
        }
        None => return,
    };
    if let Some((document, cursor)) = adopted {
        if let Some(session) = state.session.as_mut().filter(|session| session.key == key
            && Arc::ptr_eq(&session.source, &source)) {
            if let Some(revision) = revision {
                match session.accept_submitted(revision, RESTORE_SURFACES_PER_FRAME, retired) {
                    Ok(true) => {}
                    Ok(false) => return, // 持有同一提交槽，下一帧继续推进基线。
                    Err(error) => {
                        state.commit = None;
                        state.commit_failed = true;
                        state.notice = error;
                        state.bump();
                        return;
                    }
                }
            }
            // 保留旧画布与索引，等新文档的完整根发布后再整体更新会话。
            state.refresh_selection = true;
            state.asset_selection_source = Some(Arc::downgrade(&document));
            if (state.pose_return.is_some() || state.problem.is_some() || animation.weight_rest.is_some())
                && let Some(motion_path) = animation.source()
                && let Some(motion) = animation.current().map(|current| &current.document)
            {
                // 只有本次历史确认的 before/after 才能启动跨根交接；任意外部换代没有此资格。
                state.pose_handoff = Some(PoseHandoff { key: key.clone(), generation: session.owner.generation,
                    cursor, model: Arc::downgrade(&document), motion: Arc::downgrade(motion),
                    motion_path: motion_path.to_owned(), rest: animation.weight_rest, verified: false });
            }
        } else {
            state.commit = None;
            state.commit_failed = true;
            state.notice = "权重会话已变化，旧草稿仍保留".into();
            state.bump();
            return;
        }
        state.commit = None;
        state.notice = "权重已加入模型历史，正在更新模型和骨架".into();
        state.bump();
    } else if !animation.busy() {
        state.commit = None;
        state.commit_failed = true;
        state.notice = animation.structure_feedback.clone().unwrap_or_else(|| "权重未能写入模型文档，草稿仍保留".into());
        state.bump();
    }
}

/// 只承接精确权重事务后的成功保存，其他编辑或热重载不能继承旧顶点选区。
fn poll_saved_selection(state: &mut WeightEditor, animation: &AnimationEditorState) {
    let Some((before, after)) = animation.saved_document_transition.as_ref() else { return };
    let Some(expected) = state.asset_selection_source.as_ref() else { return };
    let Some(session) = state.session.as_ref() else { return };
    let path = session.key.root.join(&session.key.path);
    if std::sync::Weak::ptr_eq(expected, before)
        && animation.sessions.get(&path).is_some_and(|model|
            std::ptr::eq(after.as_ptr(), Arc::as_ptr(&model.document)))
    {
        state.asset_selection_source = Some(after.clone());
        state.refresh_selection = true;
        if let Some(handoff) = state.pose_handoff.as_mut()
            && std::sync::Weak::ptr_eq(&handoff.model, before)
        {
            handoff.model = after.clone();
            if std::sync::Weak::ptr_eq(&handoff.motion, before) { handoff.motion = after.clone(); }
            handoff.verified = false; // 保存后文档必须重新核对磁盘与外链。
        }
    }
}

fn cancel_pose_handoff(state: &mut WeightEditor, animation: &mut AnimationEditorState, handoff: PoseHandoff) {
    // 只撤销本事务持有的静置意图，不能清掉其他动作后来建立的状态。
    if animation.weight_rest == handoff.rest { animation.weight_rest = None; }
    state.pose_return = None;
    state.problem = None;
}

/// 权重自己的文档事务允许重建模型根，但旧书签不能直接冒充新绑定或新姿态。
fn poll_pose_handoff(state: &mut WeightEditor, animation: &mut AnimationEditorState, target: &Target,
    binding: Option<&WeightBinding>, sidebar: &SceneEditorSidebarState)
{
    let Some(mut handoff) = state.pose_handoff.take() else { return };
    let path = handoff.key.root.join(&handoff.key.path);
    let current = sidebar.right == EditorRightSidebarTab::Weights && target.matches(&handoff.key)
        && target.preview.external_preview.is_none()
        && target.preview.selected_path.as_deref() == Some(handoff.key.path.as_str())
        && target.preview.model.as_ref().is_some_and(|model|
            model.target == AssetPreviewModelTarget::Scene0 && model.generation == handoff.generation)
        && animation.active.as_deref() == Some(path.as_path())
        && animation.source() == Some(handoff.motion_path.as_path())
        && animation.sessions.get(&path).is_some_and(|model| !model.source_changed && model.cursor == handoff.cursor
            && std::ptr::eq(Arc::as_ptr(&model.document), handoff.model.as_ptr()))
        && animation.current().is_some_and(|motion| !motion.source_changed
            && std::ptr::eq(Arc::as_ptr(&motion.document), handoff.motion.as_ptr()))
        && state.session.as_ref().is_some_and(|session| session.key == handoff.key && !session.stale)
        && state.pose_return.as_ref().is_none_or(|entry| entry.key == handoff.key)
        && (state.pose_return.is_none() || animation.can_edit_selected());
    if !current {
        cancel_pose_handoff(state, animation, handoff);
        return;
    }

    // 这里只迁移尚未完成的静置意图；返回按钮仍需等待下方的完整来源和骨架证明。
    if let Some(entry) = state.pose_return.as_mut() {
        let Some(frame) = animation.rebind_weight_frame(entry.bookmark.frame) else {
            cancel_pose_handoff(state, animation, handoff);
            return;
        };
        entry.bookmark.frame = frame;
    }
    if let Some(problem) = state.problem.as_mut() {
        if let Some(frame) = animation.rebind_weight_frame(problem.frame) {
            problem.frame = frame;
        } else {
            cancel_pose_handoff(state, animation, handoff);
            return;
        }
    }
    if let Some(rest) = handoff.rest {
        if animation.weight_rest == Some(rest) {
            let Some(frame) = animation.rebind_weight_frame(rest) else {
                cancel_pose_handoff(state, animation, handoff);
                return;
            };
            animation.weight_rest = Some(frame);
            handoff.rest = Some(frame);
        } else { handoff.rest = None; }
    }

    let ready = handoff.verified && state.session.as_ref().is_some_and(|session| {
        let (source, owner) = (&session.source, session.owner);
        let Some(binding) = binding.filter(|binding| binding.ready()) else { return false };
        let Some(identity) = binding.identity.as_ref() else { return false };
        let handle_matches = matches!(&target.preview.content, AssetPreviewContent::Model { handle, .. }
            if binding.handle.as_ref() == Some(handle));
        let model_matches = identity.embedded_generation == Some(owner.generation)
            || identity.retarget && identity.target.as_ref().is_some_and(|target|
                target.matches(source, owner.root, owner.generation));
        let selected_matches = state.pose_return.as_ref().is_none_or(|entry| (0..2).all(|bank| {
            binding.node(bank, entry.source_node).zip(binding.model_node(bank, entry.model_node))
                .is_some_and(|(source, model)| source == model)
        }));
        std::ptr::eq(Arc::as_ptr(source), handoff.model.as_ptr()) && target.projection_ready(session)
            && owner.generation == handoff.generation && handle_matches && model_matches && selected_matches
            && identity.source == handoff.motion_path && identity.model == handoff.key.path
            && identity.revision == animation.source_revision() && identity.request == animation.model_binding_revision
            && state.pose_return.as_ref().is_none_or(|entry| animation.can_return_to_pose(entry.bookmark.frame))
    });
    if !ready { state.pose_handoff = Some(handoff); }
}

/// 保持单飞后台回收；独立测试未安装作者域时也不在帧内析构大数组。
pub(super) fn retire<T: Send + Sync + 'static>(value: T, retirement: Option<&mut crate::authoring::AuthoringRetirement>) {
    if let Some(retirement) = retirement { retirement.push(value); }
    else { AsyncComputeTaskPool::get_or_init(Default::default).spawn(async move { drop(value) }).detach(); }
}

/// 权重工具和外部编辑交接都只释放已核验的当前权重会话。
pub(super) fn discard_session(state: &mut WeightEditor, retirement: Option<&mut crate::authoring::AuthoringRetirement>) {
    let retired = state.session.take();
    state.confirmed_pose_stroke = None;
    state.refresh_selection = false;
    state.asset_selection_source = None;
    state.problem = None;
    state.pose_return = None;
    state.pose_handoff = None;
    state.commit_failed = false;
    state.notice.clear();
    retire(retired, retirement);
}

/// 完整图元数组只在后台拼接；取消或分配失败均不改变作者草稿。
fn encode_snapshot(document: &dyn feathrise_editor_glb_model::weights::WeightDocument,
    batches: &std::collections::LinkedList<Vec<Arc<[feathrise_editor_glb_model::weights::VertexWeights]>>>,
    count: usize, cancel: &AtomicBool) -> Result<Arc<Vec<u8>>, String>
{
    let mut values = Vec::new();
    values.try_reserve_exact(count).map_err(|_| "无法分配权重编码输入")?;
    for batch in batches {
        if cancel.load(Ordering::Acquire) { return Err("权重编码已取消，草稿仍保留".into()); }
        values.extend(batch.iter().cloned());
    }
    if values.len() != count || cancel.load(Ordering::Acquire) {
        return Err("权重编码输入已变化或取消，草稿仍保留".into());
    }
    document.encode_bytes(&values, cancel)
}

/// 分帧冻结权重，确认来源、骨架及动作姿态后写入唯一的模型文档历史。
fn advance_commit(state: &mut WeightEditor, target: &Target,
    animation: Option<&mut AnimationEditorState>, motion: Option<&AnimationPreviewRuntime>,
    binding: Option<&WeightBinding>, readback: &Readback,
    retirement: Option<&mut crate::authoring::AuthoringRetirement>)
    -> Result<(), String>
{
    let Some(Work { key, cancel, phase: WorkPhase::SnapshotCommit(pending), .. }) = state.work.as_mut() else { return Ok(()) };
    let pending = pending.as_mut().ok_or("权重冻结任务已失效")?;
    let session = state.session.as_ref().filter(|session| session.key == *key
        && Arc::ptr_eq(&session.doc, &pending.document) && session.weights_revision() == pending.revision)
        .ok_or("权重会话或草稿已变化，原草稿仍保留")?;
    if cancel.load(Ordering::Acquire) || session.stale || session.doc.surface_count() != session.drafts.len() {
        return Err("权重来源已变化或取消，原草稿仍保留".into());
    }
    let animation = animation.ok_or("模型作者文档已关闭")?;
    if !Arc::ptr_eq(&session.source, &pending.source) || session.owner != pending.owner
        || target.owner(key) != Some(pending.owner) || !target.projection_ready(session)
        || source_conflict(Some(animation), session)
        || animation.sessions.get(&key.root.join(&key.path)).is_none_or(|model| model.cursor != pending.cursor)
    { return Err("模型或骨架版本已变化，权重草稿仍保留".into()); }
    if pending.pose.as_ref().is_some_and(|gesture| motion.zip(binding).is_none_or(|(motion, binding)|
        !target.pose_projection_ready(&pending.source, binding)
            || !gesture.current(animation, motion, binding, &key.path)
            || !readback.current(gesture, binding)))
    { return Err("动作帧或蒙皮已变化，权重草稿仍保留".into()); }
    if animation.busy() { return Ok(()); }
    let count = session.drafts.len();
    if !pending.surfaces.advance(count, RESTORE_SURFACES_PER_FRAME,
        |index| Ok(session.drafts[index].weights.clone()))? { return Ok(()); }
    let key = key.clone();
    let token = cancel.clone();
    let snapshot = match &mut state.work.as_mut().expect("冻结仍占用原工作槽").phase {
        WorkPhase::SnapshotCommit(slot) => slot.take().expect("已完成的权重冻结"),
        _ => unreachable!("权重冻结阶段已变化"),
    };
    let CommitSnapshot { document, revision, surfaces, source, owner, cursor, pose } = snapshot;
    let batches = Arc::new(surfaces.into_batches());
    let path = key.root.join(&key.path);
    let worker_batches = batches.clone();
    let pose = pose.map(|gesture| {
        // 本帧已用完整绑定验证；票据继续保存精确绑定身份与实际 Scene0 句柄。
        let binding = binding.expect("动作帧冻结前已核对绑定");
        feathrise_editor_animation_model::preview::WeightPoseTicket {
            frame: gesture.bookmark.frame, root: gesture.root, pose: gesture.pose, model: key.path.clone(),
            binding: binding.identity.as_ref().expect("有效绑定包含身份").clone(),
            scene: binding.handle.as_ref().expect("有效绑定包含 Scene0").clone(),
        }
    });
    let result = animation.queue_model_weight_edit_from(&path, &source, owner, pose, move |structure| {
        // 文件级几何配方和权重仍使用共同模型历史及原编码器。
        feathrise_editor_animation_model::data::verify_scene_mesh_edit(structure)?;
        let bytes = encode_snapshot(document.as_ref(), &worker_batches, count, &token)?;
        *structure = feathrise_editor_animation_model::data::GlbStructure::from_bytes(&bytes)?;
        Ok(())
    });
    state.work = None;
    // 不论排队结果如何，调用方这份 Arc 都由后台释放：编码可能已经先一步结束。
    retire(batches, retirement);
    result?;
    state.commit = Some(Commit::Asset { key, source, cursor, revision });
    state.notice = "正在将权重纳入模型文档历史…".into();
    state.bump();
    Ok(())
}

fn toggled_locks(before: &[bool], joint: usize, cancel: &AtomicBool) -> Result<Arc<Vec<bool>>, String> {
    if joint >= before.len() { return Err("选中关节已变化，请重新选择".into()); }
    let mut after = Vec::new();
    after.try_reserve_exact(before.len()).map_err(|_| "无法为骨骼锁定状态分配空间")?;
    for block in before.chunks(4096) {
        if cancel.load(Ordering::Acquire) { return Err("骨骼锁定操作已取消".into()); }
        after.extend_from_slice(block);
    }
    if cancel.load(Ordering::Acquire) { return Err("骨骼锁定操作已取消".into()); }
    after[joint] = !after[joint];
    Ok(Arc::new(after))
}

fn current_locks(session: &Session, document: &std::sync::Weak<dyn feathrise_editor_glb_model::weights::WeightDocument>,
    skin: usize, before: &Arc<Vec<bool>>) -> bool
{
    std::ptr::eq(document.as_ptr(), Arc::as_ptr(&session.doc))
        && session.locks.get(&skin).is_some_and(|locks| Arc::ptr_eq(locks, before))
}

pub(super) fn actions(
    operations: Res<WeightOperations>,
    mut state: ResMut<WeightEditor>,
    target: Target,
    gate: Gate,
    mut sidebar: ResMut<SceneEditorSidebarState>,
    editor: Res<SceneEditorState>,
    mut animation: Option<ResMut<AnimationEditorState>>,
    mut motion: Option<ResMut<AnimationPreviewRuntime>>,
    mut selection: gltf_tree::PoseWeightSelection,
    mut navigation: ResMut<AssetPreviewNavigation>,
    gltfs: Option<Res<Assets<Gltf>>>,
    buttons: Query<
        (&Action, &EditorButtonClick),
        (
            Changed<EditorButtonClick>,
            Without<bevy::ui::InteractionDisabled>,
        ),
    >,
    mut tree: MessageReader<TreePick>,
    reveal: Option<Res<crate::ui::gltf_browser::TreeReveal>>,
) {
    let pick = tree.read().last().copied();
    if !gate.can_press(&editor) || state.busy() {
        return;
    }
    if let Some((key, owner, pick)) = state.opening.take() {
        if target.owner(&key) == Some(owner) && gate.source_available(&key) {
            open(&mut state, key, owner, None, &target, &mut sidebar, *operations, animation.as_deref(), false, pick);
            return;
        }
    }
    let source_pick = reveal.as_ref().and_then(|reveal| reveal.ready_tool.as_ref())
        .and_then(|(file, tool)| match tool {
            crate::ui::gltf_browser::SourceTool::RigOrWeights(pick)
                if file.matches(target.root(), &target.media, target.workspace.active_tab, &target.preview) => Some(*pick),
            _ => None,
        });
    let action = buttons
        .iter()
        .find_map(|(action, click)| click.is_clicked().then_some(*action))
        .or_else(|| source_pick.map(|_| Action::Open));
    if action == Some(Action::OpenFromPose) {
        let Some(key) = target.key().filter(|key| gate.source_available(key)) else { return };
        let (Some(animation), Some(motion), Some(binding)) =
            (animation.as_deref_mut(), motion.as_deref_mut(), selection.binding()) else { return };
        if sidebar.right != EditorRightSidebarTab::Assets || editor.selected_asset.as_deref() != Some(key.path.as_str())
            || !animation.can_begin_pose_weights()
        {
            return;
        }
        let Some(model_node) = selection.joint(animation) else { return };
        let Some(source_node) = animation.current().and_then(|session| session.selected_node) else { return };
        let Some(owner) = target.owner(&key) else { return };
        if frozen_source(animation, &key, owner).is_none_or(|source| !target.pose_projection_ready(&source, binding)) {
            state.notice = "动作容器与模型骨架尚未完成同版本核验".into();
            state.bump();
            return;
        }
        // 其他模型有未保存草稿时，当前动作应继续按原状态播放。
        if !can_open(&mut state, &key.root, &key.path) { return; }
        let Some((frame, _)) = motion.freeze_weight_frame(animation, binding, &key.path) else {
            state.notice = "请等待当前动作帧显示后再修权".into();
            state.bump();
            return;
        };
        let entry = PoseReturn {
            key: key.clone(), model_node, source_node,
            bookmark: Bookmark { frame, view: navigation.view },
        };
        open(&mut state, key, owner, Some(entry), &target, &mut sidebar, *operations, Some(animation), false, None);
        return;
    }
    if action == Some(Action::Open) {
        let Some(path) = target.entry(gltfs.as_deref()) else {
            return;
        };
        // 场景树请求已经按来源和代次核对，不要求用户另选同名资产。
        if source_pick.is_none() && (sidebar.right != EditorRightSidebarTab::Assets
            || editor.selected_asset.as_deref() != Some(path))
        {
            return;
        }
        if let Some(key) = target.key().filter(|key| gate.source_available(key)) {
            if let Some(owner) = target.owner(&key) {
                open(&mut state, key, owner, None, &target, &mut sidebar, *operations, animation.as_deref(), false, source_pick.flatten());
            }
        }
        return;
    }
    if sidebar.right != EditorRightSidebarTab::Weights {
        return;
    }
    // 自己的权重事务正在重绑：保留书签但不接受旧骨架上的新操作。
    let exiting = matches!(action, Some(Action::Close | Action::Discard));
    if state.pose_handoff.is_some() && !exiting { return; }
    if action == Some(Action::FinishPose) {
        let Some(entry) = state.pose_return.as_ref().filter(|entry| {
            target.matches(&entry.key) && gate.source_available(&entry.key)
                && state.session.as_ref().is_some_and(|s| !s.stale && s.key == entry.key)
        }) else { return };
        if let Some(animation) = animation.as_deref_mut()
            && animation.restore_pose_weights(entry.bookmark.frame, entry.source_node)
        {
            selection.restore(animation);
            navigation.view = entry.bookmark.view;
            navigation.drag = None;
            if let Some(session) = &mut state.session {
                session.original = false;
            }
            state.pose_return = None;
            state.pose_handoff = None;
            state.problem = None;
            state.notice.clear();
            sidebar.reveal_asset_properties();
            state.bump();
        }
        return;
    }
    let entry = state.pose_return.as_ref().map(|entry| entry.bookmark);
    let problem = state.problem.or(entry);
    if state.session.as_ref().is_some_and(|session|
        source_conflict(animation.as_deref(), session))
        && (action.is_some() || pick.is_some())
        && !exiting
    {
        // 草稿保留在原会话；解决来源冲突后可以继续，也可以显式丢弃。
        state.notice = "模型作者草稿已变化，权重草稿已保留".into();
        state.bump();
        return;
    }
    let Some(session) = state
        .session
        .as_mut()
        .filter(|session| target.matches(&session.key) && gate.source_available(&session.key))
    else {
        return;
    };
    if let Some(pick) = pick {
        let found = match pick {
            TreePick::Joint(node) => session.locate_joint(node),
            TreePick::Mesh { node, mesh, primitive } => session.locate_surface(node, mesh, primitive).map(|index| (index, 0)),
            TreePick::Skin { node, skin } => session.locate_skin(node, skin).map(|index| (index, 0)),
        };
        if let Some((surface, joint)) = found {
            state.select_joint(surface, joint);
        }
        return;
    }
    let Some(action) = action else { return };
    match action {
        Action::Open | Action::OpenFromPose | Action::FinishPose => {}
        Action::Close | Action::Discard => {
            // 按下后可能收到另一笔权重回执，旧的关闭点击绝不能顺带丢弃新草稿。
            if action != Action::exit_for(session.dirty()) { return; }
            discard_session(&mut state, None);
            if let Some(animation) = animation.as_deref_mut()
                && let Some(frame) = animation.weight_rest
            {
                animation.resume_weight_frame(frame);
            }
            // 场景挂载交回统一文档流程，由挂载生命周期决定是否还需保留保存和重做。
            sidebar.reveal_asset_properties();
        }
        Action::Rest => {
            if let Some(animation) = animation.as_deref_mut() {
                if let Some(problem) =
                    problem.filter(|problem| animation.matches_weight_frame(problem.frame))
                {
                    if animation.weight_rest_active() {
                        if animation.resume_weight_frame(problem.frame) {
                            navigation.view = problem.view;
                            navigation.drag = None;
                            session.original = false;
                            state.notice = format!(
                                "已回到问题帧 {:.3} 秒，可对照原始与草稿",
                                problem.frame.time
                            );
                        }
                    } else if animation.show_weight_rest(problem.frame) {
                        session.original = false;
                        state.notice = "已返回静置姿势，保留所选顶点和骨骼".into();
                    }
                } else if let Some(frame) = animation.weight_rest.filter(|_| animation.weight_rest_active()) {
                    animation.resume_weight_frame(frame);
                } else if entry.is_some() {
                    // 作者在权重页另看了同一片段的其他时间，静置时仍需保留原地绑定以便完成后返回。
                    if let Some((frame, _)) = selection.binding().zip(motion.as_deref_mut())
                        .and_then(|(binding, motion)| motion.freeze_weight_frame(animation, binding, &session.key.path))
                    {
                        animation.show_weight_rest(frame);
                    }
                } else {
                    let published = motion.as_ref().and_then(|motion| motion.published_weight_time(animation));
                    animation.weight_rest_pose(published);
                }
            }
        }
        Action::Compare => {
            if let Some(animation) = animation.as_deref_mut() {
                let published = motion
                    .as_ref()
                    .and_then(|motion| motion.published_weight_time(animation));
                animation.pause_weight_comparison(published);
            }
            session.original = !session.original;
        }
        Action::Heat => session.heat = !session.heat,
        Action::Skeleton => session.show_skeleton = !session.show_skeleton,
        Action::Visible => session.visible_only = !session.visible_only,
        Action::Mirror => session.mirror = !session.mirror,
        Action::Mask => session.mask = !session.mask,
        Action::Edit => session.set_tool(session.edit_tool),
        Action::Mode(mode) => {
            session.set_tool(mode);
            if mode == Tool::Bone {
                // 选骨工具始终从可见的骨段和起点接管画布左键。
                session.show_skeleton = true;
            }
        }
        Action::Mesh(delta) => {
            let count = session.doc.surface_count() as isize;
            let old_skin = session.doc.surface(session.surface).skin.index;
            session.surface =
                (session.surface as isize + delta as isize).rem_euclid(count) as usize;
            if session.doc.surface(session.surface).skin.index != old_skin {
                session.joint = 0;
            }
            state.refresh = true;
        }
        Action::Lock => {
            let skin = session.doc.surface(session.surface).skin.index;
            let before = session.current_locks().clone();
            let document = Arc::downgrade(&session.doc);
            let joint = session.joint;
            let key = session.key.clone();
            let cancel = Arc::new(AtomicBool::new(false));
            let token = cancel.clone();
            // 可见骨架与后台笔刷可能仍共享旧表；复制大表必须留在原单槽任务中。
            let task = AsyncComputeTaskPool::get().spawn(async move {
                let result = toggled_locks(&before, joint, &token);
                Ok(Outcome::Locks { document, skin, before, result })
            });
            state.work = Some(Work { key, cancel, phase: WorkPhase::Compute(task), reload: None });
            state.notice = "正在更新骨骼锁定状态…".into();
        }
        Action::Clear => {
            session.drafts[session.surface].selection = Arc::from([]);
            state.refresh = true;
        }
        Action::TransferSource | Action::Transfer => {
            if session.original || !target.projection_ready(session) || session.tool == Tool::Bone
                || animation.as_ref().is_some_and(|animation| animation.weight_motion_active())
            { return; }
            if action == Action::TransferSource {
                session.transfer_source = Some(session.surface);
            } else {
                let Some(source) = session.transfer_source.filter(|&index| index != session.surface) else { return };
                // 点击时冻结身体最新草稿，服装使用现有单槽、撤销和保存事务。
                let operation = Operation::Transfer { source, weights: session.drafts[source].weights.clone(),
                    locks: session.current_locks().clone() };
                queue(&mut state, operation, Reason::Edit);
            }
        }
        Action::Apply | Action::Assign | Action::Remove => {
            if session.original
                || !target.projection_ready(session)
                || session.tool == Tool::Bone
                || session.drafts[session.surface].selection.is_empty()
                || session.current_locks()[session.joint as usize]
                || animation.as_ref().is_some_and(|animation| animation.weight_motion_active())
            {
                return;
            }
            if action == Action::Apply && session.tool != Tool::Set {
                // 先显露设定值，由下一次明确点击应用修改已选顶点。
                session.set_tool(Tool::Set);
                state.bump();
                return;
            }
            let amount = match action {
                Action::Assign => 1.0,
                Action::Remove => 0.0,
                _ => session.amount,
            };
            let operation = Operation::Set {
                joint: session.joint,
                amount,
                locks: session.current_locks().clone(),
            };
            queue(&mut state, operation, Reason::Edit);
        }
    }
    state.bump();
}

fn reload_current(state: &WeightEditor, key: &Key, identity: &ReloadIdentity, target: &Target,
    animation: Option<&AnimationEditorState>) -> bool
{
    let Some(source) = identity.source.upgrade() else { return false };
    let owner = identity.owner;
    state.revision == identity.revision && state.refresh_selection
        && state.asset_selection_source.as_ref().is_some_and(|expected| std::sync::Weak::ptr_eq(expected, &identity.source))
        && state.session.as_ref().is_some_and(|session| !session.stale && session.key == *key
            && std::sync::Weak::ptr_eq(&identity.document, &Arc::downgrade(&session.doc)))
        && target.matches(key) && target.owner(key) == Some(owner)
        && target.preview.displayed_model_document(&source).is_some_and(|shown|
            shown.root == owner.root && shown.generation == owner.generation && shown.gltf == identity.gltf)
        && animation.is_some_and(|animation| {
            let path = key.root.join(&key.path);
            animation.active.as_deref() == Some(path.as_path())
                && animation.model_generation.as_ref().is_some_and(|(current, generation)| current == &path && *generation == owner.generation)
                && animation.sessions.get(&path).is_some_and(|session| !session.source_changed && Arc::ptr_eq(&session.document, &source))
        })
}

fn poll_work(
    slot: &mut Option<Work>,
    meshes: &mut Option<ResMut<Assets<Mesh>>>,
    retirement: Option<&mut crate::authoring::AuthoringRetirement>,
) -> Option<(Key, Result<Outcome, String>, BTreeMap<usize, Handle<Mesh>>)> {
    let work = slot.as_mut()?;
    if matches!(&work.phase, WorkPhase::SnapshotReload(_)
        | WorkPhase::SnapshotPeers(_) | WorkPhase::SnapshotCommit(_)) { return None; }
    if let WorkPhase::Compute(task) = &mut work.phase {
        match check_ready(task)? {
            Ok(Outcome::Apply { result, reason, identity }) if !result.peer_heat.is_empty() => {
                work.phase = WorkPhase::RegisterHeat { result, reason, identity, handles: BTreeMap::new() };
            }
            Ok(Outcome::Open { key, gltf, prepared, source, owner }) if !prepared.baseline_meshes.is_empty() => {
                work.phase = WorkPhase::RegisterBaseline {
                    outcome: Outcome::Open { key, gltf, prepared, source, owner },
                };
                return None; // 下帧先复核当前来源，再登记第一份资产。
            }
            outcome => {
                let work = slot.take().expect("完成的是当前单槽任务");
                return Some((work.key, outcome, BTreeMap::new()));
            }
        }
    }
    if let WorkPhase::RegisterBaseline { outcome } = &mut work.phase {
        let can_register = meshes.is_some() && !work.cancel.load(Ordering::Acquire);
        let prepared = match outcome {
            Outcome::Open { prepared, .. } => prepared,
            _ => unreachable!("只有重读需要登记对照网格"),
        };
        if can_register && let Some((surface, mesh)) = prepared.baseline_meshes.pop() {
            let meshes = meshes.as_deref_mut().expect("已确认网格资源");
            prepared.baseline_handles.insert(surface, meshes.add(mesh));
            return None;
        }
        let work = slot.take().expect("完成的是当前单槽任务");
        let WorkPhase::RegisterBaseline { outcome } = work.phase else { unreachable!("对照登记阶段已变化") };
        if can_register { return Some((work.key, Ok(outcome), BTreeMap::new())); }
        retire(outcome, retirement);
        return Some((work.key, Err("对照网格登记已取消".into()), BTreeMap::new()));
    }
    let WorkPhase::RegisterHeat { result, handles, .. } = &mut work.phase else {
        unreachable!("未完成计算的任务仍留在工作槽");
    };
    let can_register = meshes.is_some() && !work.cancel.load(Ordering::Acquire);
    if can_register && let Some((surface, mesh)) = result.peer_heat.pop()
    {
        // 同一工作槽每帧最多登记一个额外网格，所有图元就绪后再一次性切换显示。
        let meshes = meshes.as_deref_mut().expect("已确认网格资源");
        handles.insert(surface, meshes.add(mesh));
        return None;
    }
    let work = slot.take().expect("完成的是当前单槽任务");
    let WorkPhase::RegisterHeat { result, reason, identity, handles } = work.phase else {
        unreachable!("当前工作已进入热力图登记阶段");
    };
    let outcome = if can_register {
        Ok(Outcome::Apply { result, reason, identity })
    } else {
        // 剩余热图可包含完整大网格；取消只转交回收槽，不在交互帧析构。
        retire((result, reason, identity), retirement);
        Err("热力图登记已取消".into())
    };
    Some((work.key, outcome, handles))
}

pub(super) fn poll(
    operations: Res<WeightOperations>,
    mut state: ResMut<WeightEditor>,
    target: Target,
    mut meshes: Option<ResMut<Assets<Mesh>>>,
    mut gltf_events: MessageReader<AssetEvent<Gltf>>,
    mut sidebar: ResMut<SceneEditorSidebarState>,
    selection: gltf_tree::PoseWeightSelection,
    mut animation: Option<ResMut<AnimationEditorState>>,
    motion: Option<Res<AnimationPreviewRuntime>>,
    binding: Option<Res<WeightBinding>>,
    mut draw: ResMut<WeightPreview>,
    readback: Readback,
    mut retirement: Option<ResMut<crate::authoring::AuthoringRetirement>>,
) {
    let mut retired = Vec::new();
    if let Some(animation) = animation.as_deref_mut() {
        poll_commit(&mut state, animation, &mut retired);
        poll_saved_selection(&mut state, animation);
        poll_pose_handoff(&mut state, animation, &target, binding.as_deref(), &sidebar);
    }
    if !retired.is_empty() {
        // 旧权重可能是最后一个强引用；交给既有单飞回收槽，避免在帧内释放大数组。
        retire(retired, retirement.as_deref_mut());
    }
    let mut stale = false;
    for event in gltf_events.read() {
        if let AssetEvent::Modified { id } | AssetEvent::Removed { id } = event
            && let Some(session) = state
                .session
                .as_mut()
                .filter(|session| session.gltf.id() == *id)
        {
            session.stale = true;
            stale = true;
        }
    }
    if stale {
        if let Some(work) = &state.work {
            work.cancel.store(true, Ordering::Release);
        }
        if let Some(stroke) = &mut state.stroke {
            stroke.cancelled = true;
        }
        state.notice = "源 GLB 已热更新。保留现有草稿，请丢弃后重新打开。".into();
        state.bump();
    }
    let target_changed = state.session.as_ref().is_none_or(|session| session.stale || !target.matches(&session.key));
    let cancel_hidden_stroke = sidebar.right != EditorRightSidebarTab::Weights
        && state.stroke.as_ref().is_some_and(|stroke| stroke.released && !stroke.cancelled
            && stroke.problem.as_ref().is_some_and(|gesture| state.session.as_ref().is_none_or(|session|
                session.stale || !target.matches(&session.key) || !target.projection_ready(session)
                    || source_conflict(animation.as_deref(), session)
                    || session.surface != stroke.surface || session.joint != stroke.brush.joint
                    || !std::ptr::eq(stroke.document.as_ptr(), Arc::as_ptr(&session.doc))
                    || animation.as_deref().zip(motion.as_deref()).zip(binding.as_deref())
                        .is_none_or(|((animation, motion), binding)|
                            !target.pose_projection_ready(&session.source, binding)
                                || !gesture.current(animation, motion, binding, &session.key.path)))));
    if cancel_hidden_stroke {
        // 不等待大任务自然结束：来源或动作帧变化立即撤销显示租约并协作取消。
        if let Some(work) = &state.work { work.cancel.store(true, Ordering::Release); }
        if let Some(stroke) = &mut state.stroke { stroke.cancelled = true; stroke.dabs.clear(); }
        state.notice = "动作帧或模型已变化，本笔取消，原有草稿仍保留".into();
        state.bump();
    }
    if state.pose_handoff.is_none() && let Some(entry) = &state.pose_return {
        let pending = state.session.is_none();
        let current = target.matches(&entry.key) && animation.as_deref().is_some_and(|animation| {
            if pending {
                // 读取期间仍可操作原属性；切换骨骼、帧或标签后，迟到的读取不得抢回视图。
                sidebar.right == EditorRightSidebarTab::Assets && animation.can_begin_pose_weights()
                    && animation.matches_weight_frame(entry.bookmark.frame)
                    && selection.joint(animation) == Some(entry.model_node)
            } else {
                !target_changed && sidebar.right == EditorRightSidebarTab::Weights
                    && animation.can_return_to_pose(entry.bookmark.frame)
            }
        });
        if !current {
            if pending && let Some(work) = &state.work {
                work.cancel.store(true, Ordering::Release);
                state.notice.clear();
            }
            state.pose_return = None;
            state.bump();
        }
    }
    if (target_changed || sidebar.right != EditorRightSidebarTab::Weights)
        && let Some(animation) = animation.as_deref_mut()
        && let Some(frame) = animation.weight_rest
    {
        // 静置仅属于当前权重画布，离开后让正常动画预览恢复原姿态。
        animation.resume_weight_frame(frame);
    }
    if state.pose_handoff.is_none() && let Some(problem) = state.problem
        && (target_changed
            || animation
                .as_ref()
                .is_none_or(|animation| !animation.matches_weight_frame(problem.frame)))
    {
        if let Some(animation) = animation.as_deref_mut() {
            animation.resume_weight_frame(problem.frame);
        }
        state.problem = None;
    }
    if let Some(work) = state.work.as_ref() && let Some(identity) = &work.reload
        && !reload_current(&state, &work.key, identity, &target, animation.as_deref())
    {
        // 丢弃句柄并不能停止后台计算；继续占用此槽直到任务真实结束。
        work.cancel.store(true, Ordering::Release);
    }
    if let Err(error) = advance_commit(&mut state, &target, animation.as_deref_mut(),
        motion.as_deref(), binding.as_deref(), &readback, retirement.as_deref_mut()) {
        if let Some(Work { phase: WorkPhase::SnapshotCommit(Some(snapshot)), .. }) = state.work.take() {
            // 取消后的批次也可能持有最后一份大权重，复用同一个后台回收槽。
            retire(snapshot, retirement.as_deref_mut());
        }
        state.commit_failed = true;
        state.notice = error;
        state.bump();
        return;
    }
    let reload = {
        let state = &mut *state;
        advance_reload(state.session.as_ref(), &mut state.work, &draw, *operations)
    };
    if let Err(error) = reload {
        let retired = state.work.take();
        AsyncComputeTaskPool::get().spawn(async move { drop(retired) }).detach();
        if !target_changed { state.notice = error; }
        state.bump();
        return;
    }
    let peers = {
        let state = &mut *state;
        advance_peers(state.session.as_ref(), &mut state.work)
    };
    if let Err(error) = peers {
        let retired = state.work.take();
        retire(retired, retirement.as_deref_mut());
        if let Some(stroke) = state.stroke.as_mut() {
            stroke.cancelled = true;
            stroke.dabs.clear();
        } else if state.session.is_some() {
            state.commit_failed = true;
        }
        state.notice = state.stroke_error(error);
        state.bump();
        return;
    }
    let cancelled_open = state.work.as_ref().is_some_and(|work| work.cancel.load(Ordering::Acquire)
        && (state.session.is_none() || work.reload.is_some()));
    if let Some(Work { key, cancel, phase: WorkPhase::RegisterHeat { result, identity, .. }, .. }) = state.work.as_ref()
        && state.session.as_ref().is_none_or(|session| session.stale || session.key != *key
            || !std::ptr::eq(identity.document.as_ptr(), Arc::as_ptr(&session.doc))
            || session.drafts.get(result.surface).is_none_or(|draft|
                !std::ptr::eq(identity.before.as_ptr(), Arc::as_ptr(&draft.weights))))
        {
            cancel.store(true, Ordering::Release);
        }
    if let Some((key, result, peer_heat)) = poll_work(&mut state.work, &mut meshes, retirement.as_deref_mut()) {
        if cancelled_open {
            // 计算可能早于取消完成。整份读取结果留在后台释放，不能覆盖新选择或显示过期的提示。
            retire((result, peer_heat), retirement.as_deref_mut());
            state.bump();
            return;
        }
        match result {
            Ok(Outcome::Open { key, gltf, mut prepared, source, owner }) if target.matches(&key)
                && target.owner(&key) == Some(owner)
                && target.preview.displayed_model_document(&source).is_some_and(|shown|
                    shown.root == owner.root && shown.generation == owner.generation && shown.gltf == gltf)
                && animation.as_deref().is_some_and(|animation| {
                    let path = key.root.join(&key.path);
                    animation.active.as_deref() == Some(path.as_path())
                        && animation.model_generation.as_ref().is_some_and(|(current, generation)| current == &path && *generation == owner.generation)
                        && animation.sessions.get(&path).is_some_and(|session| !session.source_changed && Arc::ptr_eq(&session.document, &source))
                }) => {
                let preserve_selection = state.refresh_selection && state.asset_selection_source.as_ref()
                    .is_some_and(|expected| std::ptr::eq(expected.as_ptr(), Arc::as_ptr(&source)));
                let restored = prepared.restored_from.as_ref().zip(state.session.as_ref()).is_some_and(|(document, session)|
                    !session.stale && session.key == key && Arc::ptr_eq(document, &session.doc));
                if preserve_selection != restored || prepared.restored_from.is_some() != restored {
                    // 新文档、旧会话及冻结数据必须属于同一事务；不能用迟到快照覆盖草稿。
                    AsyncComputeTaskPool::get().spawn(async move { drop((prepared, peer_heat)) }).detach();
                    state.notice = "权重会话或保存回执已变化，旧草稿仍保留".into();
                    state.bump();
                    return;
                }
                if prepared.pose_sources_verified && let Some(handoff) = state.pose_handoff.as_mut()
                    && handoff.key == key && std::ptr::eq(handoff.model.as_ptr(), Arc::as_ptr(&source))
                { handoff.verified = true; }
                let baselines = std::mem::take(&mut prepared.baseline_handles);
                let mut next = Session::with_prepared(key, gltf, prepared, source, owner);
                let mut preserve_baseline = false;
                if let Some(previous) = state.session.take() {
                    if previous.key == next.key {
                        preserve_baseline = preserve_selection;
                        next.inherit_settings(&previous, preserve_selection);
                    }
                    AsyncComputeTaskPool::get().spawn(async move { drop(previous) }).detach();
                }
                if !preserve_baseline {
                    state.baseline_revision = state.baseline_revision.wrapping_add(1);
                    state.asset_selection_source = None;
                }
                draw.replace_baselines(baselines, &next.key, state.baseline_revision, retirement.as_deref_mut());
                state.session = Some(next);
                state.refresh_selection = false;
                state.commit_failed = false;
                state.refresh = true;
                state.notice.clear();
                if state.pose_return.is_some() {
                    activate_weights(&mut state, &mut sidebar);
                }
            }
            Ok(Outcome::Open { key, prepared, .. }) if target.matches(&key) => {
                // 读取期间作者草稿可能刚被修改；不能把迟到的磁盘版本当作新会话。
                AsyncComputeTaskPool::get().spawn(async move { drop(prepared) }).detach();
                state.pose_return = None;
                state.notice = "读取期间模型的作者草稿或来源已变化，请先处理后再打开权重".into();
            }
            Ok(Outcome::Open { prepared, .. }) => {
                AsyncComputeTaskPool::get().spawn(async move { drop(prepared) }).detach();
            }
            Ok(Outcome::Locks { document, skin, before, result }) => {
                let current = state.session.as_ref().is_some_and(|session| session.key == key
                    && !session.stale && target.matches(&key) && target.projection_ready(session)
                    && !source_conflict(animation.as_deref(), session)
                    && current_locks(session, &document, skin, &before));
                match result {
                    Ok(after) if current => {
                        state.session.as_mut().expect("已核对会话").locks.insert(skin, after);
                        state.notice.clear();
                    }
                    Err(error) if current => state.notice = error,
                    result => { AsyncComputeTaskPool::get().spawn(async move { drop((document, before, result)) }).detach(); }
                }
            }
            Ok(Outcome::Apply { result, reason, identity }) => {
                let posed = match &reason {
                    Reason::Problem(gesture, epoch) | Reason::PosedStroke(gesture, epoch) => Some((gesture, *epoch)),
                    _ => None,
                };
                if let Some((gesture, epoch)) = posed {
                    let stroke = state.stroke.as_ref().filter(|stroke| !stroke.cancelled
                        && stroke.matches_pose(gesture));
                    let confirmed = matches!(&reason, Reason::PosedStroke(..))
                        && stroke.is_some_and(|stroke| stroke.released);
                    let current = state.session.as_ref().is_some_and(|session| {
                        !session.stale && target.matches(&session.key) && session.key == key
                            && (session.surface, session.joint) == (result.surface, result.joint)
                            && target.projection_ready(session) && !source_conflict(animation.as_deref(), session)
                            && binding.as_deref().is_some_and(|binding| target.pose_projection_ready(&session.source, binding))
                            && readback.hierarchy_current(&draw)
                            && draw.pose_parts(&session.key, gesture.root).is_some_and(|(shown, _)| shown == epoch)
                            && animation.as_deref().zip(motion.as_deref()).zip(binding.as_deref())
                                .is_some_and(|((animation, motion), binding)|
                                    gesture.current(animation, motion, binding, &session.key.path)
                                        && readback.current(gesture, binding))
                    }) && (sidebar.right == EditorRightSidebarTab::Weights || confirmed) && meshes.is_some()
                        && (!matches!(&reason, Reason::PosedStroke(..)) || stroke.is_some());
                    if !current {
                        if matches!(&reason, Reason::PosedStroke(..)) && let Some(stroke) = state.stroke.as_mut() {
                            stroke.cancelled = true;
                            stroke.dabs.clear();
                        }
                        state.notice = "姿态或模型已切换，本次操作已取消".into();
                        retire((result, peer_heat), retirement.as_deref_mut());
                        state.bump();
                        return;
                    }
                }
                if let Reason::Problem(gesture, _) = &reason {
                    // 迟到选区不能替换其他模型、动作或静置草稿；未命中时保留先前选区。
                    if result.picked_vertex.is_none()
                        || animation
                            .as_deref_mut()
                            .is_none_or(|animation| !animation.show_weight_rest(gesture.bookmark.frame))
                    {
                        state.notice = if result.picked_vertex.is_none() {
                            "问题帧未命中顶点".into()
                        } else {
                            "问题帧已切换，请重新点选".into()
                        };
                        retire((result, peer_heat), retirement.as_deref_mut());
                        state.bump();
                        return;
                    }
                    state.problem = Some(gesture.bookmark);
                }
                let applies = meshes.is_some() && state.session.as_ref().is_some_and(|session| {
                    let exact = session.key == key
                        && std::ptr::eq(identity.document.as_ptr(), Arc::as_ptr(&session.doc))
                        && session.drafts.get(result.surface).is_some_and(|draft|
                            std::ptr::eq(identity.before.as_ptr(), Arc::as_ptr(&draft.weights)));
                    let shown = (session.surface, session.joint) == (result.surface, result.joint)
                        && !session.stale && target.projection_ready(session)
                        && !source_conflict(animation.as_deref(), session);
                    exact && (shown || matches!(&reason, Reason::Rollback))
                });
                if applies {
                    if let Reason::PosedStroke(gesture, _) = &reason
                        && let Some(stroke) = state.stroke.as_mut()
                    {
                        // 记录刚被验证的显示凭据，后续等待模型事务时继续防止换帧或换源。
                        stroke.problem = Some(gesture.clone());
                    }
                    let meshes = meshes.as_deref_mut().expect("已确认网格资源");
                    let session = state.session.as_mut().expect("已确认调权会话");
                    if let Some(previous) = session.set_weights(result.surface, result.weights) {
                        retire(previous, retirement.as_deref_mut());
                    }
                    let draft = &mut session.drafts[result.surface];
                    let previous_selection = std::mem::replace(&mut draft.selection, result.selection);
                    if !Arc::ptr_eq(&previous_selection, &draft.selection) {
                        retire(previous_selection, retirement.as_deref_mut());
                    }
                    if Arc::ptr_eq(
                        &draft.weights,
                        &session.doc.surface(result.surface).original,
                    ) {
                        draft.shaded = None;
                        if let Some(mesh) = result.shaded { retire(mesh, retirement.as_deref_mut()); }
                    } else if let Some(mesh) = result.shaded {
                        draft.shaded = Some(meshes.add(mesh));
                    }
                    let skin = session.doc.surface(result.surface).skin.index;
                    let selected_heat = meshes.add(result.heat);
                    let mut refresh_heat = false;
                    if !identity.full_heat && let Some(map) = session.heatmap.as_mut().filter(|map| (map.skin, map.joint) == (skin, result.joint)) {
                        // 同骨骼的增量刷新最多补前一个活动图元，无需重建整表。
                        map.surface = result.surface;
                        map.meshes.extend(peer_heat);
                        map.meshes.insert(result.surface, selected_heat);
                    } else if identity.full_heat {
                        // 关联句柄逐帧登记成完整表；最后一帧只交换所有权。
                        let mut complete = HeatMap { skin, joint: result.joint, surface: result.surface, meshes: peer_heat };
                        complete.meshes.insert(result.surface, selected_heat);
                        if let Some(previous) = session.heatmap.replace(complete) {
                            retire(previous, retirement.as_deref_mut());
                        }
                    } else {
                        // 增量目标已换代时不能把单图元结果伪装成完整蒙皮热图。
                        retire((peer_heat, selected_heat, session.heatmap.take()), retirement.as_deref_mut());
                        refresh_heat = true;
                    }
                    match reason {
                        Reason::Problem(gesture, _) => {
                            session.original = false;
                            state.notice = format!(
                                "已在静置姿势选中 {} 个顶点 · 问题帧 {:.3} 秒",
                                draft.selection.len(),
                                gesture.bookmark.frame.time
                            );
                        }
                        Reason::Edit => {
                            state.notice = if result.changed > 0 {
                                format!("已修正 {} 个顶点", result.changed)
                            } else {
                                "选区权重已符合设定或受到锁定与唯一影响保护".into()
                            };
                        }
                        _ => {}
                    }
                    if refresh_heat { state.refresh = true; }
                } else {
                    // 被取消或来源失效的结果可能包含整份顶点数组和热图，不能在帧内析构。
                    retire((result, peer_heat), retirement.as_deref_mut());
                }
            }
            Err(error) => {
                retire(peer_heat, retirement.as_deref_mut());
                if let Some(handoff) = state.pose_handoff.take() {
                    if let Some(animation) = animation.as_deref_mut() {
                        cancel_pose_handoff(&mut state, animation, handoff);
                    } else {
                        state.pose_return = None;
                        state.problem = None;
                    }
                }
                if let Some(stroke) = state.stroke.as_mut() {
                    // 一批失败时不能提交先前批次；沿用整笔取消的回滚路径。
                    stroke.cancelled = true;
                    stroke.dabs.clear();
                } else if state.session.is_none() {
                    state.pose_return = None;
                } else {
                    state.commit_failed = true;
                }
                state.notice = state.stroke_error(error);
            }
        }
        state.bump();
    }
    if !state.busy() && !state.commit_failed
        && let (Some(animation), Some(session)) = (animation.as_deref(), state.session.as_ref())
        && !session.dirty() && !session.stale && target.matches(&session.key)
        && (source_conflict(Some(animation), session) || !target.projection_ready(session))
        && let Some(key) = target.key()
        && let Some(owner) = target.owner(&key)
        && let Some(source) = frozen_source(animation, &key, owner)
        && target.preview.displayed_model_document(&source).is_some()
    {
        open(&mut state, key, owner, None, &target, &mut sidebar, *operations, Some(animation), true, None);
    }
    if !state.busy() && state.refresh && state.session.as_ref().is_some_and(|session| target.projection_ready(session)) {
        state.refresh = false;
        queue(&mut state, Operation::Refresh, Reason::Display);
    }
    if state.work.is_none() && state.capture.is_none()
        && let Some(stroke) = state.stroke.as_mut()
    {
        let mut finish = stroke.cancelled;
        if !finish && stroke.brush.tool.paint() {
            if stroke.released {
                stroke.advance(stroke.latest, true);
            }
            if !stroke.dabs.is_empty() {
                let dabs = stroke
                    .dabs
                    .drain(..stroke.dabs.len().min(BATCH_DABS))
                    .collect();
                let view = stroke.view;
                let brush = stroke.brush.clone();
                if let Some(gesture) = stroke.problem.clone() {
                    // 每批都读取当前显示权重；上一批改变了网格后不能继续使用旧顶点位置。
                    state.capture = Some(super::posed::Sampling::Motion(Capture::paint(gesture, view, dabs, brush)));
                } else {
                    queue(&mut state, Operation::Paint { view, dabs, brush, pose: None }, Reason::Stroke);
                }
                return;
            }
            finish = stroke.released;
        }
        if finish {
            let stroke = state.stroke.take().expect("有一笔结束的手势");
            let mut confirmed_pose = None;
            if let Some(session) = state
                .session
                .as_mut()
                .filter(|session| session.surface == stroke.surface
                    && std::ptr::eq(stroke.document.as_ptr(), Arc::as_ptr(&session.doc)))
            {
                let after = session.drafts[stroke.surface].weights.clone();
                if stroke.cancelled {
                    if !Arc::ptr_eq(&stroke.before, &after) {
                        if session.stale {
                            // 来源失效不应留下被取消笔画的前几批；共享数组可直接回到按下时版本。
                            if let Some(previous) = session.set_weights(stroke.surface, stroke.before.clone()) {
                                retire(previous, retirement.as_deref_mut());
                            }
                            state.refresh = true;
                        } else {
                            queue(&mut state, Operation::History(stroke.before.clone()), Reason::Rollback);
                        }
                    }
                } else if stroke.released
                    && !Arc::ptr_eq(&stroke.before, &after)
                    && let Some(gesture) = stroke.problem.as_ref()
                {
                    confirmed_pose = Some(ConfirmedPoseStroke { key: session.key.clone(),
                        document: Arc::downgrade(&session.doc), revision: session.weights_revision(),
                        gesture: gesture.clone() });
                }
            }
            if let Some(confirmed) = confirmed_pose { state.confirmed_pose_stroke = Some(confirmed); }
            // 一笔结束时的旧数组和锁表也可能是最后引用；统一交后台释放。
            retire(stroke, retirement.as_deref_mut());
            state.bump();
        }
    }
    let confirmed = state.confirmed_pose_stroke.as_ref().is_some_and(|confirmed| {
        state.session.as_ref().is_some_and(|session| session.key == confirmed.key && !session.stale
            && std::ptr::eq(confirmed.document.as_ptr(), Arc::as_ptr(&session.doc))
            && session.weights_revision() == confirmed.revision && target.matches(&session.key)
            && target.projection_ready(session) && !source_conflict(animation.as_deref(), session)
            && animation.as_deref().zip(motion.as_deref()).zip(binding.as_deref())
                .is_some_and(|((animation, motion), binding)|
                    target.pose_projection_ready(&session.source, binding)
                        && confirmed.gesture.current(animation, motion, binding, &session.key.path)
                        && readback.current(&confirmed.gesture, binding)))
    });
    if state.confirmed_pose_stroke.is_some() && !confirmed {
        state.confirmed_pose_stroke = None;
        state.commit_failed = true;
        state.notice = "动作帧或模型已变化，本笔未进入历史，权重草稿仍保留".into();
        state.bump();
    }
    if (sidebar.right == EditorRightSidebarTab::Weights || confirmed)
        && let Some(animation) = animation.as_deref_mut()
    {
        commit_weights(&mut state, &target, animation);
        if state.work.is_some() || state.commit.is_some() || state.commit_failed
            || state.session.as_ref().is_none_or(|session| !session.dirty())
        {
            state.confirmed_pose_stroke = None;
        }
    }
}

pub(super) fn sync_sidebar(
    state: Res<WeightEditor>,
    target: Target,
    mut sidebar: ResMut<SceneEditorSidebarState>,
) {
    let available = state
        .session
        .as_ref()
        .is_some_and(|session| target.matches(&session.key))
        || state
            .work
            .as_ref()
            .is_some_and(|work| target.matches(&work.key));
    if sidebar.weight_available != available {
        sidebar.weight_available = available;
        if !available && sidebar.right == EditorRightSidebarTab::Weights {
            sidebar.reveal_asset_properties();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use feathrise_editor_animation_model::{data::AnimationDocument, resources::{PendingAction, Session as AnimationSession}};
    use feathrise_editor_glb_model::weights::{Joint, Skin, SurfaceInfo, VertexWeights, WeightDocument, Prepared};

    struct TestWeights(SurfaceInfo);
    impl WeightDocument for TestWeights {
        fn surface_count(&self) -> usize { 1 }
        fn surface(&self, _: usize) -> &SurfaceInfo { &self.0 }
        fn rigid_count(&self) -> usize { 0 }
        fn rigid_primitive(&self, _: usize) -> (usize, usize) { unreachable!() }
        fn rest_positions(&self, _: usize) -> &[Vec3] { &[] }
        fn rest_visible(&self, _: Ray3d, _: Vec3, _: f32) -> bool { false }
        fn prepare(&self, request: EditRequest, _: &AtomicBool) -> Result<Prepared, String> {
            let weights = match request.operation {
                Operation::History(weights) => weights,
                Operation::Refresh => request.before,
                _ => return Err("模拟画笔计算失败".into()),
            };
            Ok(Prepared {
                surface: request.surface, joint: request.joint, weights, selection: request.selection, picked_vertex: None,
                shaded: None, heat: Mesh::new(bevy::mesh::PrimitiveTopology::TriangleList,
                    bevy::asset::RenderAssetUsages::MAIN_WORLD), peer_heat: Vec::new(), changed: 1,
            })
        }
        fn encode_bytes(&self, _: &[Arc<[VertexWeights]>], _: &AtomicBool) -> Result<Arc<Vec<u8>>, String> { unreachable!() }
    }

    #[test]
    fn idle_and_waiting_weight_poll_do_not_mark_mesh_assets_changed() {
        use feathrise_editor_glb_model::GlbTask;

        fn unused_load(_: Arc<feathrise_editor_animation_model::data::GlbStructure>, _: usize, _: Arc<AtomicBool>)
            -> GlbTask<Arc<dyn WeightDocument>> { unreachable!() }
        AsyncComputeTaskPool::get_or_init(Default::default);
        let mut app = App::new();
        app.add_plugins(MinimalPlugins).add_message::<AssetEvent<Gltf>>()
            .init_resource::<AssetPreviewWorkspace>().init_resource::<AssetPreviewState>()
            .init_resource::<VegetationPresetEditorState>().init_resource::<DocumentState>()
            .init_resource::<SceneEditorState>().init_resource::<SceneEditorSidebarState>()
            .init_resource::<WeightPreview>().init_resource::<WeightEditor>().init_resource::<Assets<Mesh>>()
            .insert_resource(WeightOperations { load_structure: unused_load }).add_systems(Update, poll);
        app.update();
        let tick = app.world().get_resource_ref::<Assets<Mesh>>().unwrap().last_changed();
        for _ in 0..3 {
            app.update();
            assert_eq!(app.world().get_resource_ref::<Assets<Mesh>>().unwrap().last_changed(), tick);
        }
        // 同一真实 poll 等待计算任务时也不得伪造网格改动。
        let (sender, receiver) = std::sync::mpsc::sync_channel::<Result<Outcome, String>>(1);
        let task = AsyncComputeTaskPool::get().spawn(async move { receiver.recv().unwrap() });
        let key = Key { root: Default::default(), path: "fixture.glb".into(), tab: 1 };
        app.world_mut().resource_mut::<WeightEditor>().work = Some(Work { key: key.clone(),
            cancel: Arc::new(AtomicBool::new(false)), phase: WorkPhase::Compute(task), reload: None });
        for _ in 0..3 {
            app.update();
            assert_eq!(app.world().get_resource_ref::<Assets<Mesh>>().unwrap().last_changed(), tick);
        }
        sender.send(Err("测试完成".into())).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while app.world().resource::<WeightEditor>().work.is_some() {
            app.update();
            assert_eq!(app.world().get_resource_ref::<Assets<Mesh>>().unwrap().last_changed(), tick);
            assert!(std::time::Instant::now() < deadline, "权重任务未结束");
            std::thread::yield_now();
        }
        let mesh = || Mesh::new(bevy::mesh::PrimitiveTopology::TriangleList, bevy::asset::RenderAssetUsages::MAIN_WORLD);
        let prepared = Prepared { surface: 0, joint: 0, weights: Arc::from([]), selection: Arc::from([]), picked_vertex: None,
            shaded: None, heat: mesh(), peer_heat: vec![(0, mesh())], changed: 0 };
        let (_, session, _, _, _, _) = super::super::posed::tests::large_capture();
        let identity = ApplyIdentity { document: Arc::downgrade(&session.doc),
            before: Arc::downgrade(&session.drafts[0].weights), full_heat: true };
        // 热图只允许登记在仍持有同一文档和原权重的当前会话。
        let key = session.key.clone();
        app.world_mut().resource_mut::<WeightEditor>().session = Some(session);
        app.world_mut().resource_mut::<WeightEditor>().work = Some(Work { key,
            cancel: Arc::new(AtomicBool::new(false)), phase: WorkPhase::RegisterHeat {
                result: prepared, reason: Reason::Display, identity, handles: BTreeMap::new(),
            }, reload: None });
        app.update();
        assert_ne!(app.world().get_resource_ref::<Assets<Mesh>>().unwrap().last_changed(), tick,
            "实际登记热力网格必须发布资源变更");
    }

    #[test]
    fn background_lock_copy_cancels_and_stale_snapshot_cannot_overwrite_current_locks() {
        let large = vec![false; 65_537];
        let updated = toggled_locks(&large, 65_536, &AtomicBool::new(false)).unwrap();
        assert!(updated[65_536] && !large[65_536]);
        assert!(toggled_locks(&large, 65_536, &AtomicBool::new(true)).is_err());
        let (_, mut session, _, _, _, _) = super::super::posed::tests::large_capture();
        let skin = session.doc.surface(session.surface).skin.index;
        let document = Arc::downgrade(&session.doc);
        let before = session.current_locks().clone();
        assert!(current_locks(&session, &document, skin, &before));
        session.locks.insert(skin, Arc::new(vec![false; before.len()]));
        assert!(!current_locks(&session, &document, skin, &before));
    }

    #[test]
    fn saved_model_rebases_hidden_weight_session_without_stealing_sidebar_or_draft() {
        saved_model_rebase(false);
    }

    #[test]
    fn scene_weight_save_keeps_selection_and_placement_without_opening_a_file() {
        saved_model_rebase(true);
    }

    fn saved_model_rebase(mounted: bool) {
        use feathrise_editor_animation_model::media::{AssetPreviewModelSession, DisplayedModelDocument, ExpandedAssetPreview};
        use feathrise_editor_core::PresetWorkspaceTab;
        use feathrise_editor_glb_model::GlbTask;

        fn make_weights() -> Arc<dyn WeightDocument> {
            let original: Arc<[VertexWeights]> = vec![VertexWeights { joints: [0; 4], weights: [1.0, 0.0, 0.0, 0.0] }].into();
            let skin = Arc::new(Skin { index: 0, joints: vec![Joint { node: 0, name: "bone".into(), parent: None,
                opposite: None, rest: Vec3::ZERO }], inverse_bindposes: vec![Mat4::IDENTITY], mirror: None });
            Arc::new(TestWeights(SurfaceInfo { node: 0, mesh: 0, primitive: 0, name: "part".into(), skin, original }))
        }
        fn load(_: Arc<feathrise_editor_animation_model::data::GlbStructure>, _: usize, _: Arc<AtomicBool>)
            -> GlbTask<Arc<dyn WeightDocument>> { Box::pin(async { Ok(make_weights()) }) }

        AsyncComputeTaskPool::get_or_init(Default::default);
        let mut json = br#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[0]}],"nodes":[{}]}"#.to_vec();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut bytes = b"glTF".to_vec();
        bytes.extend(2_u32.to_le_bytes());
        bytes.extend((20_u32 + json.len() as u32).to_le_bytes());
        bytes.extend((json.len() as u32).to_le_bytes());
        bytes.extend(b"JSON");
        bytes.extend(json);
        let folder = std::env::temp_dir().join(format!("feathrise-weight-rebase-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&folder).unwrap();
        let folder = folder.canonicalize().unwrap();
        let path = folder.join("fixture.glb");
        std::fs::write(&path, bytes).unwrap();
        let model = AnimationSession::new(AnimationDocument::load(&path).unwrap());
        let old = model.document.clone();
        let mut changed = (*old).clone();
        Edit::AppendClip(Arc::new(changed.create_clip().unwrap())).apply(&mut changed, true).unwrap();
        let next = Arc::new(changed);
        let root = Entity::PLACEHOLDER;
        let owner = ModelEditOwner { tab: 1, root, generation: 1 };
        let key = Key { root: folder.clone(), path: "fixture.glb".into(), tab: 1 };
        let gltf = Handle::default();
        let mut session = Session::new(key, gltf.clone(), make_weights(), old, owner);
        session.drafts[0].selection = vec![0].into();
        let original = session.drafts[0].original.clone();
        let state = WeightEditor { session: Some(session), refresh_selection: true,
            asset_selection_source: Some(Arc::downgrade(&next)), ..default() };
        let mut animation = AnimationEditorState { active: Some(path.to_owned()),
            model_generation: Some((path.to_owned(), 1)), ..default() };
        animation.sessions.insert(path.to_owned(), model);
        animation.sessions.get_mut(&path).unwrap().document = next.clone();
        let mut preview = AssetPreviewState { selected_path: Some("fixture.glb".into()), render_visible: true,
            content: AssetPreviewContent::Model { handle: default(), root, phase: AssetPreviewPhase::Ready },
            model: Some(AssetPreviewModelSession::new(1, gltf.clone())),
            displayed_document: Some(DisplayedModelDocument { document: next.clone(), root, generation: 1, gltf,
                scene: default(), valid: true, complete_root: true }), ..default() };
        preview.model.as_mut().unwrap().scene_ready = true;
        let mut media = AssetPreviewWorkspace::default();
        let mut workspace = VegetationPresetEditorState::default();
        preview.selected_tab = Some(1);
        if mounted {
            workspace.workspace.active_tab = PresetWorkspaceTab::Scene;
            media.scene_animation = Some(feathrise_editor_animation_model::media::SceneAnimationTarget {
                id: 1, path: "fixture.glb".into(), scene: feathrise_scene_content::SceneId("scene".into()),
                asset_root: folder.clone(), instance: "rig".into(), index: 0, root,
                world: Mat4::from_translation(Vec3::X), layer: 0, model_tool: true,
            });
            preview.render_visible = false;
            preview.scene_animation_tab = Some(1);
            preview.scene_tool_layer = Some(0);
            assert!(state.mounted_tool(&preview));
        } else {
            media.expanded = Some(ExpandedAssetPreview { id: 1, path: "fixture.glb".into(),
                return_tab: PresetWorkspaceTab::Scene, view: default(), image: default(),
                framed: false, target: default(), audio_position: 0.0 });
            media.central_active = true;
            workspace.workspace.active_tab = PresetWorkspaceTab::AssetPreview;
            assert!(!state.mounted_tool(&preview));
        }
        let mut documents = DocumentState::default();
        documents.set_asset_root_for_tests(folder.clone());
        let mut sidebar = SceneEditorSidebarState::default();
        sidebar.right = EditorRightSidebarTab::Scene;
        let mut app = App::new();
        app.add_plugins(MinimalPlugins).add_message::<AssetEvent<Gltf>>()
            .insert_resource(media).insert_resource(workspace).insert_resource(documents)
            .init_resource::<SceneEditorState>().init_resource::<WeightPreview>().init_resource::<Assets<Mesh>>()
            .insert_resource(WeightOperations { load_structure: load }).insert_resource(state)
            .insert_resource(preview).insert_resource(sidebar).insert_resource(animation).add_systems(Update, poll);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            app.update();
            let state = app.world().resource::<WeightEditor>();
            if state.session.as_ref().is_some_and(|session| Arc::ptr_eq(&session.source, &next)) { break; }
            assert!(std::time::Instant::now() < deadline, "保存后的权重会话未更新");
            std::thread::yield_now();
        }
        let state = app.world().resource::<WeightEditor>();
        let session = state.session.as_ref().unwrap();
        assert_eq!(app.world().resource::<SceneEditorSidebarState>().right, EditorRightSidebarTab::Scene);
        assert_eq!(&*session.drafts[0].selection, &[0]);
        assert!(Arc::ptr_eq(&session.drafts[0].original, &original));
        // 第一次重基线结束后执行真实文件保存；精确保存回执继续带上选区与原始对照。
        let (saved, published) = next.save_rebased_with_publication(&path);
        assert!(published);
        let saved = Arc::new(saved.unwrap());
        {
            let mut animation = app.world_mut().resource_mut::<AnimationEditorState>();
            animation.sessions.get_mut(&path).unwrap().document = saved.clone();
            animation.saved_document_transition = Some((Arc::downgrade(&next), Arc::downgrade(&saved)));
        }
        app.world_mut().resource_mut::<AssetPreviewState>().displayed_document.as_mut().unwrap().document = saved.clone();
        loop {
            app.update();
            let state = app.world().resource::<WeightEditor>();
            if state.session.as_ref().is_some_and(|session| Arc::ptr_eq(&session.source, &saved)) { break; }
            assert!(std::time::Instant::now() < deadline, "保存后的选区回执未被采用");
            std::thread::yield_now();
        }
        let session = app.world().resource::<WeightEditor>().session.as_ref().unwrap();
        assert_eq!(&*session.drafts[0].selection, &[0]);
        assert!(Arc::ptr_eq(&session.drafts[0].original, &original));
        loop {
            let state = app.world().resource::<WeightEditor>();
            if !state.busy() && !state.refresh { break; }
            assert!(std::time::Instant::now() < deadline, "保存后的预览刷新未结束");
            app.update();
            std::thread::yield_now();
        }
        // 恢复读取在途时换源：即使任务晚到返回成功，也不能释放单槽或采用旧文档。
        let (key, gltf, weight_document, revision) = {
            let state = app.world().resource::<WeightEditor>();
            let session = state.session.as_ref().unwrap();
            (session.key.clone(), session.gltf.clone(), session.doc.clone(), state.revision)
        };
        let (release, wait) = std::sync::mpsc::sync_channel::<()>(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let task_key = key.clone();
        let task_gltf = gltf.clone();
        let task_source = saved.clone();
        let task = AsyncComputeTaskPool::get().spawn(async move {
            wait.recv().unwrap();
            let prepared = PreparedSession::new(make_weights(), &AtomicBool::new(false))?;
            Ok(Outcome::Open { key: task_key, gltf: task_gltf, prepared, source: task_source, owner })
        });
        {
            let mut state = app.world_mut().resource_mut::<WeightEditor>();
            state.refresh_selection = true;
            state.work = Some(Work { key, cancel: cancel.clone(), phase: WorkPhase::Compute(task),
                reload: Some(ReloadIdentity { source: Arc::downgrade(&saved), document: Arc::downgrade(&weight_document),
                    gltf, owner, revision }) });
        }
        app.update();
        assert!(!cancel.load(Ordering::Acquire), "同版恢复任务不应被提前取消");
        let unrelated = Arc::new((*saved).clone());
        app.world_mut().resource_mut::<AnimationEditorState>().sessions.get_mut(&path).unwrap().document = unrelated.clone();
        app.world_mut().resource_mut::<AssetPreviewState>().displayed_document.as_mut().unwrap().document = unrelated.clone();
        app.update();
        {
            let state = app.world().resource::<WeightEditor>();
            assert!(cancel.load(Ordering::Acquire) && state.work.as_ref().is_some_and(|work| Arc::ptr_eq(&work.cancel, &cancel)));
            assert!(!state.commit_failed && Arc::ptr_eq(&state.session.as_ref().unwrap().doc, &weight_document));
        }
        release.send(()).unwrap();
        loop {
            app.update();
            let state = app.world().resource::<WeightEditor>();
            if state.work.as_ref().is_none_or(|work| !Arc::ptr_eq(&work.cancel, &cancel)) { break; }
            assert!(std::time::Instant::now() < deadline, "已取消的恢复任务未真正退出");
            std::thread::yield_now();
        }
        let state = app.world().resource::<WeightEditor>();
        assert!(!state.commit_failed && Arc::ptr_eq(&state.session.as_ref().unwrap().doc, &weight_document));
        assert_eq!(state.session.as_ref().unwrap().drafts[0].selection.as_ref(), &[0]);
        // 没有精确保存回执的另一个结构版本即使顶点数相同，也不能沿用旧选区。
        loop {
            app.update();
            let state = app.world().resource::<WeightEditor>();
            if state.session.as_ref().is_some_and(|session| Arc::ptr_eq(&session.source, &unrelated)) { break; }
            assert!(std::time::Instant::now() < deadline, "其他文档版本未完成重读");
            std::thread::yield_now();
        }
        assert!(app.world().resource::<WeightEditor>().session.as_ref().unwrap().drafts[0].selection.is_empty());
        // 新来源再变化时，已有未保存笔画不能被后台重建替换。
        let edited: Arc<[VertexWeights]> = vec![VertexWeights { joints: [0; 4], weights: [0.5, 0.5, 0.0, 0.0] }].into();
        let _ = app.world_mut().resource_mut::<WeightEditor>().session.as_mut().unwrap().set_weights(0, edited.clone());
        let later = Arc::new((*unrelated).clone());
        app.world_mut().resource_mut::<AnimationEditorState>().sessions.get_mut(&path).unwrap().document = later.clone();
        app.world_mut().resource_mut::<AssetPreviewState>().displayed_document.as_mut().unwrap().document = later;
        app.update();
        let session = app.world().resource::<WeightEditor>().session.as_ref().unwrap();
        assert!(Arc::ptr_eq(&session.drafts[0].weights, &edited) && session.dirty());
        assert!(Arc::ptr_eq(&session.source, &unrelated));
        assert_eq!(app.world().resource::<SceneEditorSidebarState>().right, EditorRightSidebarTab::Scene);
        if mounted {
            let media = app.world().resource::<AssetPreviewWorkspace>();
            assert!(!media.has_tabs() && media.scene_tool_active());
            assert_eq!(media.scene_animation.as_ref().unwrap().world, Mat4::from_translation(Vec3::X));
        }
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(folder).unwrap();
    }

    #[test]
    fn failed_posed_brush_batch_rolls_back_previous_batches() {
        use feathrise_editor_animation_model::media::{AssetPreviewModelSession, DisplayedModelDocument};
        use feathrise_editor_core::view_projection::ViewProjection;
        use feathrise_editor_glb_model::GlbTask;

        fn unused_load(_: Arc<feathrise_editor_animation_model::data::GlbStructure>, _: usize, _: Arc<AtomicBool>)
            -> GlbTask<Arc<dyn WeightDocument>> { unreachable!() }

        AsyncComputeTaskPool::get_or_init(Default::default);
        let mut json = br#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[0]}],"nodes":[{}]}"#.to_vec();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut bytes = b"glTF".to_vec();
        bytes.extend(2_u32.to_le_bytes());
        bytes.extend((20_u32 + json.len() as u32).to_le_bytes());
        bytes.extend((json.len() as u32).to_le_bytes());
        bytes.extend(b"JSON");
        bytes.extend(json);
        let path = Path::new("fixture.glb");
        let mut document = AnimationDocument::from_glb_bytes(path, bytes).unwrap();
        Edit::AppendClip(Arc::new(document.create_clip().unwrap())).apply(&mut document, true).unwrap();
        let model = AnimationSession::new(document);
        let source = model.document.clone();
        let root = Entity::PLACEHOLDER;
        let mut animation = AnimationEditorState {
            active: Some(path.to_owned()), visible: true, embedded_motion: true,
            model_generation: Some((path.to_owned(), 1)), ..default()
        };
        animation.sessions.insert(path.to_owned(), model);
        let gesture = super::super::posed::Gesture::new(
            Bookmark { frame: animation.weight_frame(0.0).unwrap(), view: default() }, root, std::sync::Weak::new());
        let original: Arc<[VertexWeights]> = vec![VertexWeights { joints: [0; 4], weights: [1.0, 0.0, 0.0, 0.0] }].into();
        let skin = Arc::new(Skin { index: 0, joints: vec![Joint { node: 0, name: "bone".into(), parent: None,
            opposite: None, rest: Vec3::ZERO }], inverse_bindposes: vec![Mat4::IDENTITY], mirror: None });
        let doc = Arc::new(TestWeights(SurfaceInfo { node: 0, mesh: 0, primitive: 0, name: "part".into(), skin,
            original: original.clone() }));
        let key = Key { root: Default::default(), path: "fixture.glb".into(), tab: 1 };
        let owner = ModelEditOwner { tab: 1, root, generation: 1 };
        let gltf = Handle::default();
        let mut session = Session::new(key, gltf.clone(), doc, source.clone(), owner);
        session.tool = Tool::Add;
        // 模拟同一笔先前批次已经生效，再让下一批后台计算失败。
        let _ = session.set_weights(0, vec![VertexWeights { joints: [0; 4], weights: [0.5, 0.5, 0.0, 0.0] }].into());
        let brush = session.brush();
        let view = ViewProjection::from_view(Projection::default(), Mat4::IDENTITY, Vec2::splat(100.0), 1.0).unwrap();
        let stroke = Stroke { surface: 0, document: Arc::downgrade(&session.doc), before: original.clone(), brush: brush.clone(), view,
            latest: Vec2::ZERO, last_queued: Vec2::ZERO,
            dabs: Default::default(), extend: false, released: true, cancelled: false, cancelled_by_user: false, problem: Some(gesture.clone()) };
        let mut state = WeightEditor { session: Some(session), stroke: Some(stroke), ..default() };
        queue(&mut state, Operation::Paint { view, dabs: vec![Vec2::ZERO], brush, pose: Some(Vec::new()) },
            Reason::PosedStroke(gesture, 1));

        let mut preview = AssetPreviewState {
            content: AssetPreviewContent::Model { handle: default(), root, phase: AssetPreviewPhase::Ready },
            render_visible: true, model: Some(AssetPreviewModelSession::new(1, gltf.clone())),
            displayed_document: Some(DisplayedModelDocument { document: source, root, generation: 1, gltf,
                scene: default(), valid: true, complete_root: true }), ..default()
        };
        preview.model.as_mut().unwrap().scene_ready = true;
        let mut sidebar = SceneEditorSidebarState::default();
        sidebar.right = EditorRightSidebarTab::Weights;
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_message::<AssetEvent<Gltf>>()
            .init_resource::<AssetPreviewWorkspace>()
            .init_resource::<VegetationPresetEditorState>()
            .init_resource::<DocumentState>()
            .init_resource::<SceneEditorState>()
            .init_resource::<WeightPreview>()
            .init_resource::<Assets<Mesh>>()
            .insert_resource(WeightOperations { load_structure: unused_load })
            .insert_resource(state)
            .insert_resource(preview)
            .insert_resource(sidebar)
            .insert_resource(animation)
            .add_systems(Update, poll);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            app.update();
            let state = app.world().resource::<WeightEditor>();
            if state.work.is_none() && state.stroke.is_none() { break; }
            assert!(std::time::Instant::now() < deadline, "画笔回滚任务未完成");
            std::thread::yield_now();
        }
        let state = app.world().resource::<WeightEditor>();
        let session = state.session.as_ref().unwrap();
        assert!(Arc::ptr_eq(&session.drafts[0].weights, &original));
        assert!(!session.dirty() && !state.commit_failed);
        assert!(state.notice.contains("模拟画笔计算失败"));
    }

    #[test]
    fn rejected_weight_transaction_keeps_the_exact_unsaved_stroke() {
        let folder = std::env::temp_dir().join(format!("feathrise-weight-rejected-{}-{}",
            std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&folder).unwrap();
        let root = folder.canonicalize().unwrap();
        let path = root.join("model.glb");
        let mut json = br#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[]}],"nodes":[]}"#.to_vec();
        while json.len() % 4 != 0 { json.push(b' '); }
        let mut bytes = b"glTF".to_vec();
        bytes.extend_from_slice(&2u32.to_le_bytes());
        bytes.extend_from_slice(&(20u32 + json.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&(json.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&0x4e4f534au32.to_le_bytes());
        bytes.extend_from_slice(&json);
        std::fs::write(&path, bytes).unwrap();
        let model = AnimationSession::new(AnimationDocument::load(&path).unwrap());
        let source = model.document.clone();
        let mut animation = AnimationEditorState::default();
        animation.sessions.insert(path.clone(), model);
        animation.structure_feedback = Some("画布已切换".into());
        let original: Arc<[VertexWeights]> = vec![VertexWeights { joints: [0; 4], weights: [1.0, 0.0, 0.0, 0.0] }].into();
        let skin = Arc::new(Skin { index: 0, joints: vec![Joint { node: 0, name: "bone".into(), parent: None, opposite: None, rest: Vec3::ZERO }], inverse_bindposes: vec![Mat4::IDENTITY], mirror: None });
        let doc = Arc::new(TestWeights(SurfaceInfo { node: 0, mesh: 0, primitive: 0, name: "part".into(), skin, original }));
        let key = Key { root: root.clone(), path: "model.glb".into(), tab: 1 };
        let owner = ModelEditOwner { tab: 1, root: Entity::PLACEHOLDER, generation: 1 };
        let mut session = Session::new(key.clone(), Handle::default(), doc, source.clone(), owner);
        let edited: Arc<[VertexWeights]> = vec![VertexWeights { joints: [0; 4], weights: [0.5, 0.5, 0.0, 0.0] }].into();
        let _ = session.set_weights(0, edited.clone());
        let revision = session.weights_revision();
        let mut state = WeightEditor { session: Some(session), commit: Some(Commit::Asset { key, source: source.clone(), cursor: 0, revision }), ..default() };
        poll_commit(&mut state, &animation, &mut Vec::new());
        let session = state.session.as_ref().unwrap();
        assert!(state.commit_failed && state.commit.is_none() && session.dirty());
        assert!(Arc::ptr_eq(&session.drafts[0].weights, &edited));
        assert!(Arc::ptr_eq(&session.source, &source));
        assert!(state.notice.contains("画布已切换"));
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn frozen_weight_source_keeps_current_author_draft_and_rejects_other_generations() {
        let folder = std::env::temp_dir().join(format!("feathrise-weight-source-{}-{}",
            std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&folder).unwrap();
        let root = folder.canonicalize().unwrap();
        let path = root.join("model.glb");
        let mut json = br#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[]}],"nodes":[]}"#.to_vec();
        while json.len() % 4 != 0 { json.push(b' '); }
        let mut bytes = b"glTF".to_vec();
        bytes.extend_from_slice(&2u32.to_le_bytes());
        bytes.extend_from_slice(&(20u32 + json.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&(json.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&0x4e4f534au32.to_le_bytes());
        bytes.extend_from_slice(&json);
        std::fs::write(&path, bytes).unwrap();
        let mut animation = AnimationEditorState::default();
        animation.sessions.insert(path.clone(), AnimationSession::new(AnimationDocument::load(&path).unwrap()));
        let key = Key { root: root.clone(), path: "model.glb".into(), tab: 1 };
        let owner = ModelEditOwner { tab: 1, root: Entity::PLACEHOLDER, generation: 2 };
        animation.active = Some(path.clone());
        animation.model_generation = Some((path.clone(), 2));
        let source = animation.sessions[&path].document.clone();
        assert!(Arc::ptr_eq(&frozen_source(&animation, &key, owner).unwrap(), &source));
        // 未保存的作者草稿也必须原样冻结，不能重新读取旧磁盘文件。
        animation.sessions.get_mut(&path).unwrap().saved_cursor = None;
        assert!(Arc::ptr_eq(&frozen_source(&animation, &key, owner).unwrap(), &source));
        animation.sessions.get_mut(&path).unwrap().saved_cursor = Some(0);
        animation.sessions.get_mut(&path).unwrap().source_changed = true;
        assert!(frozen_source(&animation, &key, owner).is_none());
        animation.sessions.get_mut(&path).unwrap().source_changed = false;
        animation.model_generation = Some((path.clone(), 3));
        assert!(frozen_source(&animation, &key, owner).is_none());
        animation.model_generation = Some((path.clone(), 2));
        animation.pending = Some(PendingAction::Reload);
        assert!(frozen_source(&animation, &key, owner).is_none());
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
