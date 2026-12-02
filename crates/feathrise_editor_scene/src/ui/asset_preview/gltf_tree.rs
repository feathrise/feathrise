//! GLB 场景树的数据适配。行池、布局及树交互由公共场景树承载。

use super::{AssetPreviewState, AssetPreviewWorkspace, DocumentState};
use crate::{
    SceneEditorSystemSet,
    resources::{SceneEditorLayoutState, SceneEditorNumericScrubMouseGuard, SceneEditorState},
    ui::{
        sidebars::{EditorNavigatorTab, EditorRightSidebarTab, SceneEditorSidebarState},
        theme as colors,
        vegetation_preset_editor::{PresetWorkspaceTab, VegetationPresetEditorState},
    },
};
use bevy::{
    camera::visibility::{RenderLayers, VisibilitySystems},
    ecs::system::SystemParam,
    gizmos::config::{GizmoConfigGroup, GizmoConfigStore},
    prelude::*,
    tasks::{AsyncComputeTaskPool, IoTaskPool, Task, futures::check_ready},
    transform::TransformSystems,
};
use feathrise_author_tools::SelectionPreview;
use feathrise_editor_core::constants::render_layers::SCENE_EDITOR_ASSET_PREVIEW_LAYER;
use feathrise_editor_ui::{EditorButtonClick, localization::EditorLocale};
use feathrise_editor_animation_model::types::SkeletonMapping;
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[path = "gltf_tree_data.rs"]
pub(super) mod data;

/// 公共行池上的 GLB 数据身份，换绑时废弃上一行的点击。
#[derive(Component, Clone, Default)]
pub(crate) struct Slot {
    pub(crate) bound: Option<(u64, usize, usize, EditorLocale)>,
}

/// 公共箭头上的 GLB 数据身份；根行使用 `usize::MAX`。
#[derive(Component, Clone, Default)]
pub(crate) struct Branch { pub(crate) bound: Option<(u64, usize)> }

#[derive(Clone, PartialEq, Eq)]
struct Source {
    root: PathBuf,
    path: String,
    generation: u64,
}

impl Source {
    fn key(&self) -> (&Path, &str, u64) {
        (&self.root, &self.path, self.generation)
    }
}

type Rows = Result<data::Tree, String>;

struct Work {
    source: Option<Source>,
    cancel: Arc<AtomicBool>,
    task: Task<Option<Rows>>,
}

enum SelectionEdit {
    Range { start: usize },
    Remove { index: usize },
    Insert { index: usize },
}

struct PendingSelection {
    revision: u64,
    target: usize,
    edit: SelectionEdit,
    count: usize,
    rows: Vec<usize>,
}

#[derive(Resource, Default)]
pub(crate) struct TreeState {
    last_central_glb: Option<u64>,
    selected: Option<Source>,
    complete: Option<(Source, Rows)>,
    work: Option<Work>,
    revision: u64,
    scroll_revision: u64,
    selected_row: Option<usize>,
    selected_rows: Arc<Vec<usize>>,
    selection_anchor: Option<usize>,
    pending_selection: Option<PendingSelection>,
    queued_toggles: VecDeque<usize>,
    root_collapsed: bool,
    branch_edit: Option<data::BranchEdit>,
}

impl TreeState {
    /// 资产行的名称与父路径来自完整结构，包括被折叠隐藏的行。
    pub(crate) fn search_len(&self) -> Option<usize> { Some(self.result()?.as_ref().ok()?.len()) }

    pub(crate) fn search_failed(&self) -> bool { self.result().is_some_and(Result::is_err) }

    pub(crate) fn search_label(&self, raw: usize, locale: EditorLocale) -> Option<String> {
        self.result()?.as_ref().ok()?.get(raw).map(|row| label(row, locale).0)
    }

    pub(crate) fn full_name(&self, raw: usize) -> Option<&str> {
        let name = self.result()?.as_ref().ok()?.get(raw)?.name.source();
        (!name.is_empty()).then_some(name)
    }

    pub(crate) fn extended_search_name(&self, raw: usize) -> Option<&str> {
        self.result()?.as_ref().ok()?.get(raw)?.name.extended_search()
    }

    pub(crate) fn search_path(&self, raw: usize) -> Option<String> {
        self.ancestor_path(raw, data::Name::caption)
    }

    pub(crate) fn full_path(&self, raw: usize) -> Option<String> {
        self.ancestor_path(raw, data::Name::source)
    }

    fn ancestor_path(&self, raw: usize, name: fn(&data::Name) -> &str) -> Option<String> {
        let tree = self.result()?.as_ref().ok()?;
        tree.get(raw)?;
        let mut parts = Vec::new();
        let mut ancestor = tree.parent(raw);
        while let Some(parent) = ancestor {
            let name = name(&tree.get(parent)?.name);
            if !name.is_empty() { parts.push(name); }
            ancestor = tree.parent(parent);
        }
        parts.reverse();
        Some(parts.join(" / "))
    }

    pub(crate) fn reveal_raw(&mut self, revision: u64, raw: usize, select: bool) -> Option<usize> {
        if self.revision != revision { return None; }
        let visible = self.result_mut()?.as_mut().ok()?.reveal(raw)?;
        self.branch_edit = None;
        self.root_collapsed = false;
        if select { self.select_rows(raw, visible, crate::ui::gltf_browser::TreeModifiers::default()); }
        self.revision = self.revision.wrapping_add(1);
        Some(visible)
    }

    fn clear_selection(&mut self) {
        self.selected_row = None;
        self.selected_rows = Arc::default();
        self.selection_anchor = None;
        self.pending_selection = None;
        self.queued_toggles.clear();
    }

    fn select_rows(&mut self, raw: usize, visible: usize, modifiers: crate::ui::gltf_browser::TreeModifiers) {
        self.discard_stale_selection();
        if modifiers.range
            && let Some(tree) = self.result().and_then(|result| result.as_ref().ok())
            && let Some(anchor) = self.selection_anchor.and_then(|anchor| tree.visible_position(anchor))
        {
            let (start, end) = (anchor.min(visible), anchor.max(visible));
            let count = end - start + 1;
            self.queued_toggles.clear();
            self.pending_selection = Some(PendingSelection {
                revision: self.revision, target: raw, edit: SelectionEdit::Range { start },
                count, rows: Vec::with_capacity(count),
            });
            self.advance_selection();
        } else if modifiers.toggle {
            self.selection_anchor = Some(raw);
            self.queued_toggles.push_back(raw);
            if self.pending_selection.is_none() { self.advance_selection(); }
        } else {
            self.pending_selection = None;
            self.queued_toggles.clear();
            self.selected_row = Some(raw);
            self.selected_rows = Arc::new(vec![raw]);
            self.selection_anchor = Some(raw);
        }
    }

    fn discard_stale_selection(&mut self) {
        if self.pending_selection.as_ref().is_some_and(|work| work.revision != self.revision) {
            self.pending_selection = None;
            self.queued_toggles.clear();
        }
    }

    fn advance_selection(&mut self) {
        self.discard_stale_selection();
        let Some(mut work) = self.pending_selection.take().or_else(|| {
            let target = self.queued_toggles.pop_front()?;
            let (edit, count) = match self.selected_rows.binary_search(&target) {
                Ok(index) => (SelectionEdit::Remove { index }, self.selected_rows.len() - 1),
                Err(index) => (SelectionEdit::Insert { index }, self.selected_rows.len() + 1),
            };
            Some(PendingSelection { revision: self.revision, target, edit, count, rows: Vec::with_capacity(count) })
        }) else { return; };
        let Some(Ok(tree)) = self.result() else { return; };
        // 只收集当前展开后真正可见的行。树顺序始终按原始索引递增，整组选完后一次发布。
        let start = work.rows.len();
        let budget = match work.edit {
            SelectionEdit::Range { .. } => crate::ui::gltf_browser::MAX_GLTF_ENTRY_ROWS_PER_FRAME,
            // Ctrl 只复制紧凑的原行序号，不遍历层级，使用现有字节拷贝预算。
            _ => crate::ui::gltf_browser::MAX_GLTF_ENTRY_STRING_BYTES_PER_FRAME / std::mem::size_of::<usize>(),
        };
        let end = (start + budget).min(work.count);
        for cursor in start..end {
            let raw = match work.edit {
                SelectionEdit::Range { start } => tree.visible_at(start + cursor),
                SelectionEdit::Remove { index } => self.selected_rows.get(cursor + usize::from(cursor >= index)).copied(),
                SelectionEdit::Insert { index } if cursor == index => Some(work.target),
                SelectionEdit::Insert { index } => self.selected_rows.get(cursor - usize::from(cursor > index)).copied(),
            };
            let Some(raw) = raw else { return; };
            work.rows.push(raw);
        }
        if end != work.count {
            self.pending_selection = Some(work);
            return;
        }
        self.selected_row = work.rows.binary_search(&work.target).ok().map(|_| work.target)
            .or_else(|| work.rows.last().copied());
        self.selected_rows = Arc::new(work.rows);
    }

    fn result(&self) -> Option<&Rows> {
        let (source, rows) = self.complete.as_ref()?;
        (Some(&*source) == self.selected.as_ref()).then_some(rows)
    }

    fn result_mut(&mut self) -> Option<&mut Rows> {
        let (source, rows) = self.complete.as_mut()?;
        (Some(&*source) == self.selected.as_ref()).then_some(rows)
    }

    /// 只接受当前标签、资产根和模型代对应的正式树选择，避免热更新后聚焦旧节点。
    pub(crate) fn focus_target(&self, root: &Path, path: &str, generation: u64, tab: u64) -> Option<FocusTarget> {
        if self.last_central_glb != Some(tab)
            || self.selected.as_ref().map(Source::key) != Some((root, path, generation))
        {
            return None;
        }
        let tree = self.result()?.as_ref().ok()?;
        let index = self.selected_row?;
        let row = tree.get(index)?;
        match row.kind {
            data::Kind::Scene if row.index == 0 => Some(FocusTarget::Scene),
            data::Kind::Node | data::Kind::Joint => Some(FocusTarget::Node(row.index)),
            data::Kind::Mesh(_) | data::Kind::Skin(_) => {
                // 图元和蒙皮直接跟在所属节点后，蒙皮之前可能还有一行网格。
                let previous = tree.get(index.checked_sub(1)?)?;
                let parent = if matches!(previous.kind, data::Kind::Mesh(_)) {
                    tree.get(index.checked_sub(2)?)?
                } else { previous };
                (parent.depth + 1 == row.depth && matches!(parent.kind, data::Kind::Node | data::Kind::Joint))
                    .then_some(FocusTarget::Node(parent.index))
            }
            _ => None,
        }
    }

    /// 重定向预览中场景树使用目标节点索引，动作姿态使用已发布映射中的源节点索引。
    pub(crate) fn mapped_focus_node(&self, mapping: &SkeletonMapping) -> Option<usize> {
        let row = self.result()?.as_ref().ok()?.get(self.selected_row?)?;
        matches!(row.kind, data::Kind::Node | data::Kind::Joint)
            .then(|| mapping.names.get(row.name.source()).copied()).flatten()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FocusTarget { Scene, Node(usize) }

#[derive(Default, Reflect, GizmoConfigGroup)]
struct MeshSelectionGizmos;

pub(super) fn install(app: &mut App) {
    app.init_resource::<TreeState>()
        .init_gizmo_group::<MeshSelectionGizmos>()
        .add_systems(Startup, |mut store: ResMut<GizmoConfigStore>| {
            let (config, _) = store.config_mut::<MeshSelectionGizmos>();
            config.render_layers = RenderLayers::layer(SCENE_EDITOR_ASSET_PREVIEW_LAYER);
            config.depth_bias = -1.0;
            config.line.width = 2.5;
        })
        .add_systems(PostUpdate, draw_selected_mesh
            .after(TransformSystems::Propagate)
            .after(VisibilitySystems::VisibilityPropagate))
        // 权重选骨须先于权重输入和打开资产；动画选骨则在打开资产后核对新目标。
        .add_systems(Update, weight_row_input
            .before(super::opening::open).in_set(SceneEditorSystemSet::Input))
        // 公共树先恢复资产属性，动画同帧才能从配置页选中对应骨骼。
        .add_systems(Update, animation_row_input.after(super::opening::open)
            .after(crate::ui::gltf_browser::handle_gltf_browser_input)
            .in_set(SceneEditorSystemSet::Input))
        .add_systems(
            Update,
            update
                .after(super::loading::poll_asset_preview_loading)
                .in_set(SceneEditorSystemSet::Tasks),
        );
}

fn draw_selected_mesh(
    editor: Res<SceneEditorState>,
    state: Res<TreeState>,
    documents: Res<DocumentState>,
    media: Res<AssetPreviewWorkspace>,
    preview: Res<AssetPreviewState>,
    workspace: Res<VegetationPresetEditorState>,
    animation: (Option<Res<super::animation::AnimationPreviewRuntime>>, Option<Res<super::animation::WeightBinding>>),
    transforms: Query<(&GlobalTransform, &InheritedVisibility)>,
    mut gizmos: Gizmos<MeshSelectionGizmos>,
) {
    use super::types::{AssetPreviewContent, AssetPreviewModelTarget, AssetPreviewPhase};
    if !editor.open || editor.close_requested || !preview.render_visible
        || !matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. })
    {
        return;
    }
    let Some(path) = central_glb(&media, workspace.active_tab) else { return; };
    let Some(model) = preview.model.as_ref().filter(|model| model.target == AssetPreviewModelTarget::Scene0) else { return; };
    let Some(FocusTarget::Node(index)) = media.expanded.as_ref().and_then(|tab|
        state.focus_target(documents.asset_root(), path, model.generation, tab.id))
    else { return; };
    let Some(node) = model.scene_nodes.get(&index) else { return; };
    let Some(bounds) = node.local_bounds else { return; };
    let visible_transform = |entity| transforms.get(entity).ok().filter(|(_, visible)| visible.get()).map(|(transform, _)| transform);
    let Some(transform) = visible_transform(node.entity).or_else(|| {
        // 内嵌动画显示已发布姿态的实例，原 Scene0 暂时隐藏。通过同代索引定位显示中的网格节点。
        let (runtime, binding) = animation.0.as_deref().zip(animation.1.as_deref())?;
        runtime.weight_frame_root(binding, path)?;
        if runtime.in_place_hidden_scene != preview.scene_root()
            || binding.identity.as_ref()?.embedded_generation != Some(model.generation)
        { return None; }
        visible_transform(binding.node(runtime.front, index)?)
    }) else { return; };

    // 复用已发布的节点图元范围和公共选择框，单击只查当前节点，不扫描模型、不替换材质。
    let affine = transform.affine();
    let center = affine.transform_point3((bounds.minimum + bounds.maximum) * 0.5);
    let half = (bounds.maximum - bounds.minimum) * 0.5;
    let axes = [Vec3::X * half.x, Vec3::Y * half.y, Vec3::Z * half.z]
        .map(|axis| affine.transform_vector3(axis));
    if center.is_finite() && axes.iter().all(|axis| axis.is_finite()) {
        feathrise_scene::author_view::tools::draw_selection(&mut gizmos, &SelectionPreview {
            target: String::new(),
            center: center.to_array(),
            half_axes: axes.map(|axis| axis.to_array()),
            color: colors::TEXT_ACCENT.to_linear().to_f32_array(),
        });
    }
}

#[cfg(feature = "validation")]
pub(crate) fn selection_line_count(world: &World) -> Option<usize> {
    use bevy::gizmos::{GizmoAsset, GizmoHandles};
    let handle = world.get_resource::<GizmoHandles>()?.handles()
        .get(&std::any::TypeId::of::<MeshSelectionGizmos>())?.as_ref()?;
    let mesh = world.get_resource::<Assets<GizmoAsset>>()?.get(handle)?;
    Some(mesh.buffer().buffer().list_positions.len() / 2)
}

pub(crate) use feathrise_editor_animation_model::media::central_glb;

/// 右栏文件选择独立于中央标签。只有作者正在查看该模型的属性时才显示它的工程动作。
pub(crate) fn owns_properties(
    media: &AssetPreviewWorkspace,
    tab: PresetWorkspaceTab,
    selected_asset: Option<&str>,
) -> bool {
    central_glb(media, tab).is_some_and(|path| selected_asset == Some(path))
}

fn weight_pick(row: &data::Row) -> Option<super::weights::TreePick> {
    use super::weights::TreePick;
    match row.kind {
        data::Kind::Joint => Some(TreePick::Joint(row.index)),
        data::Kind::Mesh(_) => Some(TreePick::Mesh(row.index)),
        data::Kind::Skin(_) => Some(TreePick::Skin(row.index)),
        _ => None,
    }
}

pub(super) fn current_source(
    state: &TreeState, documents: &DocumentState, media: &AssetPreviewWorkspace,
    preview: &AssetPreviewState, workspace: &VegetationPresetEditorState,
) -> bool {
    let Some(path) = central_glb(media, workspace.active_tab) else { return false; };
    let Some(model) = preview.model.as_ref() else { return false; };
    state.last_central_glb == media.expanded.as_ref().map(|entry| entry.id)
        && preview.selected_path.as_deref() == Some(path)
        && state.selected.as_ref().map(Source::key) == Some((documents.asset_root(), path, model.generation))
}

/// 用已采用树的后台索引查找真实网格，绑定当前资源和虚拟树版本。
impl TreeState {
    pub(super) fn viewport_mesh_row(&self, target: super::model_selection::MeshTarget) -> Option<(u64, usize)> {
        let tree = self.result()?.as_ref().ok()?;
        let raw = match target {
            super::model_selection::MeshTarget::SceneNode(node) => tree.scene_mesh_row(node)?,
            super::model_selection::MeshTarget::Primitive(mesh) => tree.mesh_row(mesh)?,
        };
        Some((self.revision, raw))
    }
}

pub(super) fn weight_row_input(
    state: Res<TreeState>,
    sidebar: Res<SceneEditorSidebarState>,
    documents: Res<DocumentState>,
    media: Res<AssetPreviewWorkspace>,
    preview: Res<AssetPreviewState>,
    workspace: Res<VegetationPresetEditorState>,
    guard: Option<Res<SceneEditorNumericScrubMouseGuard>>,
    clicks: Query<(&Slot, &EditorButtonClick), Changed<EditorButtonClick>>,
    mut picks: MessageWriter<super::weights::TreePick>,
) {
    if sidebar.right != EditorRightSidebarTab::Weights || !sidebar.scene_tree_visible()
        || guard.as_ref().is_some_and(|guard| guard.blocked())
        || !current_source(&state, &documents, &media, &preview, &workspace) { return; }
    let Some(Ok(rows)) = state.result() else { return };
    for (slot, click) in &clicks {
        if click.is_clicked() && let Some((revision, index, _, _)) = slot.bound
            && revision == state.revision && let Some(pick) = rows.get(index).and_then(weight_pick)
        {
            picks.write(pick);
            break;
        }
    }
}

enum AnimationBoneRows<'a> {
    Direct,
    Mapped(&'a SkeletonMapping),
}

impl AnimationBoneRows<'_> {
    fn node(&self, row: &data::Row) -> Option<usize> {
        // 纯动作 GLB 没有 skin，动画骨骼在场景树中仍是普通 Node。
        if !matches!(row.kind, data::Kind::Node | data::Kind::Joint) {
            return None;
        }
        match self {
            Self::Direct => Some(row.index),
            Self::Mapped(mapping) => mapping.names.get(row.name.source()).copied(),
        }
    }
}

fn animation_rows<'a>(
    state: &TreeState, animation: &super::animation::AnimationEditorState,
    binding: Option<&'a super::animation::WeightBinding>,
) -> Option<AnimationBoneRows<'a>> {
    let source = state.selected.as_ref()?;
    if !animation.editable() || !animation.visible() {
        return None;
    }
    if let Some(request) = animation.rig_preview.as_ref() {
        let host = &request.request;
        if host.host_path != source.path || host.host_generation != source.generation
            || host.asset_root != source.root || Some(host.host_tab) != state.last_central_glb
        {
            return None;
        }
        let binding = binding.filter(|binding| binding.active && binding.ready())?;
        let identity = binding.identity.as_ref()?;
        // 工程动作的骨骼索引与角色各自独立，只采用已发布绑定的对应关系。
        (identity.retarget && identity.source == request.source
            && identity.revision == animation.source_revision()
            && identity.request == animation.model_binding_revision)
            .then_some(AnimationBoneRows::Mapped(binding.mapping.as_ref()?))
    } else {
        (animation.source()?.strip_prefix(&source.root).ok()? == Path::new(&source.path))
            .then_some(AnimationBoneRows::Direct)
    }
}

fn animation_row_input(
    state: Res<TreeState>,
    sidebar: Res<SceneEditorSidebarState>,
    documents: Res<DocumentState>,
    media: Res<AssetPreviewWorkspace>,
    preview: Res<AssetPreviewState>,
    workspace: Res<VegetationPresetEditorState>,
    guard: Option<Res<SceneEditorNumericScrubMouseGuard>>,
    mut animation: Option<ResMut<super::animation::AnimationEditorState>>,
    binding: Option<Res<super::animation::WeightBinding>>,
    clicks: Query<(&Slot, &EditorButtonClick), Changed<EditorButtonClick>>,
) {
    if sidebar.right != EditorRightSidebarTab::Assets || !sidebar.scene_tree_visible()
        || guard.as_ref().is_some_and(|guard| guard.blocked())
    {
        return;
    }
    let Some(animation) = animation.as_mut().filter(|animation| !animation.busy()) else { return; };
    // 行绑定在 Tasks 阶段更新，Input 也要先验证标签和模型代次，避免松手时用上一份骨架。
    if !current_source(&state, &documents, &media, &preview, &workspace) { return; }
    let Some(target) = animation_rows(&state, animation, binding.as_deref()) else { return; };
    let Some(Ok(rows)) = state.result() else { return; };
    for (slot, click) in &clicks {
        if click.is_clicked() && let Some((revision, index, _, _)) = slot.bound
            && revision == state.revision && let Some(node) = rows.get(index).and_then(|row| target.node(row))
            && let Some(session) = animation.current_mut()
        {
            // 换骨只更换操作目标；同一帧内已编辑其他骨骼的局部姿势继续保留。
            session.select_node(node);
            animation.changed();
            break;
        }
    }
}

fn update(
    editor: Res<SceneEditorState>,
    documents: Res<DocumentState>,
    workspace: Res<VegetationPresetEditorState>,
    media: Res<AssetPreviewWorkspace>,
    preview: Res<AssetPreviewState>,
    mut sidebar: ResMut<SceneEditorSidebarState>,
    layout: Option<Res<SceneEditorLayoutState>>,
    mut state: ResMut<TreeState>,
) {
    let current = central_glb(&media, workspace.active_tab);
    let root = documents.asset_root();
    if editor.open && !editor.close_requested {
        let tab = current.and_then(|_| media.expanded.as_ref().map(|entry| entry.id));
        if state.last_central_glb != tab {
            state.last_central_glb = tab;
            if tab.is_some() && sidebar.navigator != EditorNavigatorTab::SceneTree {
                // 仅新激活的模型标签带到场景树。用户随后进入工程找参考时，稳定标签不抢回左栏。
                sidebar.navigator = EditorNavigatorTab::SceneTree;
            }
        }
    }
    let wanted = current.and_then(|path| {
        if !editor.open
            || editor.close_requested
            || root.as_os_str().is_empty()
            || preview.selected_path.as_deref() != Some(path)
            || preview.external_preview.is_some()
        {
            return None;
        }
        Some((root, path, preview.model.as_ref()?.generation))
    });
    if state.selected.as_ref().map(Source::key) != wanted {
        state.selected = wanted.map(|(root, path, generation)| Source {
            root: root.to_owned(),
            path: path.to_owned(),
            generation,
        });
        state.revision = state.revision.wrapping_add(1);
        state.scroll_revision = state.scroll_revision.wrapping_add(1);
        state.clear_selection();
        state.root_collapsed = false;
        state.branch_edit = None;
    }

    let mut stale = None;
    if let Some(work) = &mut state.work {
        if work.source.as_ref().map(Source::key) != wanted {
            work.cancel.store(true, Ordering::Release);
        }
        let Some(result) = check_ready(&mut work.task) else {
            return;
        };
        let work = state.work.take().unwrap();
        if !work.cancel.load(Ordering::Acquire) && work.source == state.selected {
            state.complete = work.source.zip(result);
            state.revision = state.revision.wrapping_add(1);
            state.scroll_revision = state.scroll_revision.wrapping_add(1);
            state.clear_selection();
        } else {
            stale = result;
        }
    }
    if state.complete.as_ref().map(|(source, _)| source.key()) == wanted && stale.is_none() {
        if state.pending_selection.is_some() || !state.queued_toggles.is_empty() {
            state.advance_selection();
        }
        return;
    }
    let previous = state.complete.take();
    // 只有作者实际切到左侧场景树才首次读取。相同 GLB 切去工程或场景目录保留已完成结果。
    let visible =
        sidebar.scene_tree_visible() && layout.as_ref().is_none_or(|layout| layout.content_shown());
    let source = state.selected.clone().filter(|_| visible);
    if source.is_none() && previous.is_none() && stale.is_none() {
        return;
    }
    let request = source.clone();
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = cancel.clone();
    // 当前读取完全结束才归还并发槽。旧树和迟到结果也在线程池释放，不在作者帧析构。
    let task = IoTaskPool::get().spawn(async move {
        drop((previous, stale));
        let source = request?;
        let bytes = match data::read_json(&source.root, &source.path, &worker_cancel) {
            Ok(bytes) => bytes,
            Err(error) => return Some(Err(error)),
        };
        // 文件读完后让出 IO worker。完整 JSON 解析和深度优先展开使用计算池。
        Some(
            AsyncComputeTaskPool::get()
                .spawn(async move { data::decode(&bytes, &worker_cancel)
                    .and_then(|rows| data::Tree::new(rows, &worker_cancel)) })
                .await,
        )
    });
    state.work = Some(Work {
        source,
        cancel,
        task,
    });
}

fn localized(locale: EditorLocale, chinese: &'static str, english: &'static str) -> &'static str {
    match locale {
        EditorLocale::Chinese => chinese,
        EditorLocale::English => english,
    }
}

fn label(row: &data::Row, locale: EditorLocale) -> (String, Color) {
    use data::Kind::*;
    let index = row.index;
    let (mut title, count, heading) = match row.kind {
        Scene => (
            format!("{} {index}", localized(locale, "场景", "Scene")),
            None,
            true,
        ),
        Node => (
            format!("{} {index}", localized(locale, "节点", "Node")),
            None,
            false,
        ),
        Joint => (
            format!("{} {index}", localized(locale, "骨骼", "Joint")),
            None,
            false,
        ),
        Mesh(count) => (
            format!("{} {index}", localized(locale, "网格", "Mesh")),
            Some((count, "图元", "primitives")),
            false,
        ),
        Skin(count) => (
            format!("{} {index}", localized(locale, "蒙皮", "Skin")),
            Some((count, "关节", "joints")),
            false,
        ),
        LooseNodes => (
            localized(locale, "未加入场景的节点", "Unassigned nodes").to_owned(),
            None,
            true,
        ),
        LooseAssets => (
            localized(locale, "未挂接的资源", "Unassigned assets").to_owned(),
            None,
            true,
        ),
    };
    let name = row.name.caption();
    if !name.is_empty() {
        if matches!(row.kind, Node) {
            title.clear();
        } else {
            title.push_str(" · ");
        }
        title.push_str(name);
    }
    if let Some((count, zh, en)) = count {
        use std::fmt::Write;
        let _ = write!(title, "  ({count} {})", localized(locale, zh, en));
    }
    (
        title,
        if heading {
            colors::TEXT_PRIMARY
        } else {
            colors::TEXT_VALUE
        },
    )
}

fn icon(row: &data::Row, collapsed: bool) -> &'static str {
    use data::Kind::*;
    match row.kind {
        Scene => "icons/editor/tree_scene.png",
        LooseNodes | LooseAssets => if collapsed { "icons/editor/tree_folder.png" } else { "icons/editor/tree_root.png" },
        Node => "icons/editor/tool_transform.png",
        Mesh(_) => "icons/editor/tree_mesh.png",
        Joint | Skin(_) => "icons/editor/tree_file.png",
    }
}

/// 公共场景树读取当前 GLB 的有界可见窗口，不复制节点数组。
#[derive(SystemParam)]
pub(crate) struct TreeView<'w> {
    state: Option<Res<'w, TreeState>>,
    media: Option<Res<'w, AssetPreviewWorkspace>>,
    workspace: Option<Res<'w, VegetationPresetEditorState>>,
    preview: Option<Res<'w, AssetPreviewState>>,
    documents: Option<Res<'w, DocumentState>>,
    hosted: Option<Res<'w, crate::workbench::WorkbenchModel>>,
    sidebar: Option<Res<'w, SceneEditorSidebarState>>,
    weights: Option<Res<'w, super::weights::WeightEditor>>,
    animation: Option<Res<'w, super::animation::AnimationEditorState>>,
    binding: Option<Res<'w, super::animation::WeightBinding>>,
}

pub(crate) struct VisibleRow {
    pub(crate) raw: usize,
    pub(crate) depth: usize,
    pub(crate) selected: bool,
    pub(crate) icon: &'static str,
}

impl TreeView<'_> {
    pub(crate) fn path(&self) -> Option<&str> {
        central_glb(self.media.as_deref()?, self.workspace.as_ref()?.active_tab)
    }
    pub(crate) fn state(&self) -> Option<&TreeState> { self.state.as_deref() }

    pub(crate) fn menu_active(&self, editor: &SceneEditorState) -> bool {
        let (Some(state), Some(documents), Some(media), Some(preview), Some(workspace)) = (
            self.state(), self.documents.as_deref(), self.media.as_deref(), self.preview.as_deref(), self.workspace.as_deref(),
        ) else { return false; };
        tree_input_allowed(editor, self.hosted.as_deref()) && current_source(state, documents, media, preview, workspace)
    }

    pub(crate) fn menu_branch(&self, (revision, raw): (u64, usize)) -> bool {
        self.state().is_some_and(|state| state.revision == revision && state.branch_edit.is_none()
            && state.result().and_then(|result| result.as_ref().ok()).is_some_and(|tree|
                if raw == usize::MAX { !tree.is_empty() } else { tree.has_children(raw) }))
    }

    pub(crate) fn menu_row(&self, (revision, raw): (u64, usize)) -> bool {
        self.state().is_some_and(|state| state.revision == revision && state.branch_edit.is_none()
            && state.result().and_then(|result| result.as_ref().ok()).is_some_and(|tree|
                raw == usize::MAX || tree.get(raw).is_some()))
    }
    pub(crate) fn revision(&self) -> u64 { self.state().map_or(0, |state| state.revision) }
    pub(crate) fn scroll_revision(&self) -> u64 { self.state().map_or(0, |state| state.scroll_revision) }
    pub(crate) fn collapsed(&self) -> bool { self.state().is_some_and(|state| state.root_collapsed) }

    pub(crate) fn multi_selection(&self) -> Option<Arc<Vec<usize>>> {
        let state = self.state()?;
        (state.pending_selection.is_none() && state.queued_toggles.is_empty() && state.selected_rows.len() > 1)
            .then(|| Arc::clone(&state.selected_rows))
    }

    /// 眼睛只控制普通 GLB 画布，绑骨、修权和接管预览的动画继续管理各自实体。
    pub(super) fn eye_source(&self) -> Option<u64> {
        let state = self.state()?;
        let sidebar = self.sidebar.as_ref()?;
        if matches!(sidebar.right, EditorRightSidebarTab::Weights | EditorRightSidebarTab::Rigging)
            || sidebar.right == EditorRightSidebarTab::Assets && self.animation.as_ref().is_some_and(|animation|
                animation_rows(state, animation, self.binding.as_deref()).is_some())
        {
            return None;
        }
        state.result()?.as_ref().ok()?;
        current_source(state, self.documents.as_deref()?, self.media.as_deref()?,
            self.preview.as_deref()?, self.workspace.as_deref()?).then_some(state.scroll_revision)
    }

    pub(crate) fn eye_node(&self, raw: usize) -> Option<(usize, usize)> {
        let tree = self.state()?.result()?.as_ref().ok()?;
        if !tree.is_scene_zero_row(raw) { return None; }
        let row = tree.get(raw)?;
        // 网格和挂载它的节点使用同一个真实渲染目标。
        let node = match row.kind {
            data::Kind::Mesh(_) => tree.parent(raw)?,
            _ => raw,
        };
        let row = tree.get(node)?;
        matches!(row.kind, data::Kind::Node | data::Kind::Joint).then_some((node, row.index))
    }

    pub(super) fn selection_eye_nodes<'a>(&'a self, rows: &'a [usize]) -> impl Iterator<Item = usize> + 'a {
        let tree = self.state().and_then(TreeState::result).and_then(|result| result.as_ref().ok());
        // 选集按原始行号升序，Scene0 是首段。未装入预览的其他场景无需遍历。
        rows.iter().copied()
            .take_while(move |&raw| tree.is_some_and(|tree| tree.is_scene_zero_row(raw)))
            .filter_map(|raw| self.eye_node(raw).map(|(_, node)| node))
    }

    pub(crate) fn eye_ancestors(&self, raw: usize) -> impl Iterator<Item = usize> + '_ {
        let tree = self.state().and_then(TreeState::result).and_then(|result| result.as_ref().ok());
        std::iter::successors(tree.map(|_| raw), move |&raw| tree?.parent(raw))
            .filter_map(move |raw| {
                let row = tree?.get(raw)?;
                matches!(row.kind, data::Kind::Node | data::Kind::Joint).then_some(row.index)
            })
    }
    pub(crate) fn root_selected(&self, editor: &SceneEditorState) -> bool {
        self.path().is_some_and(|path| editor.selected_asset.as_deref() == Some(path))
            && self.state().is_some_and(|state| state.selected_row.is_none())
    }
    pub(crate) fn len(&self) -> usize {
        self.state().and_then(TreeState::result).and_then(|result| result.as_ref().ok())
            .map_or(0, data::Tree::visible_len)
    }
    pub(crate) fn status(&self, locale: EditorLocale) -> Option<String> {
        match self.state().and_then(TreeState::result) {
            Some(Err(error)) => Some(format!("{} · {error}", localized(locale, "无法读取 GLB 结构", "GLB tree unavailable"))),
            Some(Ok(rows)) if rows.is_empty() => Some(localized(locale, "GLB 没有场景或节点", "GLB has no scenes or nodes").into()),
            Some(Ok(_)) => None,
            None => Some(localized(locale, "正在读取 GLB 结构…", "Reading GLB structure…").into()),
        }
    }
    pub(crate) fn row(&self, visible: usize) -> Option<VisibleRow> {
        let state = self.state()?;
        let tree = state.result()?.as_ref().ok()?;
        let raw = tree.visible_at(visible)?;
        let row = tree.get(raw)?;
        let weights_active = self.sidebar.as_ref().is_some_and(|sidebar| sidebar.right == EditorRightSidebarTab::Weights);
        let selected = weights_active && weight_pick(row).is_some_and(|pick|
            self.weights.as_ref().and_then(|weights| weights.selected_tree(state.last_central_glb))
                .is_some_and(|selection| selection.contains(&pick)));
        let animation = self.animation.as_ref().filter(|_| self.sidebar.as_ref()
            .is_some_and(|sidebar| sidebar.right == EditorRightSidebarTab::Assets));
        let animation_rows = animation.and_then(|animation| animation_rows(state, animation, self.binding.as_deref()));
        let active = animation.and_then(|animation| animation.current()).and_then(|session| session.selected_node);
        let selected = selected || animation_rows.as_ref().and_then(|rows| rows.node(row)).is_some_and(|node| Some(node) == active)
            || (!weights_active && state.selected_rows.binary_search(&raw).is_ok()
                && (animation_rows.is_none() || matches!(row.kind, data::Kind::Mesh(_))));
        Some(VisibleRow { raw, depth: row.depth, selected, icon: icon(row, tree.is_collapsed(raw)) })
    }
    pub(crate) fn label(&self, raw: usize, locale: EditorLocale) -> Option<(String, Color)> {
        let row = self.state()?.result()?.as_ref().ok()?.get(raw)?;
        Some(label(row, locale))
    }
    pub(crate) fn branch(&self, raw: Option<usize>, root: bool) -> Option<(bool, (u64, usize))> {
        let state = self.state()?;
        if root { return Some((state.root_collapsed, (state.revision, usize::MAX))); }
        let raw = raw?;
        let tree = state.result()?.as_ref().ok()?;
        tree.has_children(raw).then_some((tree.is_collapsed(raw), (state.revision, raw)))
    }
}

/// 公共树的点击仅在当前资产与模型代次一致时转交给 GLB 业务。
#[derive(SystemParam)]
pub(crate) struct TreeInput<'w> {
    state: Option<ResMut<'w, TreeState>>,
    media: Option<Res<'w, AssetPreviewWorkspace>>,
    workspace: Option<Res<'w, VegetationPresetEditorState>>,
    preview: Option<Res<'w, AssetPreviewState>>,
    documents: Option<Res<'w, DocumentState>>,
    hosted: Option<Res<'w, crate::workbench::WorkbenchModel>>,
}

fn tree_input_allowed(editor: &SceneEditorState, host: Option<&crate::workbench::WorkbenchModel>) -> bool {
    editor.open && !editor.close_requested && !editor.new_scene_dialog_open
        && editor.scene_switch_confirmation.is_none() && editor.pending_scene_transition.is_none()
        && host.is_none_or(|host| host.visible && !host.modal && !host.busy)
}

impl TreeInput<'_> {
    pub(crate) fn active(&self) -> bool {
        self.media.as_deref().zip(self.workspace.as_ref()).is_some_and(|(media, workspace)|
            central_glb(media, workspace.active_tab).is_some())
    }
    pub(crate) fn allowed(&self, editor: &SceneEditorState) -> bool {
        tree_input_allowed(editor, self.hosted.as_deref())
    }
    fn current(&self) -> bool {
        let Some((state, media, workspace, preview, documents)) = self.state.as_deref()
            .zip(self.media.as_deref()).zip(self.workspace.as_deref())
            .zip(self.preview.as_deref()).zip(self.documents.as_deref())
            .map(|((((state, media), workspace), preview), documents)| (state, media, workspace, preview, documents)) else { return false; };
        current_source(state, documents, media, preview, workspace)
    }
    pub(crate) fn select_root(&mut self, slot: &Slot, editor: &mut SceneEditorState, sidebar: &mut SceneEditorSidebarState) {
        let Some(path) = self.media.as_deref().zip(self.workspace.as_ref())
            .and_then(|(media, workspace)| central_glb(media, workspace.active_tab)) else { return; };
        let Some(state) = self.state.as_mut() else { return; };
        if state.last_central_glb != self.media.as_ref().and_then(|media| media.expanded.as_ref().map(|entry| entry.id)) { return; }
        if !slot.bound.is_some_and(|(revision, raw, _, _)| revision == state.revision && raw == usize::MAX) { return; }
        if editor.selected_asset.as_deref() != Some(path) { editor.selected_asset = Some(path.to_owned()); }
        state.clear_selection();
        sidebar.reveal_asset_properties();
    }
    pub(crate) fn select(&mut self, slot: &Slot, editor: &mut SceneEditorState, sidebar: &mut SceneEditorSidebarState,
        modifiers: crate::ui::gltf_browser::TreeModifiers) {
        if !self.current() { return; }
        let Some(state) = self.state.as_mut() else { return; };
        if let Some((revision, index, visible, _)) = slot.bound && revision == state.revision
            && state.result().and_then(|result| result.as_ref().ok()).and_then(|tree| tree.get(index)).is_some()
        {
            let modifiers = if sidebar.right == EditorRightSidebarTab::Weights {
                crate::ui::gltf_browser::TreeModifiers::default()
            } else { modifiers };
            state.select_rows(index, visible, modifiers);
            // 调权的树行同时选择骨骼、网格或蒙皮；其他页面应回到该 GLB 的资产属性。
            if sidebar.right != EditorRightSidebarTab::Weights && let Some(source) = state.selected.as_ref() {
                if editor.selected_asset.as_deref() != Some(source.path.as_str()) { editor.selected_asset = Some(source.path.clone()); }
                sidebar.reveal_asset_properties();
            }
        }
    }
    pub(crate) fn toggle(&mut self, branch: &Branch) {
        if !self.current() { return; }
        let Some(state) = self.state.as_mut() else { return; };
        let Some((revision, index)) = branch.bound else { return; };
        if revision != state.revision { return; }
        if index == usize::MAX { state.root_collapsed = !state.root_collapsed; }
        else if !state.result_mut().and_then(|result| result.as_mut().ok()).is_some_and(|tree| tree.toggle(index)) { return; }
        state.branch_edit = None;
        state.revision = state.revision.wrapping_add(1);
    }

    pub(crate) fn queue_branch_edit(&mut self, (revision, index): (u64, usize), expand: bool) {
        if !self.current() { return; }
        let Some(state) = self.state.as_mut().filter(|state| state.revision == revision) else { return; };
        let Some(tree) = state.result().and_then(|result| result.as_ref().ok()) else { return; };
        state.branch_edit = tree.start_branch_edit(index, expand);
    }

    pub(crate) fn advance_branch_edit(&mut self) {
        if !self.current() { return; }
        let Some(state) = self.state.as_mut().filter(|state| state.branch_edit.is_some()) else { return; };
        let Some(mut edit) = state.branch_edit.take() else { return; };
        let Some(tree) = state.result_mut().and_then(|result| result.as_mut().ok()) else { return; };
        let (done, changed) = edit.advance(tree);
        if changed || state.root_collapsed { state.revision = state.revision.wrapping_add(1); }
        state.root_collapsed = false;
        if !done { state.branch_edit = Some(edit); }
    }
}

#[cfg(feature = "validation")]
pub(crate) fn validation_header(world: &mut World) -> Option<(Entity, bool)> {
    let root = world.query_filtered::<Entity, With<crate::ui::gltf_browser::SceneTreeRootRow>>()
        .single(world).ok()?;
    let active = central_glb(world.get_resource::<AssetPreviewWorkspace>()?,
        world.get_resource::<VegetationPresetEditorState>()?.active_tab).is_some();
    Some((root, active))
}

#[cfg(feature = "validation")]
pub(crate) fn validation_root(world: &mut World) -> Option<Entity> {
    validation_header(world)?.1.then_some(())?;
    world.query_filtered::<Entity, With<crate::ui::gltf_browser::SceneTreeRootRow>>().single(world).ok()
}

/// 返回当前绑定到指定节点的真实树按钮，验收仍需通过普通鼠标输入选中它。
#[cfg(feature = "validation")]
pub(crate) fn validation_node_row(world: &mut World, node: usize) -> Option<Entity> {
    let (revision, raw) = {
        let state = world.get_resource::<TreeState>()?;
        let tree = state.result()?.as_ref().ok()?;
        let raw = (0..tree.visible_len()).filter_map(|offset| tree.visible_at(offset))
            .find(|&index| tree.get(index).is_some_and(|row|
                matches!(row.kind, data::Kind::Node | data::Kind::Joint) && row.index == node))?;
        (state.revision, raw)
    };
    world.query::<(Entity, &Slot, &Node)>().iter(world).find_map(|(entity, slot, layout)|
        (layout.display == Display::Flex && slot.bound.is_some_and(|(bound, row, _, _)|
            bound == revision && row == raw)).then_some(entity))
}

#[cfg(feature = "validation")]
pub(crate) fn validation_rows(world: &mut World) -> Option<(String, Vec<String>)> {
    if !world
        .get_resource::<SceneEditorSidebarState>()?
        .scene_tree_visible()
    {
        return None;
    }
    let state = world.get_resource::<TreeState>()?;
    state.result()?.as_ref().ok()?;
    let path = state.selected.as_ref()?.path.clone();
    let revision = state.revision;
    let root = world
        .query_filtered::<(&Node, &ComputedNode), With<crate::ui::gltf_browser::SceneTreePanel>>()
        .single(world)
        .ok()?;
    if root.0.display != Display::Flex || root.1.size().y <= 0.0 {
        return None;
    }
    let (view, view_transform) = world
        .query_filtered::<(&ComputedNode, &UiGlobalTransform), With<crate::ui::gltf_browser::SceneEditorGltfBrowserList>>()
        .single(world)
        .ok()?;
    let viewport_top = view_transform.translation.y - view.size().y * 0.5;
    let viewport_height = view.size().y;
    let inverse = view.inverse_scale_factor();
    let (list, list_transform) = world
        .query_filtered::<(&ComputedNode, &UiGlobalTransform), With<crate::ui::gltf_browser::SceneEditorGltfBrowserListContent>>()
        .single(world)
        .ok()?;
    // 结构行在工具组下方。用实际列表位置核对裁剪，不能把工具组的高度算成可见结构行。
    let list_top = list_transform.translation.y - list.size().y * 0.5;
    let top = (viewport_top - list_top) * inverse;
    let bottom = top + viewport_height * inverse;
    let mut rows: Vec<_> = world
        .query::<(&Slot, &Node, &Children)>()
        .iter(world)
        .filter_map(|(slot, node, children)| {
            let (binding, _, visible, _) = slot.bound?;
            let row_top = visible as f32 * crate::ui::list_layout::SCENE_OBJECT_ROW_PITCH;
            if !(binding == revision
                && node.display == Display::Flex
                && row_top < bottom
                && row_top + crate::ui::list_layout::SCENE_OBJECT_ROW_PITCH > top) { return None; }
            let caption = children.iter().find(|&child| world.get::<crate::ui::gltf_browser::GltfRowCaption>(child).is_some())?;
            let text = world.get::<Children>(caption)?.iter()
                .find_map(|child| world.get::<Text>(child))?;
            Some((visible, text.0.clone()))
        })
        .collect();
    rows.sort_unstable_by_key(|(index, _)| *index);
    (!rows.is_empty()).then(|| (path, rows.into_iter().map(|(_, label)| label).collect()))
}

#[cfg(test)]
mod focus_tests {
    use super::*;

    #[test]
    fn focus_target_rejects_stale_generation_and_maps_mesh_rows_to_their_node() {
        let source = Source { root: PathBuf::from("project"), path: "model.glb".into(), generation: 3 };
        let row = |kind, index, depth| data::Row { kind, index, name: default(), depth };
        let rows = data::Tree::new(vec![
            row(data::Kind::Scene, 0, 0), row(data::Kind::Node, 7, 1),
            row(data::Kind::Mesh(2), 4, 2), row(data::Kind::Skin(1), 0, 2),
        ], &AtomicBool::new(false)).unwrap();
        let mut state = TreeState {
            last_central_glb: Some(4), selected: Some(source.clone()), complete: Some((source, Ok(rows))),
            selected_row: Some(1), ..default()
        };
        let focus = |state: &TreeState, generation, tab| state.focus_target(Path::new("project"), "model.glb", generation, tab);
        assert_eq!(focus(&state, 3, 4), Some(FocusTarget::Node(7)));
        assert_eq!(focus(&state, 2, 4), None);
        assert_eq!(focus(&state, 3, 5), None);
        state.selected_row = Some(2);
        assert_eq!(focus(&state, 3, 4), Some(FocusTarget::Node(7)));
        state.selected_row = Some(3);
        assert_eq!(focus(&state, 3, 4), Some(FocusTarget::Node(7)));
        state.selected_row = Some(0);
        assert_eq!(focus(&state, 3, 4), Some(FocusTarget::Scene));
    }

    #[test]
    fn animation_only_nodes_can_be_selected_from_the_scene_tree() {
        let row = data::Row { kind: data::Kind::Node, index: 6, name: data::Name::new("RightArm".into()), depth: 2 };
        assert_eq!(AnimationBoneRows::Direct.node(&row), Some(6));
    }
}

#[cfg(test)]
mod selection_tests {
    use super::*;
    use crate::{
        authoring::EditorAuthoringSession,
        resources::EditorViewportSelectionState,
        ui::gltf_browser::{EditorGltfBrowserState, SceneTreeRootRow, handle_gltf_browser_input, scene_tree_root_row},
        viewport::{LayerCandidateState, SelectedPlacementViewportState},
    };
    use bevy::{asset::{AssetApp, AssetPlugin}, gizmos::GizmoAsset, scene::ScenePlugin, text::TextPlugin};
    use feathrise_editor_animation_model::{
        data::tests::test_document,
        media::{AssetPreviewModelSession, ExpandedAssetPreview},
        resources::{AnimationEditorState, Session},
    };

    #[derive(Resource, Default)]
    struct Picks(Vec<super::super::weights::TreePick>);

    fn collect_picks(mut reader: MessageReader<super::super::weights::TreePick>, mut picks: ResMut<Picks>) {
        picks.0.extend(reader.read().copied());
    }

    #[test]
    fn glb_eye_ignores_shared_nodes_in_unmounted_scenes() {
        let cancel = AtomicBool::new(false);
        let rows = data::decode(br#"{
            "scenes":[{"nodes":[0]},{"nodes":[0]}],
            "nodes":[{"mesh":0}], "meshes":[{"primitives":[{}]}]
        }"#, &cancel).unwrap();
        let tree = data::Tree::new(rows, &cancel).unwrap();
        let source = Source { root: PathBuf::from("project"), path: "model.glb".into(), generation: 1 };
        let mut world = World::new();
        world.insert_resource(TreeState { selected: Some(source.clone()), complete: Some((source, Ok(tree))), ..default() });
        let mut params = bevy::ecs::system::SystemState::<TreeView>::new(&mut world);
        let view = params.get(&world).unwrap();
        assert_eq!(view.eye_node(1), Some((1, 0)));
        assert_eq!(view.eye_node(2), Some((1, 0)));
        assert_eq!(view.eye_node(4), None);
        assert_eq!(view.eye_node(5), None);
        assert!(view.selection_eye_nodes(&[4, 5]).next().is_none());
        assert!(view.selection_eye_nodes(&[0, 2, 4, 5]).eq([0]));
    }

    #[test]
    fn glb_tree_keeps_full_names_and_ancestor_paths_for_details() {
        let long_name = format!("{}MixedSuffix", "长".repeat(200));
        let json = serde_json::json!({ "scenes": [{ "nodes": [0] }], "nodes": [
            { "name": long_name.as_str(), "children": [1] }, { "name": "目标" },
        ] });
        let cancel = AtomicBool::new(false);
        let rows = data::decode(&serde_json::to_vec(&json).unwrap(), &cancel).unwrap();
        let tree = data::Tree::new(rows, &cancel).unwrap();
        let source = Source { root: PathBuf::from("project"), path: "model.glb".into(), generation: 1 };
        let state = TreeState { selected: Some(source.clone()), complete: Some((source, Ok(tree))), ..default() };
        assert_eq!(state.full_name(1), Some(long_name.as_str()));
        assert_eq!(state.full_path(2).as_deref(), Some(long_name.as_str()));
        assert!(state.extended_search_name(1).unwrap().ends_with("mixedsuffix"));
        assert_eq!(state.search_label(1, EditorLocale::default()).unwrap(), "长".repeat(192));
    }

    #[test]
    fn glb_range_selects_visible_rows_and_keeps_queued_ctrl_toggles() {
        use crate::ui::gltf_browser::{MAX_GLTF_ENTRY_ROWS_PER_FRAME, MAX_GLTF_ENTRY_STRING_BYTES_PER_FRAME, TreeModifiers};

        let count = MAX_GLTF_ENTRY_STRING_BYTES_PER_FRAME / std::mem::size_of::<usize>() + 32;
        let rows = (0..count).map(|index| data::Row {
            kind: if index == 0 { data::Kind::Scene } else { data::Kind::Node },
            index, name: default(), depth: if index == 2 { 2 } else { usize::from(index != 0) },
        }).collect();
        let mut tree = data::Tree::new(rows, &AtomicBool::new(false)).unwrap();
        assert!(tree.toggle(1));
        let source = Source { root: PathBuf::from("project"), path: "model.glb".into(), generation: 1 };
        let mut state = TreeState { selected: Some(source.clone()), complete: Some((source, Ok(tree))), ..default() };
        state.select_rows(1, 1, TreeModifiers::default());
        state.select_rows(count - 2, count - 3, TreeModifiers { range: true, ..default() });
        assert_eq!(state.selected_rows.as_slice(), &[1]);
        for _ in 0..count.div_ceil(MAX_GLTF_ENTRY_ROWS_PER_FRAME) { state.advance_selection(); }
        assert_eq!(state.selected_rows.len(), count - 3);
        assert_eq!(state.selected_row, Some(count - 2));
        assert!(state.selected_rows.binary_search(&2).is_err(), "折叠的行不在连选范围内");

        let frozen = state.selected_rows.clone();
        let ctrl = TreeModifiers { toggle: true, ..default() };
        state.select_rows(1, 1, ctrl);
        state.select_rows(count - 1, count - 2, ctrl);
        state.select_rows(3, 2, ctrl);
        for _ in 0..6 { state.advance_selection(); }
        assert!(state.pending_selection.is_none() && state.queued_toggles.is_empty());
        assert_eq!(state.selected_rows.first(), Some(&4));
        assert_eq!(state.selected_rows.last(), Some(&(count - 1)));
        assert_eq!(frozen.first(), Some(&1), "右键菜单冻结的旧选集保持原样");
    }

    #[test]
    fn glb_tree_selection_restores_matching_properties_and_preserves_weight_and_animation_picks() {
        let path = "models/A.glb";
        let documents = DocumentState::default();
        let root = documents.asset_root().to_owned();
        let source = Source { root: root.clone(), path: path.into(), generation: 7 };
        let row = |kind, index, depth| data::Row { kind, index, name: default(), depth };
        let rows = data::Tree::new(vec![
            row(data::Kind::Scene, 0, 0), row(data::Kind::Node, 0, 1),
            row(data::Kind::Mesh(1), 0, 2), row(data::Kind::Skin(1), 0, 2),
            row(data::Kind::Joint, 1, 2),
        ], &AtomicBool::new(false)).unwrap();
        let tree = TreeState { last_central_glb: Some(4), selected: Some(source.clone()),
            complete: Some((source, Ok(rows))), revision: 5, ..default() };
        let media = AssetPreviewWorkspace { expanded: Some(ExpandedAssetPreview {
            id: 4, path: path.into(), return_tab: PresetWorkspaceTab::Scene,
            view: default(), image: default(), snapping: default(), framed: true, target: default(),
            audio_position: 0.0, restore_cursor: 0,
        }), ..default() };
        let preview = AssetPreviewState { selected_path: Some(path.into()),
            model: Some(AssetPreviewModelSession::new(7, Handle::default())), ..default() };
        let mut animation = AnimationEditorState::default();
        animation.active = Some(root.join(path));
        animation.visible = true;
        animation.sessions.insert(root.join(path), Session::new(test_document()));
        assert!(animation.select_current_clip() && animation.enter_animation_edit());
        animation.current_mut().unwrap().select_node(0);

        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default(), ScenePlugin, TextPlugin))
            .init_asset::<bevy::world_serialization::WorldAsset>()
            .init_asset::<Image>()
            .init_asset::<GizmoAsset>() // 正式选择框的资源也在无渲染测试中注册。
            .init_resource::<SceneEditorState>()
            .init_resource::<SceneEditorSidebarState>()
            .init_resource::<SceneEditorNumericScrubMouseGuard>()
            .init_resource::<VegetationPresetEditorState>()
            .init_resource::<EditorAuthoringSession>()
            .init_resource::<EditorGltfBrowserState>()
            .init_resource::<SelectedPlacementViewportState>()
            .init_resource::<EditorViewportSelectionState>()
            .init_resource::<LayerCandidateState>()
            .init_resource::<Picks>()
            .add_message::<super::super::weights::TreePick>()
            .insert_resource(documents).insert_resource(tree).insert_resource(media)
            .insert_resource(preview).insert_resource(animation)
            .configure_sets(Update, (SceneEditorSystemSet::Input, SceneEditorSystemSet::Tasks).chain())
            .add_systems(Update, handle_gltf_browser_input.in_set(SceneEditorSystemSet::Input))
            .add_systems(Update, collect_picks.after(weight_row_input).in_set(SceneEditorSystemSet::Input));
        install(&mut app); // 使用正式安装顺序，验证配置页选骨与公共树分派同帧衔接。
        app.world_mut().resource_mut::<SceneEditorState>().open = true;
        app.world_mut().resource_mut::<VegetationPresetEditorState>().active_tab = PresetWorkspaceTab::AssetPreview;
        app.world_mut().resource_mut::<SceneEditorSidebarState>().navigator = EditorNavigatorTab::SceneTree;
        // 用正式公共树的真实行组件，去掉仅用于文件根的标记，模拟行池换绑。
        let row = app.world_mut().spawn_scene(scene_tree_root_row()).unwrap().id();
        app.world_mut().entity_mut(row).remove::<SceneTreeRootRow>();
        let click = |app: &mut App, revision, raw| {
            app.world_mut().entity_mut(row).insert((
                Slot { bound: Some((revision, raw, raw, EditorLocale::default())) },
                EditorButtonClick::triggered(),
            ));
            app.update();
        };

        app.world_mut().resource_mut::<SceneEditorState>().selected_asset = Some("models/B.glb".into());
        app.world_mut().resource_mut::<SceneEditorSidebarState>().reveal_asset_properties();
        click(&mut app, 5, 1);
        assert_eq!(app.world().resource::<SceneEditorState>().selected_asset.as_deref(), Some(path));
        assert_eq!(app.world().resource::<TreeState>().selected_row, Some(1));

        app.world_mut().resource_mut::<SceneEditorSidebarState>().right = EditorRightSidebarTab::SceneConfig;
        click(&mut app, 5, 4);
        assert_eq!(app.world().resource::<SceneEditorSidebarState>().right, EditorRightSidebarTab::Assets);
        assert_eq!(app.world().resource::<AnimationEditorState>().current().unwrap().selected_node, Some(1));

        app.world_mut().resource_mut::<SceneEditorSidebarState>().right = EditorRightSidebarTab::Weights;
        for (raw, pick) in [(2, super::super::weights::TreePick::Mesh(0)),
            (3, super::super::weights::TreePick::Skin(0)), (4, super::super::weights::TreePick::Joint(1))] {
            click(&mut app, 5, raw);
            assert_eq!(app.world().resource::<SceneEditorSidebarState>().right, EditorRightSidebarTab::Weights);
            assert_eq!(app.world().resource::<Picks>().0.last(), Some(&pick));
        }

        app.world_mut().resource_mut::<SceneEditorState>().selected_asset = Some("models/B.glb".into());
        app.world_mut().resource_mut::<SceneEditorSidebarState>().right = EditorRightSidebarTab::SceneConfig;
        click(&mut app, 4, 1); // 换绑前的迟到行不得带回过期属性。
        assert_eq!(app.world().resource::<SceneEditorState>().selected_asset.as_deref(), Some("models/B.glb"));
        assert_eq!(app.world().resource::<SceneEditorSidebarState>().right, EditorRightSidebarTab::SceneConfig);
    }
}
