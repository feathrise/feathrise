//! 调权入口、目标身份、单槽任务、历史及保存回执。

use feathrise_editor_glb_model::weights::{EditRequest, Operation, Tool, WeightOperations};
use feathrise_editor_animation_model::{data::AnimationDocument, resources::{Edit, ModelEditOwner}};
use super::{
    super::{
        AssetPreviewNavigation, AssetPreviewState, AssetPreviewWorkspace, DocumentState,
        OpenAssetPreview,
        animation::{AnimationEditorState, AnimationPreviewRuntime, WeightBinding},
        gltf_tree,
        rigging::RiggingState,
        types::{AssetPreviewContent, AssetPreviewModelTarget, AssetPreviewPhase},
    },
    panel::Action,
    posed::Bookmark,
    resources::*,
    scene_source::{FrozenSceneSource, SceneSource},
};
use crate::{
    authoring::EditorAuthoringSession,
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
    authoring: Option<Res<'w, EditorAuthoringSession>>,
    browser: Option<Res<'w, crate::ui::gltf_browser::EditorGltfBrowserState>>,
}

impl Target<'_> {
    pub fn path(&self) -> Option<&str> {
        gltf_tree::central_glb(&self.media, self.workspace.active_tab)
    }

    pub fn root(&self) -> &Path {
        self.documents.asset_root()
    }

    pub fn scene_candidate(&self) -> bool {
        self.workspace.active_tab == crate::ui::vegetation_preset_editor::PresetWorkspaceTab::Scene
            && self.browser.as_ref().is_some_and(|browser| browser.transform_source_node().is_some())
            && self.authoring.as_ref().is_some_and(|session| session.draft.is_some())
    }

    /// 只有完整候选根同时证明网格、关节与逆绑定来自同一冻结字节后才能交给权重会话。
    fn displayed_scene(&self, _source: &FrozenSceneSource) -> Option<(Entity, Handle<Gltf>, Mat4)> {
        // 场景完整根的原子发布尚无生产者；不得借用磁盘哈希或旧实例冒充证明。
        None
    }

    pub fn matches(&self, key: &Key) -> bool {
        if let Some((scene, placement)) = &key.scene {
            return self.workspace.active_tab == crate::ui::vegetation_preset_editor::PresetWorkspaceTab::Scene
                && self.authoring.as_ref().and_then(|session| session.draft.as_ref())
                    .is_some_and(|draft| &draft.scene_id == scene)
                && self.browser.as_ref().is_some_and(|browser| browser.selected_placement_id.as_ref() == Some(placement))
                && self.documents.asset_root() == key.root;
        }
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
            scene: None,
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
        match &session.source {
            Source::Asset { document, owner } => self.preview.displayed_model_document(document).is_some_and(|shown|
                shown.root == owner.root && shown.generation == owner.generation && shown.gltf == session.gltf),
            // 场景的完整模型及骨架尚无同源原子发布票据，不能用旧实例或文件哈希冒充。
            Source::Scene { frozen, root, world } => self.displayed_scene(frozen)
                .is_some_and(|(shown_root, gltf, matrix)| shown_root == *root && gltf == session.gltf && matrix == *world),
        }
    }

    pub fn visible(&self, session: &Session) -> bool {
        self.matches(&session.key) && match session.source {
            Source::Asset { .. } => self.preview.render_visible,
            Source::Scene { .. } => true,
        }
    }

    pub fn source_conflict(&self, animation: Option<&AnimationEditorState>, session: &Session) -> bool {
        match &session.source {
            Source::Asset { .. } => source_conflict(animation, session),
            Source::Scene { frozen, .. } => self.authoring.as_deref().zip(self.browser.as_deref())
                .is_none_or(|(authoring, browser)| frozen.origin.authoring_current(authoring, browser).is_err()),
        }
    }

    /// 动作容器必须由同一份完整 Scene0 实例化；只凭模型路径或骨骼数量不能证明同版。
    pub fn pose_projection_ready(&self, source: &Arc<AnimationDocument>, binding: &WeightBinding) -> bool {
        let AssetPreviewContent::Model { handle, .. } = &self.preview.content else { return false };
        self.preview.displayed_model_document(source).is_some()
            && binding.embedded() && binding.ready() && binding.active
            && binding.handle.as_ref() == Some(handle)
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

#[derive(SystemParam)]
pub(super) struct SceneEntry<'w, 's> {
    lookup: crate::viewport::placement_move::SourceNodeLookup<'w, 's>,
    viewport: Option<Res<'w, crate::resources::SceneEditorViewportState>>,
}

impl SceneEntry<'_, '_> {
    fn capture(&self, target: &Target, editor: &SceneEditorState) -> Result<(Key, SceneSource), String> {
        let (authoring, browser, viewport) = (target.authoring.as_deref().ok_or("场景尚未打开")?,
            target.browser.as_deref().ok_or("场景树尚未就绪")?, self.viewport.as_deref().ok_or("场景视口尚未就绪")?);
        let selected = self.lookup.current(browser, editor, authoring, viewport)
            .ok_or("请等待所选源 GLB 网格及属性加载完成")?;
        let origin = SceneSource::capture(target.root().to_owned(), selected.target.clone(), selected.source_hash.into(),
            editor, authoring, browser)?;
        let crate::ui::scene_context_menu::SceneObjectKey::Placement { id, .. } = &origin.object.key else { unreachable!() };
        let key = Key { root: origin.root.clone(), path: origin.source.path.clone(), tab: 0,
            scene: Some((origin.object.scene_id.clone(), id.clone())) };
        Ok((key, origin))
    }
}

pub(super) fn matches_key(
    key: &Key,
    media: &AssetPreviewWorkspace,
    workspace: &VegetationPresetEditorState,
    documents: &DocumentState,
) -> bool {
    key.scene.is_none() && documents.asset_root() == key.root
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

/// 空间索引和权重数组只属于建立它们的同一模型文档，动作源可为另一文件。
pub(super) fn source_conflict(animation: Option<&AnimationEditorState>, session: &Session) -> bool {
    let Some((document, owner)) = session.asset_source() else { return true; };
    let Some(animation) = animation else { return true; };
    let source = session.key.root.join(&session.key.path);
    animation.active.as_deref() != Some(source.as_path())
        || animation.model_generation.as_ref().is_none_or(|(path, generation)| path != &source || *generation != owner.generation)
        || animation.sessions.get(&source).is_none_or(|model|
            model.source_changed || !Arc::ptr_eq(&model.document, document))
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

fn open(
    state: &mut WeightEditor,
    key: Key,
    owner: ModelEditOwner,
    pose_return: Option<PoseReturn>,
    target: &Target,
    sidebar: &mut SceneEditorSidebarState,
    operations: WeightOperations,
    animation: Option<&AnimationEditorState>,
) {
    if !can_open(state, &key.root, &key.path) { return; }
    if let Some(session) = state.session.as_mut()
        && session.key.root == key.root && session.key.path == key.path && !session.stale
        && session.asset_source().is_some_and(|(_, current)| current == owner) && !source_conflict(animation, session)
        && target.projection_ready(session)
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
    let Some(animation) = animation else {
        state.notice = "模型作者文档尚未就绪".into();
        state.bump();
        return;
    };
    let source = frozen_source(animation, &key, owner);
    let Some(source) = source else {
        state.notice = "请等待模型作者文档完成加载、外部校验或当前操作".into();
        state.opening = Some((key.root.clone(), key.path.clone()));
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
            state.opening = Some((key.root.clone(), key.path.clone()));
        }
        state.notice = "正在等待模型和骨架的同版本画布".into();
        state.bump();
        return;
    };
    let gltf = shown.gltf.clone();
    // 同模型换代时保留旧会话，读取失败绝不丢失作者的设置或草稿。
    let refreshing = state.session.as_ref().is_some_and(|session| session.key == key)
        && sidebar.right == EditorRightSidebarTab::Weights;
    let retired = if refreshing { None } else { state.session.take() };
    let cancel = Arc::new(AtomicBool::new(false));
    let token = cancel.clone();
    let load = key.clone();
    let task = AsyncComputeTaskPool::get().spawn(async move {
        drop(retired);
        // 动画、材质、形态及网格草稿统一编码后，再由原调权解析器建立索引。
        let bytes = Arc::new(source.inspect_structure(|structure| structure.encode())?);
        let doc = (operations.load_bytes)(bytes, token).await?;
        Ok(Outcome::Open {
            key: load,
            gltf,
            doc,
            source,
            owner,
        })
    });
    state.work = Some(Work {
        key,
        cancel,
        phase: WorkPhase::Compute(task),
    });
    state.opening = None;
    if !refreshing {
        state.pose_return = pose_return;
        state.problem = None;
    }
    state.notice = "正在读取蒙皮并建立选点索引…".into();
    // 属性入口等数据确认骨骼有可编辑图元再切页，加载失败时作者仍在原动作里。
    if state.pose_return.is_none() {
        reveal_weights(sidebar);
    }
    state.bump();
}

fn open_scene(state: &mut WeightEditor, key: Key, origin: SceneSource, operations: WeightOperations) {
    if !can_open(state, &key.root, &key.path) { return; }
    if state.session.as_ref().is_some_and(Session::dirty) {
        state.notice = "请先保存或丢弃原实例的调权草稿".into();
        state.bump();
        return;
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let token = cancel.clone();
    let load_key = key.clone();
    let task = AsyncComputeTaskPool::get().spawn(async move {
        let (source, doc) = origin.load(operations, token).await?;
        Ok(Outcome::OpenScene { key: load_key, source: Arc::new(source), doc })
    });
    state.awaiting_scene = None;
    state.work = Some(Work { key, cancel, phase: WorkPhase::Compute(task) });
    state.notice = "正在读取场景源 GLB 的蒙皮草稿…".into();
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
        cancel,
        phase: WorkPhase::Compute(task),
    });
    state.bump();
}

/// 每次完成笔画或数值操作后，把权重写入同一模型文档的结构历史。
fn commit_weights(state: &mut WeightEditor, target: &Target, animation: &mut AnimationEditorState) {
    if state.busy() || state.commit_failed || animation.busy() { return; }
    let Some(session) = state.session.as_ref().filter(|session| session.dirty()) else { return; };
    let Some((source, owner)) = session.asset_source() else { return; };
    if session.stale || source_conflict(Some(animation), session) || target.owner(&session.key) != Some(owner)
    {
        state.commit_failed = true;
        state.notice = "模型或骨架版本已变化，权重草稿仍保留".into();
        state.bump();
        return;
    }
    if !target.projection_ready(session) { return; }
    let path = session.key.root.join(&session.key.path);
    let Some(model) = animation.sessions.get(&path) else { return; };
    let source = source.clone();
    let commit = Commit::Asset { key: session.key.clone(), source: source.clone(), cursor: model.cursor };
    let document = session.doc.clone();
    let draft: Vec<_> = session.drafts.iter().map(|draft| draft.weights.clone()).collect();
    let result = animation.queue_model_structure_edit_from(&path, &source, owner, move |structure| {
        // 权重写入会改变文件级几何哈希；已有场景作者配方尚不能随此事务同步时禁止破坏它。
        feathrise_editor_animation_model::data::verify_scene_mesh_edit(structure)?;
        let bytes = document.encode_bytes(&draft, &AtomicBool::new(false))?;
        *structure = feathrise_editor_animation_model::data::GlbStructure::from_bytes(&bytes)?;
        Ok(())
    });
    match result {
        Ok(()) => {
            state.commit = Some(commit);
            state.notice = "正在将权重纳入模型文档历史…".into();
        }
        Err(error) => { state.commit_failed = true; state.notice = error; }
    }
    state.bump();
}

/// 只有共同历史确认采用同一源版本后才收起局部笔画草稿。
fn poll_commit(state: &mut WeightEditor, animation: &AnimationEditorState) {
    let Some(Commit::Asset { key, source, cursor }) = state.commit.as_ref() else { return; };
    let path = key.root.join(&key.path);
    let adopted = animation.sessions.get(&path).and_then(|model| {
        (model.cursor == *cursor + 1 && matches!(model.history.get(*cursor),
            Some(Edit::Structure { before, .. }) if Arc::ptr_eq(before, source)))
            .then(|| model.document.clone())
    });
    if let Some(document) = adopted {
        let key = key.clone();
        if let Some(session) = state.session.as_mut().filter(|session| session.key == key) {
            for draft in &mut session.drafts { draft.saved = draft.weights.clone(); }
            // 保留旧画布与索引，等新文档的完整根发布后再整体更新会话。
            let _ = document;
            state.refresh_selection = true;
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

/// 场景与文件共用同一权重编码器；场景只把完整字节交给原有源 GLB 历史。
fn commit_scene_weights(state: &mut WeightEditor, target: &Target) {
    if state.busy() || state.commit_failed { return; }
    let Some(session) = state.session.as_ref().filter(|session| session.dirty()) else { return; };
    let Source::Scene { frozen, .. } = &session.source else { return; };
    if session.stale || target.source_conflict(None, session) {
        state.commit_failed = true;
        state.notice = "场景或源 GLB 已变化，权重草稿仍保留".into();
        state.bump();
        return;
    }
    if !target.matches(&session.key) || !target.projection_ready(session) { return; }
    let key = session.key.clone();
    let frozen = frozen.clone();
    let document = session.doc.clone();
    let draft = session.drafts.iter().map(|draft| draft.weights.clone()).collect::<Vec<_>>();
    let cancel = Arc::new(AtomicBool::new(false));
    let token = cancel.clone();
    let work_key = key.clone();
    let task = AsyncComputeTaskPool::get().spawn(async move {
        let bytes = document.encode_bytes(&draft, &token)?;
        Ok(Outcome::SceneEncoded { key: work_key, source: frozen, bytes })
    });
    state.work = Some(Work { key, cancel, phase: WorkPhase::Compute(task) });
    state.notice = "正在准备场景源 GLB 权重…".into();
    state.bump();
}

fn poll_scene_commit(state: &mut WeightEditor, session: Option<&EditorAuthoringSession>,
    receipts: &mut MessageReader<crate::ui::scene_source_glb::SourceGlbReceipt>)
{
    for receipt in receipts.read() {
        let Some(Commit::Scene { key, commit }) = state.commit.as_ref() else { continue; };
        if receipt.id != commit.id { continue; }
        let result = session.map_or_else(|| Err("场景已关闭，权重草稿已保留".into()), |session|
            commit.receipt(receipt, session).unwrap_or_else(|| Err("场景权重回执不匹配".into())));
        let key = key.clone();
        match result {
            Ok(()) => {
                if let Some(session) = state.session.as_mut().filter(|session| session.key == key) {
                    for draft in &mut session.drafts { draft.saved = draft.weights.clone(); }
                    state.refresh_selection = true;
                }
                state.notice = "权重已加入场景历史，正在更新模型和骨架".into();
            }
            Err(error) => { state.commit_failed = true; state.notice = error; }
        }
        state.commit = None;
        state.bump();
    }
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
    scene_entry: SceneEntry,
) {
    let pick = tree.read().last().copied();
    if !gate.can_press(&editor) || state.busy() {
        return;
    }
    if let Some((root, path)) = &state.opening
        && let Some(key) = target
            .key()
            .filter(|key| &key.root == root && &key.path == path && gate.source_available(key))
    {
        if let Some(owner) = target.owner(&key) {
            open(&mut state, key, owner, None, &target, &mut sidebar, *operations, animation.as_deref());
        }
        return;
    }
    let action = buttons
        .iter()
        .find_map(|(action, click)| click.is_clicked().then_some(*action));
    if action == Some(Action::OpenScene) {
        if sidebar.right != EditorRightSidebarTab::Scene || !target.scene_candidate() { return; }
        match scene_entry.capture(&target, &editor) {
            Ok((key, origin)) => open_scene(&mut state, key, origin, *operations),
            Err(error) => { state.notice = error; state.bump(); }
        }
        return;
    }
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
        open(&mut state, key, owner, Some(entry), &target, &mut sidebar, *operations, Some(animation));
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
            if let Some(owner) = target.owner(&key) {
                open(&mut state, key, owner, None, &target, &mut sidebar, *operations, animation.as_deref());
            }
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
    if state.session.as_ref().is_some_and(|session|
        target.source_conflict(animation.as_deref(), session))
        && (action.is_some() || pick.is_some())
        && action != Some(Action::Discard)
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
    let scene_host = session.key.scene.is_some();
    match action {
        Action::Open | Action::OpenScene | Action::OpenFromPose | Action::FinishPose => {}
        Action::Discard => {
            let retired = state.session.take();
            state.problem = None;
            state.pose_return = None;
            state.commit_failed = false;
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
            if scene_host { sidebar.reveal_scene_properties(); }
            else { sidebar.reveal_asset_properties(); }
            state.notice.clear();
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
                || session.asset_source().is_some() && animation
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
) -> Option<(Key, Result<Outcome, String>, Vec<(usize, Handle<Mesh>)>)> {
    let work = slot.as_mut()?;
    if let WorkPhase::Compute(task) = &mut work.phase {
        match check_ready(task)? {
            Ok(Outcome::Apply { result, reason }) if !result.peer_heat.is_empty() => {
                work.phase = WorkPhase::RegisterHeat { result, reason, handles: Vec::new() };
            }
            outcome => {
                let work = slot.take().expect("完成的是当前单槽任务");
                return Some((work.key, outcome, Vec::new()));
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
    editor: Res<SceneEditorState>,
    mut requests: MessageWriter<crate::ui::scene_source_glb::SourceGlbRequest>,
    mut receipts: MessageReader<crate::ui::scene_source_glb::SourceGlbReceipt>,
) {
    if let Some(animation) = animation.as_deref() { poll_commit(&mut state, animation); }
    poll_scene_commit(&mut state, target.authoring.as_deref(), &mut receipts);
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
    if let Some((key, result, peer_heat)) = poll_work(&mut state.work, meshes.as_deref_mut()) {
        if cancelled_open {
            // 计算可能早于取消完成。整份读取结果留在后台释放，不能覆盖新选择或显示过期的提示。
            AsyncComputeTaskPool::get().spawn(async move { drop(result) }).detach();
            state.bump();
            return;
        }
        match result {
            Ok(Outcome::OpenScene { key, source, doc }) => {
                let current = target.matches(&key) && target.authoring.as_deref().zip(target.browser.as_deref())
                    .is_some_and(|(authoring, browser)| source.origin.current(&editor, authoring, browser).is_ok())
                    && matches!(sidebar.right, EditorRightSidebarTab::Scene | EditorRightSidebarTab::Weights);
                if current {
                    state.awaiting_scene = Some(AwaitingScene { key, source, doc });
                    state.notice = "场景模型和骨架尚未完成同版本显示，暂不能调权".into();
                }
            }
            Ok(Outcome::SceneEncoded { key, source, bytes }) => {
                let current = state.session.as_ref().is_some_and(|session| session.key == key
                    && matches!(&session.source, Source::Scene { frozen, .. } if Arc::ptr_eq(frozen, &source))
                    && !session.stale && target.matches(&key) && target.projection_ready(session));
                let request = target.authoring.as_deref().zip(target.browser.as_deref())
                    .filter(|_| current)
                    .ok_or_else(|| "场景或骨架版本已变化，权重草稿仍保留".to_string())
                    .and_then(|(authoring, browser)| source.request(bytes, &editor, authoring, browser));
                match request {
                    Ok((commit, request)) => {
                        requests.write(request);
                        state.commit = Some(Commit::Scene { key, commit });
                        state.notice = "正在将权重纳入场景历史…".into();
                    }
                    Err(error) => { state.commit_failed = true; state.notice = error; }
                }
            }
            Ok(Outcome::Open { key, gltf, doc, source, owner }) if target.matches(&key)
                && target.owner(&key) == Some(owner)
                && target.preview.displayed_model_document(&source).is_some_and(|shown|
                    shown.root == owner.root && shown.generation == owner.generation && shown.gltf == gltf)
                && animation.as_deref().is_some_and(|animation| {
                    let path = key.root.join(&key.path);
                    animation.active.as_deref() == Some(path.as_path())
                        && animation.model_generation.as_ref().is_some_and(|(current, generation)| current == &path && *generation == owner.generation)
                        && animation.sessions.get(&path).is_some_and(|session| !session.source_changed && Arc::ptr_eq(&session.document, &source))
                }) => {
                let mut next = Session::new(key, gltf, doc, source, owner);
                let mut preserve_baseline = false;
                if let Some(previous) = state.session.take() {
                    if previous.key == next.key {
                        preserve_baseline = state.refresh_selection;
                        next.inherit_settings(&previous, state.refresh_selection);
                    }
                    AsyncComputeTaskPool::get().spawn(async move { drop(previous) }).detach();
                }
                if !preserve_baseline {
                    state.baseline_revision = state.baseline_revision.wrapping_add(1);
                }
                state.session = Some(next);
                state.refresh_selection = false;
                state.commit_failed = false;
                state.refresh = true;
                state.notice.clear();
                if state.pose_return.is_some() {
                    activate_weights(&mut state, &mut sidebar);
                }
            }
            Ok(Outcome::Open { key, doc, .. }) if target.matches(&key) => {
                // 读取期间作者草稿可能刚被修改；不能把迟到的磁盘版本当作新会话。
                AsyncComputeTaskPool::get().spawn(async move { drop(doc) }).detach();
                state.pose_return = None;
                state.notice = "读取期间模型的作者草稿或来源已变化，请先处理后再打开权重".into();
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
                    && target.projection_ready(session)
                    && !target.source_conflict(animation.as_deref(), session)
                {
                    let draft = &mut session.drafts[result.surface];
                    draft.weights = result.weights;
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
                            state.notice = if result.changed > 0 {
                                format!("已修正 {} 个顶点", result.changed)
                            } else {
                                "选区权重已符合设定或受到锁定与唯一影响保护".into()
                            };
                        }
                        _ => {}
                    }
                }
            }
            Ok(_) => {}
            Err(error) => {
                if state.session.is_none() {
                    state.pose_return = None;
                } else {
                    state.commit_failed = true;
                }
                state.notice = error;
            }
        }
        state.bump();
    }
    if let Some(waiting) = state.awaiting_scene.as_ref() {
        let current = target.matches(&waiting.key) && target.authoring.as_deref().zip(target.browser.as_deref())
            .is_some_and(|(authoring, browser)| waiting.source.origin.current(&editor, authoring, browser).is_ok())
            && matches!(sidebar.right, EditorRightSidebarTab::Scene | EditorRightSidebarTab::Weights);
        if !current {
            let retired = state.awaiting_scene.take();
            AsyncComputeTaskPool::get().spawn(async move { drop(retired) }).detach();
            state.notice.clear();
            state.bump();
        } else if let Some((root, gltf, world)) = target.displayed_scene(&waiting.source) {
            let waiting = state.awaiting_scene.take().expect("已确认的场景蒙皮来源");
            let mut next = Session::with_source(waiting.key, gltf, waiting.doc,
                Source::Scene { frozen: waiting.source, root, world });
            let mut preserve_baseline = false;
            if let Some(previous) = state.session.take() {
                if previous.key == next.key {
                    preserve_baseline = state.refresh_selection;
                    next.inherit_settings(&previous, state.refresh_selection);
                }
                AsyncComputeTaskPool::get().spawn(async move { drop(previous) }).detach();
            }
            if !preserve_baseline { state.baseline_revision = state.baseline_revision.wrapping_add(1); }
            state.session = Some(next);
            state.refresh_selection = false;
            state.commit_failed = false;
            state.refresh = true;
            state.notice.clear();
            activate_weights(&mut state, &mut sidebar);
            state.bump();
        }
    }
    if !state.busy() && !state.commit_failed && sidebar.right == EditorRightSidebarTab::Weights
        && let (Some(animation), Some(session)) = (animation.as_deref(), state.session.as_ref())
        && !session.dirty() && !session.stale && target.matches(&session.key)
        && (target.source_conflict(Some(animation), session) || !target.projection_ready(session))
        && let Some(key) = target.key()
        && let Some(owner) = target.owner(&key)
        && let Some(source) = frozen_source(animation, &key, owner)
        && target.preview.displayed_model_document(&source).is_some()
    {
        open(&mut state, key, owner, None, &target, &mut sidebar, *operations, Some(animation));
    }
    if !state.busy() && !state.commit_failed && state.awaiting_scene.is_none()
        && sidebar.right == EditorRightSidebarTab::Weights
        && let Some(session) = state.session.as_ref().filter(|session| !session.dirty() && !session.stale
            && target.matches(&session.key) && (target.source_conflict(animation.as_deref(), session)
                || !target.projection_ready(session)))
        && let Source::Scene { frozen, .. } = &session.source
        && let (Some(authoring), Some(browser)) = (target.authoring.as_deref(), target.browser.as_deref())
        && !authoring.source_glb_busy && !authoring.saving
    {
        let key = session.key.clone();
        match frozen.origin.rebind(&editor, authoring, browser) {
            Ok(origin) => open_scene(&mut state, key, origin, *operations),
            Err(error) => { state.notice = error; state.bump(); }
        }
    }
    if !state.busy() && state.refresh && state.session.as_ref().is_some_and(|session| target.projection_ready(session)) {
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
                }
            }
            state.bump();
        }
    }
    if sidebar.right == EditorRightSidebarTab::Weights
        && let Some(animation) = animation.as_deref_mut()
    {
        commit_weights(&mut state, &target, animation);
    }
    if sidebar.right == EditorRightSidebarTab::Weights { commit_scene_weights(&mut state, &target); }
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
            if state.session.as_ref().is_some_and(|session| session.key.scene.is_some()) {
                sidebar.reveal_scene_properties();
            } else {
                sidebar.reveal_asset_properties();
            }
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
        fn prepare(&self, _: EditRequest, _: &AtomicBool) -> Result<Prepared, String> { unreachable!() }
        fn encode_bytes(&self, _: &[Arc<[VertexWeights]>], _: &AtomicBool) -> Result<Arc<Vec<u8>>, String> { unreachable!() }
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
        let skin = Arc::new(Skin { index: 0, joints: vec![Joint { node: 0, name: "bone".into(), parent: None, opposite: None, rest: Vec3::ZERO }], mirror: None });
        let doc = Arc::new(TestWeights(SurfaceInfo { mesh: 0, primitive: 0, name: "part".into(), skin, original }));
        let key = Key { root: root.clone(), path: "model.glb".into(), tab: 1, scene: None };
        let owner = ModelEditOwner { tab: 1, root: Entity::PLACEHOLDER, generation: 1 };
        let mut session = Session::new(key.clone(), Handle::default(), doc, source.clone(), owner);
        let edited: Arc<[VertexWeights]> = vec![VertexWeights { joints: [0; 4], weights: [0.5, 0.5, 0.0, 0.0] }].into();
        session.drafts[0].weights = edited.clone();
        let mut state = WeightEditor { session: Some(session), commit: Some(Commit::Asset { key, source: source.clone(), cursor: 0 }), ..default() };
        poll_commit(&mut state, &animation);
        let session = state.session.as_ref().unwrap();
        assert!(state.commit_failed && state.commit.is_none() && session.dirty());
        assert!(Arc::ptr_eq(&session.drafts[0].weights, &edited));
        assert!(Arc::ptr_eq(session.asset_source().unwrap().0, &source));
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
        let key = Key { root: root.clone(), path: "model.glb".into(), tab: 1, scene: None };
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
