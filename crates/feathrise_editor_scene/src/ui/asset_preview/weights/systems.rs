//! 调权入口、目标身份、单槽任务、历史及保存回执。

use feathrise_editor_glb_model::weights::{EditRequest, Operation, Tool, WeightOperations};
use super::{
    super::{
        AssetPreviewNavigation, AssetPreviewState, AssetPreviewWorkspace, DocumentState,
        OpenAssetPreview,
        animation::{AnimationEditorState, AnimationPreviewRuntime},
        gltf_tree,
        rigging::RiggingState,
        types::{AssetPreviewContent, AssetPreviewModelTarget, AssetPreviewPhase},
    },
    panel::Action,
    posed::Bookmark,
    resources::*,
};
use crate::{
    asset_catalog::EditorAssetCatalog,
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
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(SystemParam)]
pub(super) struct Target<'w> {
    pub preview: Res<'w, AssetPreviewState>,
    media: Res<'w, AssetPreviewWorkspace>,
    workspace: Res<'w, VegetationPresetEditorState>,
    documents: Res<'w, DocumentState>,
}

impl Target<'_> {
    pub fn path(&self) -> Option<&str> {
        gltf_tree::central_glb(&self.media, self.workspace.active_tab)
    }

    pub fn root(&self) -> &Path {
        self.documents.asset_root()
    }

    pub fn matches(&self, key: &Key) -> bool {
        matches_key(key, &self.media, &self.workspace, &self.documents)
    }

    pub fn key(&self) -> Option<Key> {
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
        Some(Key {
            root: self.root().to_owned(),
            path: path.to_owned(),
            tab: self.media.expanded.as_ref()?.id,
        })
    }

    pub fn entry(&self, rig: Option<&RiggingState>, gltfs: Option<&Assets<Gltf>>) -> Option<&str> {
        let path = self.path()?;
        if self.preview.selected_path.as_deref() != Some(path) {
            return None;
        }
        if let Some(output) =
            rig.and_then(|rig| rig.generated_weights_target(self.root(), &self.preview))
        {
            // 由调用者读取生成结果路径，避免把暂存输入当作蒙皮模型。
            if !output.is_empty() {
                return Some(path);
            }
        }
        // 根 GLTF 可先于完整场景就绪。可点击入口必须和实际加载的目标使用同一个就绪条件。
        self.key()?;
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
        && gltf_tree::central_glb(media, workspace.active_tab) == Some(key.path.as_str())
        && media.expanded.as_ref().is_some_and(|tab| tab.id == key.tab)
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
            && editor.scene_switch_confirmation.is_none()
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
        !self.files.as_ref().is_some_and(|files| !files.is_empty() && files.blocks(&key.root.join(&key.path)))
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
        session.set_tool(Tool::Box);
        state.select_joint(surface, joint);
        state.notice.clear();
    }
    reveal_weights(sidebar);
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

fn open(
    state: &mut WeightEditor,
    key: Key,
    pose_return: Option<PoseReturn>,
    assets: &AssetServer,
    sidebar: &mut SceneEditorSidebarState,
    operations: WeightOperations,
) {
    if !can_open(state, &key.root, &key.path) { return; }
    if let Some(session) = state.session.as_mut()
        && session.key.root == key.root && session.key.path == key.path && !session.stale
    {
        if pose_return.is_some() || session.key.tab != key.tab {
            state.problem = None;
        }
        session.key = key;
        state.pose_return = pose_return;
        activate_weights(state, sidebar);
        state.opening = None;
        state.bump();
        return;
    }
    let retired = state.session.take();
    let cancel = Arc::new(AtomicBool::new(false));
    let token = cancel.clone();
    let load = key.clone();
    let gltf = assets.load::<Gltf>(key.path.clone());
    let task = AsyncComputeTaskPool::get().spawn(async move {
        drop(retired);
        let doc = (operations.load)(load.root.clone(), load.path.clone(), token).await?;
        Ok(Outcome::Open {
            key: load,
            gltf,
            doc,
        })
    });
    state.work = Some(Work {
        key,
        saving: false,
        cancel,
        phase: WorkPhase::Compute(task),
    });
    state.opening = None;
    state.pose_return = pose_return;
    state.problem = None;
    state.notice = "正在读取蒙皮并建立选点索引…".into();
    // 属性入口等数据确认骨骼有可编辑图元再切页，加载失败时作者仍在原动作里。
    if state.pose_return.is_none() {
        reveal_weights(sidebar);
    }
    state.bump();
}

pub(super) fn queue(state: &mut WeightEditor, operation: Operation, reason: Reason) {
    let Some(session) = state.session.as_ref() else {
        return;
    };
    if state.work.is_some() || session.stale {
        return;
    }
    let doc = session.doc.clone();
    let surface = session.surface;
    let joint = session.joint;
    let draft = &session.drafts[surface];
    let weights = draft.weights.clone();
    let selection = draft.selection.clone();
    let skin = doc.surface(surface).skin.index;
    let peer_weights = |index: usize| (index, session.drafts[index].weights.clone());
    let heat_peers = if let Some(map) = session.heatmap.as_ref()
        .filter(|map| map.skin == skin && map.joint == joint)
    {
        // 选中另一图元时只需清除旧图元的选区着色。连续笔画不重建其他图元。
        (map.surface != surface).then(|| peer_weights(map.surface)).into_iter().collect()
    } else {
        doc.surfaces().enumerate()
            .filter(|(index, part)| *index != surface && part.skin.index == skin)
            .map(|(index, _)| peer_weights(index))
            .collect()
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let token = cancel.clone();
    let task = AsyncComputeTaskPool::get().spawn(async move {
        let request = EditRequest { surface, before: weights, selection, joint, operation, heat_peers };
        let result = doc.prepare(request, &token)?;
        Ok(Outcome::Apply { result, reason })
    });
    state.work = Some(Work {
        key: session.key.clone(),
        saving: false,
        cancel,
        phase: WorkPhase::Compute(task),
    });
    state.bump();
}

pub(super) fn begin_save(state: &mut WeightEditor) -> Result<(), String> {
    let session = state.session.as_ref().ok_or("没有当前蒙皮草稿")?;
    if state.busy() {
        return Err("请先结束当前笔画或权重任务".into());
    }
    if !session.dirty() || session.stale {
        return Err("蒙皮草稿已保存或源模型已变化".into());
    }
    let key = session.key.clone();
    let root = key.root.clone();
    let doc = session.doc.clone();
    let drafts = session
        .drafts
        .iter()
        .map(|draft| draft.weights.clone())
        .collect();
    let cancel = Arc::new(AtomicBool::new(false));
    let token = cancel.clone();
    let task = AsyncComputeTaskPool::get().spawn(async move {
        doc.save(root, drafts, token)
            .await
            .map(Outcome::Save)
    });
    state.work = Some(Work {
        key,
        saving: true,
        cancel,
        phase: WorkPhase::Compute(task),
    });
    state.save_receipt = None;
    state.notice = "正在另存并校验调权 GLB…".into();
    state.bump();
    Ok(())
}

pub(super) fn actions(
    operations: Res<WeightOperations>,
    mut state: ResMut<WeightEditor>,
    target: Target,
    gate: Gate,
    mut sidebar: ResMut<SceneEditorSidebarState>,
    mut editor: ResMut<SceneEditorState>,
    mut animation: Option<ResMut<AnimationEditorState>>,
    mut motion: Option<ResMut<AnimationPreviewRuntime>>,
    mut selection: gltf_tree::PoseWeightSelection,
    mut navigation: ResMut<AssetPreviewNavigation>,
    assets: Option<Res<AssetServer>>,
    gltfs: Option<Res<Assets<Gltf>>>,
    rigging: Option<Res<RiggingState>>,
    buttons: Query<
        (&Action, &EditorButtonClick),
        (
            Changed<EditorButtonClick>,
            Without<bevy::ui::InteractionDisabled>,
        ),
    >,
    mut tree: MessageReader<TreePick>,
    mut open_asset: MessageWriter<OpenAssetPreview>,
) {
    let pick = tree.read().last().copied();
    if !gate.can_press(&editor) || state.busy() {
        return;
    }
    let Some(assets) = assets else { return };
    if let Some((root, path)) = &state.opening
        && let Some(key) = target
            .key()
            .filter(|key| &key.root == root && &key.path == path && gate.source_available(key))
    {
        open(&mut state, key, None, &assets, &mut sidebar, *operations);
        return;
    }
    let action = buttons
        .iter()
        .find_map(|(action, click)| click.is_clicked().then_some(*action));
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
        open(&mut state, key, Some(entry), &assets, &mut sidebar, *operations);
        return;
    }
    if action == Some(Action::Open) {
        let Some(path) = target.entry(rigging.as_deref(), gltfs.as_deref()) else {
            return;
        };
        if sidebar.right != EditorRightSidebarTab::Assets
            || editor.selected_asset.as_deref() != Some(path)
        {
            return;
        }
        if let Some(path) = rigging
            .as_deref()
            .and_then(|rig| rig.generated_weights_target(target.root(), &target.preview))
        {
            if !can_open(&mut state, target.root(), path) { return; }
            let path = path.to_owned();
            state.opening = Some((target.root().to_owned(), path.clone()));
            editor.selected_asset = Some(path.clone());
            sidebar.reveal_asset_properties();
            open_asset.write(OpenAssetPreview { path });
            return;
        }
        if let Some(key) = target.key().filter(|key| gate.source_available(key)) {
            open(&mut state, key, None, &assets, &mut sidebar, *operations);
        }
        return;
    }
    if sidebar.right != EditorRightSidebarTab::Weights {
        return;
    }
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
            state.problem = None;
            state.notice.clear();
            sidebar.reveal_asset_properties();
            state.bump();
        }
        return;
    }
    let entry = state.pose_return.as_ref().map(|entry| entry.bookmark);
    let problem = state.problem.or(entry);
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
            TreePick::Mesh(mesh) => session
                .doc
                .surfaces()
                .position(|surface| surface.mesh == mesh)
                .map(|index| (index, 0)),
            TreePick::Skin(skin) => session
                .doc
                .surfaces()
                .position(|surface| surface.skin.index == skin)
                .map(|index| (index, 0)),
        };
        if let Some((surface, joint)) = found {
            state.select_joint(surface, joint);
        }
        return;
    }
    let Some(action) = action else { return };
    match action {
        Action::Open | Action::OpenFromPose | Action::FinishPose => {}
        Action::Discard => {
            let retired = state.session.take();
            state.problem = None;
            state.pose_return = None;
            if let Some(animation) = animation.as_deref_mut()
                && let Some(frame) = animation.weight_rest
            {
                animation.resume_weight_frame(frame);
            }
            AsyncComputeTaskPool::get()
                .spawn(async move {
                    drop(retired);
                })
                .detach();
            sidebar.reveal_asset_properties();
            state.notice.clear();
        }
        Action::OpenSaved => {
            if let Some(path) = session.saved_path.clone() {
                editor.selected_asset = Some(path.clone());
                sidebar.reveal_asset_properties();
                open_asset.write(OpenAssetPreview { path });
            }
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
            let locks = Arc::make_mut(session.locks.get_mut(&skin).expect("蒙皮已建立锁表"));
            locks[session.joint as usize] = !locks[session.joint as usize];
        }
        Action::Clear => {
            session.drafts[session.surface].selection = Arc::from([]);
            state.refresh = true;
        }
        Action::Apply | Action::Assign | Action::Remove => {
            if session.original
                || session.tool == Tool::Bone
                || session.drafts[session.surface].selection.is_empty()
                || session.current_locks()[session.joint as usize]
                || animation
                    .as_ref()
                    .is_some_and(|animation| animation.weight_motion_active())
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

fn poll_work(
    slot: &mut Option<Work>,
    meshes: Option<&mut Assets<Mesh>>,
) -> Option<(Key, bool, Result<Outcome, String>, Vec<(usize, Handle<Mesh>)>)> {
    let work = slot.as_mut()?;
    if let WorkPhase::Compute(task) = &mut work.phase {
        match check_ready(task)? {
            Ok(Outcome::Apply { result, reason }) if !result.peer_heat.is_empty() => {
                work.phase = WorkPhase::RegisterHeat { result, reason, handles: Vec::new() };
            }
            outcome => {
                let work = slot.take().expect("完成的是当前单槽任务");
                return Some((work.key, work.saving, outcome, Vec::new()));
            }
        }
    }
    let WorkPhase::RegisterHeat { result, handles, .. } = &mut work.phase else {
        unreachable!("未完成计算的任务仍留在工作槽");
    };
    let meshes = meshes.filter(|_| !work.cancel.load(Ordering::Acquire));
    let can_register = meshes.is_some();
    if let Some(meshes) = meshes
        && let Some((surface, mesh)) = result.peer_heat.pop()
    {
        // 同一工作槽每帧最多登记一个额外网格，所有图元就绪后再一次性切换显示。
        handles.push((surface, meshes.add(mesh)));
        return None;
    }
    let work = slot.take().expect("完成的是当前单槽任务");
    let WorkPhase::RegisterHeat { result, reason, handles } = work.phase else {
        unreachable!("当前工作已进入热力图登记阶段");
    };
    let outcome = if can_register {
        Ok(Outcome::Apply { result, reason })
    } else {
        Err("热力图登记已取消".into())
    };
    Some((work.key, work.saving, outcome, handles))
}

pub(super) fn poll(
    mut state: ResMut<WeightEditor>,
    target: Target,
    mut meshes: Option<ResMut<Assets<Mesh>>>,
    mut gltf_events: MessageReader<AssetEvent<Gltf>>,
    mut catalog: Option<ResMut<EditorAssetCatalog>>,
    mut sidebar: ResMut<SceneEditorSidebarState>,
    selection: gltf_tree::PoseWeightSelection,
    mut animation: Option<ResMut<AnimationEditorState>>,
) {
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
    if let Some(entry) = &state.pose_return {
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
    if let Some(problem) = state.problem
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
    let cancelled_open = state.session.is_none() && state.work.as_ref().is_some_and(|work| work.cancel.load(Ordering::Acquire));
    if let Some((key, saving, result, peer_heat)) = poll_work(&mut state.work, meshes.as_deref_mut()) {
        if cancelled_open {
            // 计算可能早于取消完成。整份读取结果留在后台释放，不能覆盖新选择或显示过期的提示。
            AsyncComputeTaskPool::get().spawn(async move { drop(result) }).detach();
            state.bump();
            return;
        }
        match result {
            Ok(Outcome::Open { key, gltf, doc }) if target.matches(&key) => {
                state.session = Some(Session::new(key, gltf, doc));
                state.refresh = true;
                state.notice.clear();
                if state.pose_return.is_some() {
                    activate_weights(&mut state, &mut sidebar);
                }
            }
            Ok(Outcome::Apply { result, reason }) => {
                if let Reason::Problem(problem) = &reason {
                    // 迟到选区不能替换其他模型、动作或静置草稿。空框保留先前的选区。
                    let current = state.session.as_ref().is_some_and(|session| {
                        !session.stale
                            && target.matches(&session.key)
                            && session.key == key
                            && (session.surface, session.joint) == (result.surface, result.joint)
                    });
                    if result.selection.is_empty()
                        || !current
                        || sidebar.right != EditorRightSidebarTab::Weights
                        || meshes.is_none()
                        || animation
                            .as_deref_mut()
                            .is_none_or(|animation| !animation.show_weight_rest(problem.frame))
                    {
                        state.notice = if result.selection.is_empty() {
                            "问题帧框内没有命中顶点".into()
                        } else {
                            "问题帧已切换，请重新框选".into()
                        };
                        state.bump();
                        return;
                    }
                    state.problem = Some(*problem);
                }
                if let (Some(meshes), Some(session)) =
                    (meshes.as_deref_mut(), state.session.as_mut())
                    && session.key == key
                    && (session.surface, session.joint) == (result.surface, result.joint)
                    && !session.stale
                {
                    let draft = &mut session.drafts[result.surface];
                    let before = std::mem::replace(&mut draft.weights, result.weights);
                    draft.selection = result.selection;
                    if Arc::ptr_eq(
                        &draft.weights,
                        &session.doc.surface(result.surface).original,
                    ) {
                        draft.shaded = None;
                    } else if let Some(mesh) = result.shaded {
                        draft.shaded = Some(meshes.add(mesh));
                    }
                    let skin = session.doc.surface(result.surface).skin.index;
                    let map = session.heatmap.get_or_insert_with(|| HeatMap {
                        skin, joint: result.joint, surface: result.surface, meshes: Default::default(),
                    });
                    if (map.skin, map.joint) != (skin, result.joint) {
                        map.meshes.clear();
                        map.skin = skin;
                        map.joint = result.joint;
                    }
                    map.surface = result.surface;
                    map.meshes.extend(peer_heat);
                    map.meshes.insert(result.surface, meshes.add(result.heat));
                    let after = draft.weights.clone();
                    match reason {
                        Reason::Problem(problem) => {
                            session.original = false;
                            state.notice = format!(
                                "已在静置姿势选中 {} 个顶点 · 问题帧 {:.3} 秒",
                                draft.selection.len(),
                                problem.frame.time
                            );
                        }
                        Reason::Edit => {
                            session.record(History {
                                surface: result.surface,
                                before,
                                after,
                            });
                            state.notice = if result.changed > 0 {
                                format!("已修正 {} 个顶点", result.changed)
                            } else {
                                "选区权重已符合设定或受到锁定与唯一影响保护".into()
                            };
                        }
                        Reason::Undo(entry) => {
                            session.undo.pop_back();
                            session.redo.push(entry);
                        }
                        Reason::Redo(entry) => {
                            session.redo.pop();
                            session.undo.push_back(entry);
                        }
                        _ => {}
                    }
                }
            }
            Ok(Outcome::Save(path)) => {
                if let Some(session) = state
                    .session
                    .as_mut()
                    .filter(|session| session.key == key)
                {
                    for draft in &mut session.drafts {
                        draft.saved = draft.weights.clone();
                    }
                    session.saved_path = Some(path.clone());
                    state.notice = format!("已另存 {path}");
                    let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
                    if let Some(catalog) = catalog.as_deref_mut()
                        && catalog.current_folder == folder
                        && catalog.pending_reveal_revision().is_none()
                    {
                        catalog.requested_revision = catalog.requested_revision.wrapping_add(1);
                    }
                    state.save_receipt = Some((key.root.join(&key.path), Ok(path)));
                }
            }
            Ok(_) => {}
            Err(error) => {
                if state.session.is_none() {
                    state.pose_return = None;
                }
                if saving {
                    state.save_receipt =
                        Some((key.root.join(&key.path), Err(error.clone())));
                }
                state.notice = error;
            }
        }
        state.bump();
    }
    if !state.busy() && state.refresh {
        state.refresh = false;
        queue(&mut state, Operation::Refresh, Reason::Display);
    }
    if state.work.is_none()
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
                let operation = Operation::Paint {
                    view: stroke.view,
                    dabs,
                    brush: stroke.brush.clone(),
                };
                queue(&mut state, operation, Reason::Stroke);
                return;
            }
            finish = stroke.released;
        }
        if finish {
            let stroke = state.stroke.take().expect("有一笔结束的手势");
            if let Some(session) = state
                .session
                .as_mut()
                .filter(|session| !session.stale && session.surface == stroke.surface)
            {
                let after = session.drafts[stroke.surface].weights.clone();
                if stroke.cancelled {
                    if !Arc::ptr_eq(&stroke.before, &after) {
                        queue(
                            &mut state,
                            Operation::History(stroke.before),
                            Reason::Rollback,
                        );
                    }
                } else {
                    session.record(History {
                        surface: stroke.surface,
                        before: stroke.before,
                        after,
                    });
                }
            }
            state.bump();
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
