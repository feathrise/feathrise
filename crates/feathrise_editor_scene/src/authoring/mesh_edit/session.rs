//! 采样本帧的可编辑来源、冻结进入意图并准备工作网格。输入只消费同一版画面与文档。

use super::*;
use crate::authoring::source_glbs::surface::SurfaceInput;
use crate::ui::asset_preview::{AssetPreviewState, DocumentState};
use super::super::native_source::{NativeSource, SceneNativeEntry};

/// 只有同一版本短暂等待资产时才接收点选与变换起点。等待新文档或失败时不复用旧画面。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Projection {
    Ready,
    Assets,
    Canvas,
    Failed(String),
}

impl Projection {
    pub(super) fn message(&self) -> &str {
        match self {
            Self::Failed(error) => error,
            Self::Assets | Self::Canvas => WAIT_CANVAS,
            Self::Ready => EDIT_HINT,
        }
    }

    fn surface(preview: Option<&AssetPreviewState>, document: &Arc<feathrise_editor_animation_model::data::AnimationDocument>,
        node: usize, entity: Entity, world: Mat4, canvas: bool, editing: bool) -> Self {
        let surface = preview.and_then(|p| p.modeling_surface_result(document, node, entity, world));
        match surface {
            Some(Err(error)) if editing => Self::Failed(error.to_owned()),
            _ if !canvas => Self::Canvas,
            None if editing => Self::Assets,
            _ => Self::Ready,
        }
    }
}

#[derive(Clone)]
pub(in crate::authoring::mesh_edit) struct NativeFrame {
    pub(super) origin: NativeOrigin,
    pub(super) root: Entity,
    pub(super) node: usize,
    pub(super) entity: Entity,
    pub(super) world: Mat4,
    pub(super) busy: bool,
    pub(super) projection: Projection,
}

impl NativeFrame {
    pub(super) fn ready(&self) -> bool { self.projection == Projection::Ready }
    pub(super) fn waiting(&self) -> bool { self.projection == Projection::Assets }

    pub(super) fn target(&self, pending_commit: Option<PendingCommit>) -> EditTarget {
        EditTarget::Native(NativeTarget { origin: self.origin.clone(), root: self.root, node: self.node,
            entity: self.entity, world: self.world, source: None, pending_commit })
    }

    pub(super) fn matches_target(&self, target: &NativeTarget) -> bool {
        target.origin.same_version(&self.origin) && target.root == self.root && target.node == self.node
            && target.entity == self.entity && target.world == self.world
    }

    pub(super) fn scene_entry(&self) -> Option<SceneNativeEntry> {
        let NativeOrigin::Scene { object, source, edits, hash } = &self.origin else { return None; };
        Some(SceneNativeEntry {
            object: object.clone(), source: source.clone(), edits: edits.clone(), hash: hash.clone(),
            root: self.root, node: self.node, entity: self.entity, world: self.world,
        })
    }

    /// 等待动画归还时只刷新同一实例的显示姿态；文件、草稿及节点地址仍必须完全一致。
    pub(super) fn matches_scene_entry_source(&self, entry: &SceneNativeEntry) -> bool {
        let NativeOrigin::Scene { object, source, edits, hash } = &self.origin else { return false; };
        object == &entry.object && source.same_address(&entry.source)
            && edits.verify_current(&entry.edits).is_ok() && hash == &entry.hash
            && self.root == entry.root && self.node == entry.node
            && self.entity == entry.entity
    }
}

impl FileSelection {
    /// 首次拿到文档就冻结这一版。目录折叠只改变行修订，不应让原请求转到别的节点或草稿。
    pub(super) fn keep_current(&mut self, next: &Self) -> bool {
        if self.node != next.node || !self.binding.same_model(&next.binding) { return false; }
        if let Some(previous) = &self.document {
            return next.document.as_ref().is_some_and(|current| Arc::ptr_eq(previous, current));
        }
        self.document = next.document.clone();
        true
    }
}

/// 采样和处理在同一条系统管线中执行，避免资源或目录在处理输入的一半被重新解析。
#[derive(Default)]
pub(in crate::authoring::mesh_edit) struct SessionFrame {
    pub(super) asset_host: bool,
    pub(super) shortcuts: crate::ui::action_availability::MeshShortcuts,
    pub(super) file: Option<FileSelection>,
    pub(super) scene_choice: Option<entry::SceneChoice>,
    pub(super) entry_error: Option<String>,
    pub(super) asset_target_current: bool,
    pub(super) native: Option<NativeFrame>,
    /// 选择和实例分别就绪。输入阶段按本次采样的索引借用记录，不重复查询目录。
    pub(super) builtin_index: Option<usize>,
    pub(super) builtin: Option<DirectInstance>,
}

pub(super) fn direct_identity_matches(scene: &feathrise_scene_content::SceneId,
    record: &feathrise_scene_content::ScenePlacementRecord, root: Entity,
    instance: &feathrise_scene::ScenePlacementInstance, source_node: Entity) -> bool
{
    instance.is_active() && instance.scene_id() == scene && instance.id() == record.id
        && instance.asset_path() == record.asset_path && instance.asset_target() == record.asset_target
        && source_node == root
}

#[derive(SystemParam)]
pub(in crate::authoring::mesh_edit) struct SessionView<'w, 's> {
    pointer: ViewportPointer<'w, 's>,
    tree: crate::ui::asset_preview::gltf_tree::TreeView<'w>,
    animation: Option<Res<'w, crate::ui::asset_preview::AnimationEditorState>>,
    preview: Option<Res<'w, AssetPreviewState>>,
    scene_projection: Option<Res<'w, crate::ui::scene_source_glb::SceneProjection>>,
    globals: Query<'w, 's, &'static GlobalTransform>,
    scene: SourceNodeLookup<'w, 's>,
    selected: Option<Res<'w, crate::SelectedPlacementViewportState>>,
    root_index: Option<Res<'w, crate::ui::placement_instances::PlacementInstanceIndex>>,
    roots: Query<'w, 's, (Entity, &'static feathrise_scene::ScenePlacementInstance)>,
    direct: Query<'w, 's, (&'static ChildOf, &'static Mesh3d), With<feathrise_scene::ScenePlacementPrimitiveVisual>>,
    surface_groups: Query<'w, 's, (&'static crate::ui::asset_preview::surface_projection::NodeSurfaceGroup, Option<&'static ChildOf>)>,
}

impl SessionView<'_, '_> {
    fn file_frame(&mut self, editor: &SceneEditorState, state: &MeshEditState) -> Option<SessionFrame> {
        use crate::ui::asset_preview::types::AssetPreviewModelTarget;
        let mut result = SessionFrame { asset_host: true, ..default() };
        let selected = {
            let tree = &self.tree;
            tree.model_path()?;
            let frozen = if let Some(EditTarget::Native(target)) = state.target.as_ref()
                && let NativeOrigin::Asset { binding, .. } = &target.origin {
                result.asset_target_current = tree.owns_mesh_node(editor, binding, target.node);
                state.moving().then_some((binding, target.node))
            } else { None };
            tree.viewport_node(editor, frozen).map(|(binding, node)| FileSelection { binding, node, document: None })
        };
        // 树已有明确选中节点时就能记下意图，画布中的模型实体可以稍后才诞生。
        if let Some(mut file) = selected {
            let binding = &file.binding;
            let node = file.node;
            result.native = (|| {
                let animation = self.animation.as_deref()?;
                let source = binding.asset_root.join(&binding.path);
                let preview = self.preview.as_ref().filter(|preview| preview.selected_tab == Some(binding.tab))?;
                use crate::ui::asset_preview::types::{AssetPreviewContent, AssetPreviewPhase};
                if animation.failed.as_ref() == Some(&source) {
                    result.entry_error = Some(animation.status.clone());
                    return None;
                }
                if matches!(&preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Failed, .. }) {
                    result.entry_error = Some(preview.status.clone());
                    return None;
                }
                if animation.active.as_deref() != Some(source.as_path()) { return None; }
                let session = animation.sessions.get(&source)?;
                let document = session.document.clone();
                file.document = Some(document.clone());
                if session.source_changed { result.entry_error = Some("源文件已在外部更改，请重新加载后再编辑".into()); }
                let (model, root) = preview.modeling_base()?;
                if model.target != AssetPreviewModelTarget::Scene0 { return None; }
                let canvas = preview.modeling_base_document(&document).is_some();
                let Some(scene_node) = model.scene_nodes.get(&node) else {
                    if canvas { result.entry_error = Some("选中节点不在当前模型场景中".into()); }
                    return None;
                };
                let entity = scene_node.entity;
                let world = self.globals.get(entity).ok()?.to_matrix();
                if !world.is_finite() || !world.inverse().is_finite() {
                    result.entry_error = Some("网格变换不可逆，请检查缩放".into());
                    return None;
                }
                let projection = if session.source_changed {
                    Projection::Failed("源文件已在外部更改，请重新加载后再编辑".into())
                } else {
                    Projection::surface(Some(preview), &document, node, entity, world, canvas, result.asset_target_current)
                };
                let viewport = self.pointer.document_host()?;
                Some(NativeFrame { origin: NativeOrigin::Asset { binding: binding.clone(), document, viewport },
                    root, node, entity, world, busy: animation.busy(), projection })
            })();
            result.file = Some(file);
        }
        Some(result)
    }

    /// 内置网格和已写入主场景的网格共用同一份活动根、图元归属与实际姿态核验。
    fn direct_instance(&self, record: &feathrise_scene_content::ScenePlacementRecord,
        session: &EditorAuthoringSession) -> Option<DirectInstance> {
        let scene = &session.draft.as_ref()?.scene_id;
        let selected = self.selected.as_ref()?;
        let (root, primitive) = match record.asset_target {
            feathrise_scene_content::ScenePlacementAssetTarget::Primitive { .. } =>
                selected.exact_direct_primitive(scene, &record.id)?,
            _ => selected.direct_mesh_witness(scene, &record.id)?,
        };
        let (active, _) = crate::viewport::resolve_active_root(scene, &record.id, session,
            self.root_index.as_deref()?, &self.roots).ok()??;
        let (_, instance) = self.roots.get(root).ok()?;
        let (parent, _) = self.direct.get(primitive).ok()?;
        let node = crate::viewport::primitive_source_node(parent.parent(), &self.surface_groups)?;
        if active != root || !direct_identity_matches(scene, record, root, instance, node) {
            return None;
        }
        let world = self.globals.get(root).ok()?.to_matrix();
        (world.is_finite() && world.inverse().is_finite()).then_some(DirectInstance { root, world })
    }

    fn scene_frame(&self, browser: &crate::ui::gltf_browser::EditorGltfBrowserState,
        editor: &SceneEditorState, session: &EditorAuthoringSession,
        viewport: Option<&SceneEditorViewportState>,
        placement: Option<(usize, &feathrise_scene_content::ScenePlacementRecord)>) -> Option<NativeFrame>
    {
        let viewport = viewport?;
        let draft = session.draft.as_ref()?;
        let (object, source, hash, root, node, entity, world) = if let Some(selected) = self.scene.current(browser, editor, session, viewport) {
            let source = crate::ui::scene_source_glb::resolve_source_target(selected.target, draft, false).ok()?;
            (selected.target.clone(), source, selected.source_hash.to_owned(), selected.root,
                selected.node_index, selected.entity, selected.world_from_node)
        } else {
            // 主场景直接图元没有 Scene0 子节点：沿用选中实例的分帧解析和唯一活动根。
            let (index, record) = placement?;
            if record.asset_path != draft.placements_path() || !matches!(record.asset_target,
                feathrise_scene_content::ScenePlacementAssetTarget::Primitive { .. }
                | feathrise_scene_content::ScenePlacementAssetTarget::Mesh { .. }) { return None; }
            let DirectInstance { root, world } = self.direct_instance(record, session)?;
            let (object, source, hash) = main_scene_source(session, index)?;
            let node = source.node.as_ref()?.index;
            (object, source, hash, root, node, root, world)
        };
        let entry = SceneNativeEntry {
            object: object.clone(), source: source.clone(), edits: draft.source_glb_edits.clone(),
            hash: hash.clone(), root, node, entity, world,
        };
        let projection = match self.scene_projection.as_deref() {
            Some(view) if view.ready(&entry) => Projection::Ready,
            Some(view) if view.error(&entry).is_some() => Projection::Failed(view.error(&entry)?.to_owned()),
            Some(view) if view.waiting_for_assets(&entry) => Projection::Assets,
            _ => Projection::Canvas,
        };
        Some(NativeFrame {
            origin: NativeOrigin::Scene { object, source, edits: draft.source_glb_edits.clone(), hash },
            root, node, entity, world, busy: session.source_glb_busy, projection,
        })
    }
}

pub(in crate::authoring::mesh_edit) fn sample(mut native: SessionView,
    context: MoveInputContext, editor: Res<SceneEditorState>, session: Res<EditorAuthoringSession>,
    state: Res<MeshEditState>, viewport: Option<Res<SceneEditorViewportState>>, keys: Res<ButtonInput<KeyCode>>,
    commands: crate::ui::action_availability::EditorActionInputs, gate: crate::ui::input_ownership::ShortcutGate,
    events: Option<Res<Messages<bevy::input::keyboard::KeyboardInput>>>) -> SessionFrame {
    let mut result = native.file_frame(&editor, &state).unwrap_or_default();
    if state.active() {
        let defaults = feathrise_editor_core::EditorKeyBindings::default();
        let bindings = context.preferences.as_ref().map_or(&defaults, |settings| &settings.editor_keybindings);
        result.shortcuts = commands.mesh_shortcuts(&editor, &gate, bindings, &keys, events.as_deref());
    }
    if result.asset_host || state.editing_wall() { return result; }
    let placement = viewport.as_deref().and_then(|view|
        selected_record(&editor, &session, &context.browser, &context.candidates, view));
    if let Some((index, record)) = placement.filter(|(_, record)| is_builtin_mesh(&record.asset_target)) {
        result.builtin_index = Some(index);
        // 只采样当前画面。已冻结的实例必须留到输入阶段与新帧比较，禁止移动中的手势跨根。
        result.builtin = native.direct_instance(record, &session);
        result.native = result.builtin.and_then(|DirectInstance { root, world }| {
            let scene = state.scene_document.as_ref()?;
            let (_, original) = scene.input.builtin()?;
            if original != record || !scene.input.current(&session) { return None; }
            let projection = Projection::surface(native.preview.as_deref(), &scene.document,
                scene.node, root, world, true, true);
            Some(NativeFrame { origin: scene.origin(), root, node: scene.node, entity: root,
                world, busy: session.source_glb_busy, projection })
        });
    } else {
        result.native = native.scene_frame(&context.browser, &editor, &session, viewport.as_deref(), placement);
    }
    // 已进入后也可能失去实例。沿用进入时的解析诊断，避免把确定的失败当作仍在加载。
    let inspect_selection = if state.active() { result.native.is_none() && result.builtin.is_none() }
        else { state.entering() || state.request == Some(MeshEditAction::Toggle) || keys.just_pressed(KeyCode::Tab) };
    if inspect_selection {
        match entry::scene_choice(&context, &editor, &session, &native.scene, native.selected.as_deref()) {
            Some(Ok(choice)) => result.scene_choice = Some(choice),
            Some(Err(error)) => result.entry_error = Some(error),
            None => {}
        }
    }
    result
}

impl crate::authoring::source_glbs::surface::SurfaceDraft {
    fn origin(&self) -> NativeOrigin {
        NativeOrigin::Scene { object: self.input.object.clone(), source: self.source.clone(),
            edits: self.input.edits().clone(), hash: self.hash.clone() }
    }
}

impl MeshEditState {
    pub(super) fn matches_frame(&self, frame: &NativeFrame) -> bool {
        matches!(&self.target, Some(EditTarget::Native(target)) if frame.matches_target(target))
    }

    /// 任何入口第一次打开、历史换代和确认后重载都通过同一任务读取文档及还原选区。
    pub(super) fn load_document(&mut self, session: &EditorAuthoringSession, documents: Option<&DocumentState>,
        previous: Option<SelectionTransfer>) -> Result<(), String> {
        enum Input {
            Scene(SurfaceInput, Option<(usize, String)>),
            File(NativeOrigin, usize),
        }
        let (world, input) = match self.target.as_ref().ok_or("未选择网格")? {
            EditTarget::Scene(target) => {
                let SceneBinding::Builtin(Some(instance)) = target.binding else { return Err("网格显示实例尚未就绪".into()); };
                (instance.world, Input::Scene(SurfaceInput::new(session, target.index)?, None))
            }
            EditTarget::Native(target) => (target.world, match &target.origin {
                NativeOrigin::Scene { object, source, hash, .. } => Input::Scene(
                    SurfaceInput::for_node(session, object, source)?, Some((target.node, hash.clone()))),
                NativeOrigin::Asset { .. } => Input::File(target.origin.clone(), target.node),
                NativeOrigin::Boundary(_) => unreachable!("边界由场景文档读取"),
            }),
        };
        let root = documents.ok_or("工程文件尚未就绪")?.asset_root().to_path_buf();
        self.jobs.submit_async_cancellable(JobKind::Enter, move |cancel| async move {
            if cancel.load(Ordering::Acquire) { return Err("网格读取已取消".into()); }
            let (origin, node, scene) = match input {
                Input::Scene(input, expected) => {
                    let scene = Arc::new(input.open(&root, world, &cancel).await?);
                    if expected.is_some_and(|(node, hash)| node != scene.node || hash != scene.hash) {
                        return Err("读取网格时来源已变化".into());
                    }
                    (scene.origin(), scene.node, Some(scene))
                }
                Input::File(origin, node) => (origin, node, None),
            };
            let document = match &origin {
                NativeOrigin::Asset { document, .. } => document,
                _ => &scene.as_ref().ok_or("场景网格文档已失效")?.document,
            };
            let (source, mesh) = NativeSource::from_document(document, origin.clone(), node, world, &cancel)?;
            Prepared::native_source(source, mesh, scene, previous, &cancel)
        });
        Ok(())
    }

    /// 边界路径只有场景作者记录；普通模型无论是否带创建参数都必须读取实际文档。
    pub(super) fn load_boundary(&mut self) -> Result<(), String> {
        let target = self.target.as_mut().and_then(EditTarget::scene_mut).ok_or("边界目标已变化")?;
        let path = target.boundary().cloned().ok_or("空气墙路径已变化")?;
        let mut record = target.record.clone();
        let count = path.surface.as_ref().map_or(path.points.len() * 2, |s| s.geometry.vertex_count());
        let work = move |cancel: &AtomicBool| {
            if cancel.load(Ordering::Acquire) { return Err("空气墙网格准备已取消".into()); }
            if path.surface.is_none() {
                record = crate::authoring::boundary::mesh_record(&path, Some(path.editable_surface()?));
            }
            record.asset_target.validate().map_err(|error| error.to_string())?;
            if cancel.load(Ordering::Acquire) { return Err("空气墙网格准备已取消".into()); }
            let (source, mesh) = NativeSource::from_boundary(&record)?;
            Ok(Prepared::AuthorSource { record, source: Arc::new(source), mesh, selected: MeshSelection::default() })
        };
        if count > IMMEDIATE_VERTICES {
            self.jobs.submit(JobKind::Enter, work);
        } else if let Prepared::AuthorSource { record, source, mesh, .. } = work(&AtomicBool::new(false))? {
            target.record = record;
            target.source = Some(source);
            self.world_mesh = Some(mesh);
        }
        Ok(())
    }

    pub(super) fn begin(&mut self, target: EditTarget, owner: &mut NativeContext, session: &EditorAuthoringSession,
        editor: &mut SceneEditorState, world: &mut EditWorld) {
        self.pending_entry = None;
        self.target = Some(target);
        self.selected = MeshSelection::default();
        self.kind = MeshElementKind::Vertex;
        if !self.supports_tool(self.tool) { self.tool = ViewportMode::Move; }
        let result = if self.editing_wall() { self.load_boundary() } else { self.load_document(session, owner.documents.as_deref(), None) };
        if let Err(error) = result {
            exit(self, world);
            editor.status = format!("无法进入网格编辑：{error}");
            return;
        }
        self.release_capture = true;
        editor.tool = EditorTool::Inspect;
        editor.placement_transform_enabled = false;
        // MoveInputContext 已读同一资源，帧结束前统一切换模式。
        world.commands.queue(|world: &mut World| {
            if let Some(mut mode) = world.get_resource_mut::<ViewportModeState>() { mode.mode = ViewportMode::Select; }
        });
        editor.status = if self.world_mesh.is_some() { EDIT_HINT } else { "正在准备网格选区，Tab 返回对象模式" }.into();
    }
}
