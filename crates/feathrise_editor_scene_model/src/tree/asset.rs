//! GLB 当前标签和模型代次的完整树、可见窗口与多选身份，供树、视口和动画共用。

use super::{TreeItemBinding, content as data};
use crate::sidebars::{EditorRightSidebarTab, SceneEditorSidebarState};
use bevy::{ecs::system::SystemParam, prelude::*, tasks::Task};
use feathrise_editor_animation_model::{
    data::{AnimationDocument, ContentItem, ContentKind, ContentSpan},
    media::{AssetPreviewState, AssetPreviewWorkspace, central_glb},
    request::{GlbTreeRow, GlbTreeSelection},
    resources::{AnimationEditorState, BindingState as WeightBinding},
    types::SkeletonMapping,
};
use feathrise_editor_core::PresetWorkspaceState;
use feathrise_editor_documents_model::session::DocumentState;
use feathrise_editor_ui::localization::EditorLocale;
use std::{collections::VecDeque, path::{Path, PathBuf}, sync::{Arc, Weak, atomic::AtomicBool}};
use data::localized;

#[derive(Clone, Copy, Default)]
pub struct TreeModifiers {
    pub toggle: bool,
    pub range: bool,
}

impl TreeModifiers {
    pub fn read(keys: Option<&ButtonInput<KeyCode>>) -> Self {
        let Some(keys) = keys else { return Self::default(); };
        let range = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
        // 两种树来源统一以 Shift 连选为先。起点不可用时本次点击成为新的单选起点。
        Self { toggle: !range && keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]), range }
    }
}

/// 正序和反向 Shift 连选都包含两个端点，游标只在当前可见投影中推进。
pub fn visible_span(anchor: usize, endpoint: usize) -> std::ops::Range<usize> {
    anchor.min(endpoint)..anchor.max(endpoint) + 1
}

#[derive(Clone)]
pub struct Source {
    pub root: PathBuf,
    pub path: String,
    pub absolute: PathBuf,
    pub generation: u64,
    pub index: Option<Weak<data::Index>>,
}

impl Source {
    pub fn new(root: &Path, path: &str, generation: u64, index: Option<&Arc<data::Index>>) -> Self {
        Self { root: root.into(), path: path.into(), absolute: root.join(path), generation, index: index.map(Arc::downgrade) }
    }
    pub fn key(&self) -> (&Path, &str, u64) {
        (&self.root, &self.path, self.generation)
    }
}

impl PartialEq for Source {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key() && match (&self.index, &other.index) {
            (None, None) => true,
            (Some(a), Some(b)) => a.ptr_eq(b),
            _ => false,
        }
    }
}

pub type Rows = Result<data::Tree, String>;

pub struct Work {
    pub source: Source,
    pub cancel: Arc<AtomicBool>,
    pub task: Task<Rows>,
}

enum SelectionEdit {
    Range { start: usize },
    Remove { index: usize },
    Insert { index: usize },
}

pub struct PendingSelection {
    pub revision: u64,
    pub target: usize,
    edit: SelectionEdit,
    pub count: usize,
    pub rows: Vec<usize>,
}

/// 行号只属于这一版显示目录。后台只读完整选区和不可变索引，不访问折叠状态或活动标签。
type FrozenRows = (Arc<[ContentSpan]>, usize, bool);

fn project_rows(index: &data::Index, rows: &[usize], nodes_only: bool) -> FrozenRows {
    let mut items: Vec<_> = rows.iter().filter_map(|&raw| {
        if nodes_only {
            Some(ContentItem { kind: ContentKind::Node, id: index.owner_node(raw)? })
        } else {
            index.get(raw)?.content_item()
        }
    }).collect();
    let all_represented = items.len() == rows.len();
    items.sort_unstable();
    items.dedup();
    let mut spans = Vec::<ContentSpan>::new();
    for item in &items {
        if let Some(last) = spans.last_mut()
            && last.kind == item.kind && last.last.checked_add(1) == Some(item.id)
        {
            last.last = item.id;
        } else {
            spans.push(ContentSpan { kind: item.kind, first:item.id, last:item.id });
        }
    }
    (spans.into(), items.len(), all_represented)
}

#[derive(Resource, Default)]
pub struct TreeState {
    pub last_central_glb: Option<u64>,
    pub selected: Option<Source>,
    pub complete: Option<(Source, Rows)>,
    pub work: Option<Work>,
    pub revision: u64,
    pub scroll_revision: u64,
    pub selected_row: Option<usize>,
    pub selected_rows: Arc<Vec<usize>>,
    /// 与已就绪目录配套的草稿。投影启动时冻结，避免后台完成时才认领新草稿。
    pub selection_document: Option<Weak<AnimationDocument>>,
    pub selection_anchor: Option<usize>,
    pub pending_selection: Option<PendingSelection>,
    pub queued_toggles: VecDeque<usize>,
    pub content_request: Option<(u64, u64, bool)>,
    pub content_task: Option<(u64, u64, Arc<Vec<usize>>, Task<FrozenRows>)>,
    pub pose_pick: Option<u64>, // 仅左树主动点击触发姿势选中，后台工作完成后仍须核对同一次文件选区。
    pub root_collapsed: bool,
    pub branch_edit: Option<(data::BranchEdit, bool)>,
}

impl TreeState {
    /// 两个入口的查找、详情和行池读取同一个文件索引，折叠只改变可见序号。
    pub fn search_index(&self) -> Option<&data::Index> { self.result()?.as_ref().ok().map(|tree| &**tree) }
    pub fn search_failed(&self) -> bool { self.result().is_some_and(Result::is_err) }
    pub fn full_name(&self, raw: usize) -> Option<&str> { self.search_index()?.full_name(raw) }
    pub fn full_path(&self, raw: usize) -> Option<String> { self.search_index()?.full_path(raw) }

    pub fn reveal_raw(&mut self, revision: u64, raw: usize) -> Option<usize> {
        if self.revision != revision { return None; }
        let visible = self.result_mut()?.as_mut().ok()?.reveal(raw)?;
        self.branch_edit = None;
        self.root_collapsed = false;
        self.revision = self.revision.wrapping_add(1);
        // 视口跟随只展开祖先，框选和增减选已绑定原行。仅延续这次投影，
        // 目录换代、选区换代和行快照替换仍由 poll_rows 拒收；Shift 依赖可见序号。
        if let Some((requested, selection, true)) = &mut self.content_request
            && *requested == revision
        {
            *requested = self.revision;
            if let Some((tree, pick, _, _)) = &mut self.content_task
                && *tree == revision && *pick == *selection
            { *tree = self.revision; }
            if let Some(pending) = &mut self.pending_selection
                && pending.revision == revision && !matches!(pending.edit, SelectionEdit::Range { .. })
            { pending.revision = self.revision; }
        }
        Some(visible)
    }

    pub fn clear_selection(&mut self) {
        self.selected_row = None;
        self.selected_rows = Arc::default();
        self.selection_anchor = None;
        self.pending_selection = None;
        self.queued_toggles.clear();
    }

    pub fn select_rows(&mut self, raw: usize, visible: usize, modifiers: TreeModifiers) {
        self.discard_stale_selection();
        if modifiers.range
            && let Some(tree) = self.result().and_then(|result| result.as_ref().ok())
            && let Some(anchor) = self.selection_anchor.and_then(|anchor| tree.visible_position(anchor))
        {
            let span = visible_span(anchor, visible);
            let count = span.len();
            self.queued_toggles.clear();
            self.pending_selection = Some(PendingSelection {
                revision: self.revision, target: raw, edit: SelectionEdit::Range { start: span.start },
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

    pub fn discard_stale_selection(&mut self) {
        if self.pending_selection.as_ref().is_some_and(|work| work.revision != self.revision) {
            self.pending_selection = None;
            self.queued_toggles.clear();
        }
    }

    pub fn advance_selection(&mut self) {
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
            SelectionEdit::Range { .. } => super::MAX_GLTF_ENTRY_ROWS_PER_FRAME,
            // Ctrl 只复制紧凑的原行序号，不遍历层级，使用现有字节拷贝预算。
            _ => super::MAX_GLTF_ENTRY_STRING_BYTES_PER_FRAME / std::mem::size_of::<usize>(),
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

    /// Shift 与框选复用现有分帧行选择。未收齐时撤下旧选区，避免将最后点击的一行误作整组。
    pub fn project_rows(&mut self, pick: &mut GlbTreeSelection, nodes_only: bool) {
        pick.begin_visible_in(self.selection_document.clone());
        self.content_request = Some((self.revision, pick.revision, nodes_only));
        self.poll_rows(pick);
    }

    /// 文件全选还包括画布以外的资源。Shift 框选追加新命中，原区间和新目录行都留到同一个工作槽处理。
    pub fn append_viewport_rows(&self, pick: &mut GlbTreeSelection, rows: Vec<usize>) -> Option<usize> {
        // 未发布的选区没有完整基线，也不让后续大框选积压多份原始行。
        let doc = self.selection_document.as_ref()?.upgrade()?;
        if !pick.projection_matches(&doc) { return None; }
        let index = self.result()?.as_ref().ok()?.shared_index();
        let node = index.owner_node(*rows.last()?)?;
        let raw = index.node_row(node)?;
        pick.append_viewport_nodes(node, move || {
            let (spans, _, complete) = project_rows(&index, &rows, true);
            complete.then_some(spans)
        });
        Some(raw)
    }

    pub fn poll_rows(&mut self, pick: &mut GlbTreeSelection) {
        let mut ready = None;
        if let Some((tree_rev, revision, frozen, work)) = &mut self.content_task {
            let Some(rows) = bevy::tasks::futures::check_ready(work) else { return; };
            if *tree_rev == self.revision && *revision == pick.revision
                && (pick.explicit_all || Arc::ptr_eq(frozen, &self.selected_rows))
            {
                ready = Some(rows);
            }
            self.content_task = None;
        }
        if pick.explicit_all && pick.projecting {
            self.content_request = None;
            if self.selected.as_ref().map(|s| &s.absolute) != pick.path.as_ref() {
                pick.clear();
                return;
            }
            if let Some((spans, count, valid)) = ready {
                let pending_pose = self.pose_pick == Some(pick.revision);
                pick.finish_visible(spans, count, valid);
                if pending_pose { self.pose_pick = Some(pick.revision); }
            }
            if let Some(edit) = pick.file_edit() {
                self.content_task = Some((self.revision, pick.revision, self.selected_rows.clone(),
                    bevy::tasks::AsyncComputeTaskPool::get().spawn(async move { edit() })));
            }
            return;
        }
        let Some((tree_rev, revision, nodes_only)) = self.content_request else { return; };
        if !pick.projecting {
            self.content_request = None;
            return;
        }
        // 换代时主项属性会先刷新并递增修订。未完成的旧组连同视口行一起撤下，不能把主项当作整组。
        if pick.revision != revision || tree_rev != self.revision || self.selected.as_ref().map(|s| &s.absolute) != pick.path.as_ref() {
            self.content_request = None;
            self.clear_selection();
            pick.clear();
            return;
        }
        if self.pending_selection.is_some() || !self.queued_toggles.is_empty() { return; }
        let Some(Ok(tree)) = self.result() else { return; };
        let (spans, count, all_represented) = if let Some(rows) = ready { rows }
        else if self.selected_rows.len() <= super::MAX_GLTF_ENTRY_ROWS_PER_FRAME {
            project_rows(tree, &self.selected_rows, nodes_only)
        } else {
            let index = tree.shared_index();
            let rows = self.selected_rows.clone();
            self.content_task = Some((self.revision, revision, rows.clone(), bevy::tasks::AsyncComputeTaskPool::get().spawn(async move {
                project_rows(&index, &rows, nodes_only)
            })));
            return;
        };
        self.content_request = None;
        pick.finish_visible(spans, count, all_represented);
        if self.pose_pick == Some(revision) { self.pose_pick = Some(pick.revision); }
    }

    pub fn row_selected(&self, raw: usize, row: &data::Row, pick: &GlbTreeSelection, path: &Path) -> bool {
        // 全选/组合使用文件资源身份，跨种类的区域选区还覆盖未分配资源身份的真实树行。
        if let Some(item) = row.content_item() && pick.explicit_all { return pick.contains(path, item); }
        row.content_item().is_some_and(|item| pick.contains(path, item))
            || pick.properties.is_some() && self.selected_rows.binary_search(&raw).is_ok()
    }

    pub fn result(&self) -> Option<&Rows> {
        let (source, rows) = self.complete.as_ref()?;
        (Some(&*source) == self.selected.as_ref()).then_some(rows)
    }

    pub fn result_mut(&mut self) -> Option<&mut Rows> {
        let (source, rows) = self.complete.as_mut()?;
        (Some(&*source) == self.selected.as_ref()).then_some(rows)
    }

    /// 只接受当前标签、资产根和模型代对应的正式树选择，避免热更新后聚焦旧节点。
    pub fn focus_target(&self, root: &Path, path: &str, generation: u64, tab: u64) -> Option<FocusTarget> {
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
            _ => tree.owner_node(index).map(FocusTarget::Node),
        }
    }

    pub fn keeps_mesh_focus(&self, binding: &TreeItemBinding, node: usize) -> bool {
        // 行索引与其来源必须一起发布；完成前只能等待，不能判成取消选择。
        self.result().is_none()
            || self.focus_target(&binding.asset_root, &binding.path, binding.generation, binding.tab)
                == Some(FocusTarget::Node(node))
    }

    /// 重定向预览中场景树使用目标节点索引，动作姿态使用已发布映射中的源节点索引。
    pub fn mapped_focus_node(&self, mapping: &SkeletonMapping) -> Option<usize> {
        let row = self.result()?.as_ref().ok()?.get(self.selected_row?)?;
        AnimationBoneRows::Mapped(Some(mapping)).node(row)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusTarget { Scene, Node(usize) }

#[derive(Clone, Copy)]
pub enum MeshTarget {
    SceneNode(usize),
    Primitive(usize),
}

impl AssetTreeView<'_> {
    pub fn mounted_weights(&self) -> Option<(&str, &data::Index, [feathrise_editor_weights_model::TreePick; 4])> {
        let target = self.media.as_ref()?.scene_animation.as_ref()?;
        if !target.model_tool || self.sidebar.as_ref()?.right != EditorRightSidebarTab::Weights { return None; }
        Some((&target.instance, self.state()?.search_index()?, self.weights.as_ref()?.selected_tree(Some(target.id))?))
    }
}

pub fn weight_pick(tree: &data::Index, raw: usize) -> Option<feathrise_editor_weights_model::TreePick> {
    use feathrise_editor_weights_model::TreePick;
    if !tree.is_scene_zero_row(raw) { return None; }
    let row = tree.get(raw)?;
    match row.kind {
        data::Kind::Joint => Some(TreePick::Joint(row.index)),
        data::Kind::Mesh(_) => Some(TreePick::Mesh { node: tree.owner_node(raw)?, mesh: row.index, primitive: None }),
        data::Kind::Primitive { mesh } => Some(TreePick::Mesh { node: tree.owner_node(raw)?, mesh, primitive: Some(row.index) }),
        data::Kind::Skin(_) => Some(TreePick::Skin { node: tree.owner_node(raw)?, skin: row.index }),
        _ => None,
    }
}

pub fn current_source(
    state: &TreeState, documents: &DocumentState, media: &AssetPreviewWorkspace,
    preview: &AssetPreviewState, workspace: &PresetWorkspaceState,
) -> bool {
    let Some((tab, path)) = media.model_tool_target(workspace.active_tab) else { return false; };
    let Some(model) = preview.model.as_ref() else { return false; };
    state.last_central_glb == Some(tab)
        && preview.selected_path.as_deref() == Some(path)
        && state.selected.as_ref().map(Source::key) == Some((documents.asset_root(), path, model.generation))
}

/// 用已采用树的后台索引查找真实网格，绑定当前资源和虚拟树版本。
impl TreeState {
    pub fn viewport_revision(&self) -> Option<u64> {
        self.search_index()?;
        (self.pending_selection.is_none() && self.queued_toggles.is_empty()).then_some(self.revision)
    }

    pub fn viewport_rows(&self) -> &[usize] { &self.selected_rows }

    pub fn eye_ancestors(&self, raw: usize) -> impl Iterator<Item = usize> + '_ {
        let tree = self.search_index();
        std::iter::successors(tree.map(|_| raw), move |&raw| tree?.parent(raw))
            .filter_map(move |raw| {
                let row = tree?.get(raw)?;
                matches!(row.kind, data::Kind::Node | data::Kind::Joint).then_some(row.index)
            })
    }

    pub fn viewport_mesh_row(&self, target: MeshTarget) -> Option<usize> {
        let tree = self.result()?.as_ref().ok()?;
        let raw = match target {
            MeshTarget::SceneNode(node) => tree.viewport_node_row(node, tree.compact())?,
            MeshTarget::Primitive(mesh) => tree.mesh_row(mesh)?,
        };
        tree.view_target(raw, tree.compact())
    }
}

pub enum AnimationBoneRows<'a> {
    Direct,
    Mapped(Option<&'a SkeletonMapping>),
}

impl AnimationBoneRows<'_> {
    pub fn node(&self, row: &data::Row) -> Option<usize> {
        // 纯动作 GLB 没有 skin，动画骨骼在场景树中仍是普通 Node。
        if !matches!(row.kind, data::Kind::Node | data::Kind::Joint) {
            return None;
        }
        match self {
            Self::Direct => Some(row.index),
            Self::Mapped(mapping) => mapping.and_then(|m| m.retarget.as_ref())?
                .mapping.source_for_target(row.index),
        }
    }
}

pub fn animation_rows<'a>(
    state: &TreeState, animation: &AnimationEditorState,
    binding: Option<&'a WeightBinding>,
) -> Option<AnimationBoneRows<'a>> {
    let source = state.selected.as_ref()?;
    if !animation.visible() {
        return None;
    }
    if let Some(request) = animation.rig_preview.as_ref() {
        let host = &request.request;
        if host.host_path != source.path || host.host_generation != source.generation
            || host.asset_root != source.root || Some(host.host_tab) != state.last_central_glb
        {
            return None;
        }
        // 工程动作的骨骼索引与角色各自独立，只采用已发布绑定的对应关系。
        let mapping = binding.filter(|binding| binding.active && binding.ready()
            && binding.identity.as_ref().is_some_and(|identity| identity.retarget && identity.source == request.source
                && identity.revision == animation.source_revision() && identity.request == animation.model_binding_revision))
            .and_then(|binding| binding.mapping.as_ref());
        Some(AnimationBoneRows::Mapped(mapping))
    } else {
        (animation.source()?.strip_prefix(&source.root).ok()? == Path::new(&source.path))
            .then_some(AnimationBoneRows::Direct)
    }
}

/// 骨骼属性和修权点击共用当前标签的树选区。权重始终使用角色节点号，动作源只用来核对选骨。
#[derive(SystemParam)]
pub struct PoseWeightSelection<'w> {
    tree: Option<Res<'w, TreeState>>,
    pick: Option<ResMut<'w, GlbTreeSelection>>,
    documents: Option<Res<'w, DocumentState>>,
    media: Option<Res<'w, AssetPreviewWorkspace>>,
    preview: Option<Res<'w, AssetPreviewState>>,
    workspace: Option<Res<'w, PresetWorkspaceState>>,
    binding: Option<Res<'w, WeightBinding>>,
}

impl PoseWeightSelection<'_> {
    pub fn binding(&self) -> Option<&WeightBinding> { self.binding.as_deref() }

    pub fn restore(&mut self, animation: &AnimationEditorState) {
        if let Some(pick) = self.pick.as_deref_mut() { pick.inspect_animation_node(animation); }
    }

    pub fn joint(&self, animation: &AnimationEditorState) -> Option<usize> {
        let tree = self.tree.as_deref()?;
        let pick = self.pick.as_deref()?;
        let source = tree.selected.as_ref()?;
        if !current_source(tree, self.documents.as_deref()?, self.media.as_deref()?, self.preview.as_deref()?, self.workspace.as_deref()?)
            || pick.path.as_deref() != Some(source.absolute.as_path()) || pick.properties.is_none()
        { return None; }
        let ContentItem { kind: feathrise_editor_animation_model::data::ContentKind::Node, id } = pick.single_item()? else { return None; };
        let rows = tree.result()?.as_ref().ok()?;
        let raw = rows.node_row(id)?;
        let row = rows.get(raw)?;
        if !matches!(row.kind, data::Kind::Joint) || !rows.is_scene_zero_row(raw) { return None; }
        let source_node = animation_rows(tree, animation, self.binding())?.node(row)?;
        (animation.current()?.selected_node == Some(source_node)).then_some(row.index)
    }
}

/// 公共场景树读取当前 GLB 的有界可见窗口，不复制节点数组。
#[derive(SystemParam)]
pub struct AssetTreeView<'w> {
    pub state: Option<Res<'w, TreeState>>,
    pub documents: Option<Res<'w, DocumentState>>,
    pub media: Option<Res<'w, AssetPreviewWorkspace>>,
    pub workspace: Option<Res<'w, PresetWorkspaceState>>,
    pub preview: Option<Res<'w, AssetPreviewState>>,
    pub animation: Option<Res<'w, AnimationEditorState>>,
    pub binding: Option<Res<'w, WeightBinding>>,
    pub hosted: Option<Res<'w, crate::workbench::WorkbenchModel>>,
    pub sidebar: Option<Res<'w, SceneEditorSidebarState>>,
    pub weights: Option<Res<'w, feathrise_editor_weights_model::WeightEditor>>,
    pub selection: Option<Res<'w, GlbTreeSelection>>,
}

pub struct VisibleRow {
    pub raw: usize,
    pub depth: usize,
    pub selected: bool,
    pub icon: &'static str,
    pub color: Color,
}

impl AssetTreeView<'_> {
    pub fn path(&self) -> Option<&str> {
        central_glb(self.media.as_deref()?, self.workspace.as_ref()?.active_tab)
    }

    /// 场景保留摆放树，工具仍使用同一模型目录的原始行和选区。
    pub fn model_path(&self) -> Option<&str> {
        self.media.as_ref()?.model_tool_target(self.workspace.as_ref()?.active_tab).map(|(_, path)| path)
    }
    pub fn state(&self) -> Option<&TreeState> { self.state.as_deref() }

    pub fn owns_source_tab(&self, root: &Path, path: &str, tab: u64) -> bool {
        self.documents.as_ref().is_some_and(|doc| doc.asset_root() == root)
            && self.media.as_ref().zip(self.workspace.as_ref()).is_some_and(|(media, workspace)|
                media.model_tool_target(workspace.active_tab) == Some((tab, path)))
    }

    /// 只向已在当前 3D 画布实例化的对象提供聚焦。动画和仅存在于文件里的资源各走原入口。
    pub fn menu_focus(&self, (revision, raw): (u64, usize)) -> bool {
        let Some(preview) = self.preview.as_deref() else { return false; };
        if self.animation.as_ref().is_some_and(|animation| animation.editable() && animation.preview_requested(preview)) {
            return false;
        }
        self.state().filter(|state| state.revision == revision).and_then(TreeState::search_index)
            .filter(|index| index.is_scene_zero_row(raw)).and_then(|index| index.owner_node(raw))
            .is_some_and(|node| preview.model.as_ref().is_some_and(|model| model.scene_nodes.contains_key(&node)))
    }

    pub fn menu_branch(&self, (revision, raw): (u64, usize)) -> bool {
        self.menu_row((revision, raw)) && self.branch((revision, raw)).is_some()
            && (raw != usize::MAX || self.state().and_then(|state| state.result()?.as_ref().ok()).is_some_and(|tree| tree.visible_len() > 0))
    }

    pub fn menu_row(&self, (revision, raw): (u64, usize)) -> bool {
        self.state().is_some_and(|state| state.revision == revision && state.branch_edit.is_none()
            && state.result().and_then(|result| result.as_ref().ok()).is_some_and(|tree|
                raw == usize::MAX || tree.tree_depth(raw).is_some()))
    }

    fn displayed(&self) -> Option<(&Source, &Rows)> {
        let (source, rows) = self.state()?.complete.as_ref()?;
        (self.path() == Some(source.path.as_str()) && self.documents.as_ref()?.asset_root() == source.root)
            .then_some((source, rows))
    }
    pub fn revision(&self) -> u64 { self.state().map_or(0, |state| state.revision) }
    pub fn compact(&self) -> bool { self.sidebar.as_ref().is_some_and(|sidebar| sidebar.scene_tree.compact) }
    pub fn scroll_revision(&self) -> u64 { self.state().map_or(0, |state| state.scroll_revision) }
    pub fn collapsed(&self) -> bool { self.state().is_some_and(|state| state.root_collapsed) }

    pub fn multi_selection(&self) -> Option<Arc<Vec<usize>>> {
        let state = self.state()?;
        // 显式全选还包含折叠分支里的内容，不能仅按当前可见行数判定。
        (state.pending_selection.is_none() && state.queued_toggles.is_empty()
            && (state.selected_rows.len() > 1 || self.selection.as_deref().is_some_and(|pick| pick.explicit_all)))
            .then(|| Arc::clone(&state.selected_rows))
    }

    /// 眼睛只控制普通 GLB 画布，绑骨、修权和接管预览的动画继续管理各自实体。
    pub fn eye_source(&self) -> Option<u64> {
        let state = self.state()?;
        let sidebar = self.sidebar.as_ref()?;
        let preview = self.preview.as_deref()?;
        // 是否由动画接管取决于当前模型的预览状态，切换属性与网格页不改变显隐权。
        if matches!(sidebar.right, EditorRightSidebarTab::Weights | EditorRightSidebarTab::Rigging)
            || self.animation.as_ref().is_some_and(|animation| animation.preview_requested(preview)
                && animation_rows(state, animation, self.binding.as_deref()).is_some())
        {
            return None;
        }
        state.result()?.as_ref().ok()?;
        current_source(state, self.documents.as_deref()?, self.media.as_deref()?,
            preview, self.workspace.as_deref()?).then_some(state.scroll_revision)
    }

    pub fn eye_node(&self, raw: usize) -> Option<(usize, usize)> {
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

    /// 变化通知携带真实节点索引；使用现有索引直接找到对应的 Scene0 行。
    pub fn eye_row(&self, node: usize) -> Option<usize> {
        let tree = self.state()?.result()?.as_ref().ok()?;
        let raw = tree.node_row(node)?;
        tree.is_scene_zero_row(raw).then_some(raw)
    }

    pub fn selection_eye_nodes<'a>(&'a self, rows: &'a [usize]) -> impl Iterator<Item = usize> + 'a {
        let tree = self.state().and_then(TreeState::result).and_then(|result| result.as_ref().ok());
        // 动画排在场景之前。只遍历已排序选集中落在 Scene0 的一段，其他场景即使引用同一节点也无眼睛。
        let scene = tree.map_or(0..0, |tree| tree.scene_zero());
        let start = rows.partition_point(|&raw| raw < scene.start);
        let end = rows.partition_point(|&raw| raw < scene.end);
        rows[start..end].iter().filter_map(|&raw| self.eye_node(raw).map(|(_, node)| node))
    }

    pub fn len(&self) -> usize {
        self.displayed().and_then(|(_, result)| result.as_ref().ok()).map_or(0, data::Tree::visible_len)
    }
    pub fn status(&self, locale: EditorLocale) -> Option<String> {
        match self.displayed().map(|(_, result)| result) {
            Some(Err(error)) => Some(format!("{} · {error}", localized(locale, "无法读取 GLB 结构", "GLB tree unavailable"))),
            Some(Ok(rows)) if rows.visible_len() == 0 => Some(localized(locale, "GLB 没有可显示的内容", "The GLB contains no items").into()),
            Some(Ok(_)) => None,
            None => Some(localized(locale, "正在读取 GLB 结构…", "Reading GLB structure…").into()),
        }
    }
    pub fn row(&self, visible: usize) -> Option<VisibleRow> {
        let state = self.state()?;
        let (source, rows) = self.displayed()?;
        let tree = rows.as_ref().ok()?;
        let raw = tree.visible_at(visible)?;
        let row = tree.get(raw)?;
        let weights_active = self.sidebar.as_ref().is_some_and(|sidebar| sidebar.right == EditorRightSidebarTab::Weights);
        let selected = if weights_active {
            weight_pick(tree, raw).is_some_and(|pick| self.weights.as_ref()
                .and_then(|weights| weights.selected_tree(state.last_central_glb))
                .is_some_and(|selection| selection.contains(&pick)))
        } else if let Some(selection) = self.selection.as_ref().filter(|s| s.path.as_ref() == Some(&source.absolute)) {
            state.row_selected(raw, row, selection, &source.absolute)
                || tree.compact() && selection.properties.is_some() && state.selected_row.is_some_and(|selected|
                    selected != raw && tree.view_target(selected, true) == Some(raw))
        } else { false }; // 动画会话的默认操作节点不构成树选择，显式选骨才通过 GlbTreeSelection 高亮。
        let icon = tree.row_icon(row, tree.has_children(raw) && !tree.is_collapsed(raw));
        Some(VisibleRow { raw, depth: tree.tree_depth(raw)?, selected, icon, color: row.kind.color() })
    }
    pub fn label(&self, raw: usize, locale: EditorLocale) -> Option<(String, Color)> {
        let row = self.displayed()?.1.as_ref().ok()?.get(raw)?;
        Some(row.label(locale))
    }
    pub fn content_row(&self, raw: usize) -> Option<GlbTreeRow> {
        let state = self.state()?;
        let item = state.result()?.as_ref().ok()?.get(raw)?.content_item()?;
        Some(GlbTreeRow { path: state.selected.as_ref()?.absolute.clone(), item })
    }
    pub fn content_selected(&self, path: &Path, item: ContentItem) -> Option<bool> {
        self.selection.as_ref().filter(|selection| selection.path.as_deref() == Some(path))
            .map(|selection| selection.contains(path, item))
    }
    pub fn branch(&self, (revision, raw): (u64, usize)) -> Option<bool> {
        let state = self.state().filter(|state| state.revision == revision)?;
        if raw == usize::MAX { return Some(state.root_collapsed); }
        let tree = self.displayed()?.1.as_ref().ok()?;
        tree.has_children(raw).then(|| tree.is_collapsed(raw))
    }
}

/// 场景只租借本帧已加载的目录，插件只在真正发起构建时取得强引用。
/// 在任务阶段同步完成代次核对，后续选择和属性系统可以直接读取本帧采用的结果。
pub struct AssetTreeFrame<'a> {
    pub state: &'a mut TreeState,
    pub selection: Option<&'a mut GlbTreeSelection>,
    pub wanted: Option<(&'a Path, &'a str, u64)>,
    pub loaded: Option<Result<&'a Arc<data::Index>, &'a str>>,
    pub same_display: bool,
    pub compact: bool,
}

#[derive(Resource)]
pub struct ProjectAssetTree(pub fn(AssetTreeFrame<'_>, &mut Commands));

#[test]
fn mixed_rows_cannot_follow_a_replaced_clip_before_or_after_directory_refresh() {
    let cancel = AtomicBool::new(false);
    let mut doc = feathrise_editor_animation_model::data::tests::test_document();
    doc.clips.reverse();
    let doc = Arc::new(doc);
    let path = doc.source_path();
    let directory = |doc: &AnimationDocument| {
        Arc::new(data::from_json(doc.source_structure().json(), Some(doc), &cancel).unwrap())
    };
    let index = directory(&doc);
    let source = Source::new(Path::new(""), path.to_str().unwrap(), 1, Some(&index));
    let raw = index.node_row(0).unwrap();
    let node = ContentItem { kind: ContentKind::Node, id: 0 };
    let clip = ContentItem { kind: ContentKind::Animation, id: 1 };
    let mut state = TreeState {
        selected: Some(source.clone()), complete: Some((source, Ok(data::Tree::new(index.clone(), &cancel).unwrap()))),
        selected_row: Some(raw), selected_rows: Arc::new(vec![0, raw]), selection_document: Some(Arc::downgrade(&doc)),
        ..default()
    };
    let mut pick = GlbTreeSelection::default();
    pick.select(path.to_owned(), Some(node), false, false, false);
    state.project_rows(&mut pick, false);
    let frozen = pick.frozen_spans_in(path, &doc);
    assert!(Arc::ptr_eq(&frozen, &pick.frozen_spans_in(path, &doc)));
    assert_eq!(doc.resolve_content(&doc.tree_rows_checked(&frozen, || false).unwrap()).unwrap(), [clip, node]);

    // 草稿先换代。原草稿仍存活、路径与条目数未变，此时目录还没发布，选区修订也未动。
    let mut next = (*doc).clone();
    next.clips[0].name = "替换动作".into();
    let next = Arc::new(next);
    assert!(!pick.projection_matches(&next));
    assert!(pick.frozen_spans_in(path, &next).is_empty());
    // 新目录只能证明主节点。单选可沿用，不能把先前另选的动作连同主节点交给新草稿。
    let refreshed = directory(&next);
    let retained = refreshed.reloaded_row(&index, state.selected_row, pick.item);
    assert_eq!(retained, Some(raw));
    assert!(pick.retain_verified_primary(Some(Arc::downgrade(&next))));
    refreshed.refresh_properties(retained, &mut pick);
    assert!(pick.properties.is_some() && !pick.contains(path, clip));
    assert!(pick.frozen_spans_in(path, &doc).is_empty());
    assert_eq!(next.resolve_content(&pick.document_spans(path, &next)).unwrap(), [node]);
    pick.all_in_document(&next, ContentKind::Node);
    assert!(pick.explicit_all && pick.only_kind(ContentKind::Node));
    assert_eq!(next.resolve_content(&pick.document_spans(path, &next)).unwrap().len(), 2);
}

#[test]
fn reloaded_all_restores_only_the_verified_row_and_accepts_new_ctrl_edits() {
    let cancel = AtomicBool::new(false);
    let original = Arc::new(feathrise_editor_animation_model::data::tests::test_document());
    let next = Arc::new((*original).clone());
    let path = next.source_path();
    let index = Arc::new(data::from_json(next.source_structure().json(), Some(&next), &cancel).unwrap());
    let node = ContentItem { kind: ContentKind::Node, id: 0 };
    let other = ContentItem { id: 1, ..node };
    let raw = index.node_row(0).unwrap();
    let second = index.node_row(1).unwrap();
    let mut pick = GlbTreeSelection::default();
    pick.select(path.to_owned(), Some(node), false, false, false);
    pick.all_in_document(&original, ContentKind::Node);
    drop(original);
    assert!(pick.contains(path, other) && pick.frozen_spans_in(path, &next).is_empty());

    let source = Source::new(Path::new(""), path.to_str().unwrap(), 2, Some(&index));
    let mut state = TreeState {
        selected: Some(source.clone()), complete: Some((source, Ok(data::Tree::new(index.clone(), &cancel).unwrap()))),
        selection_document: Some(Arc::downgrade(&next)), ..default()
    };
    assert!(pick.retain_verified_primary(state.selection_document.clone()));
    index.refresh_properties(Some(raw), &mut pick);
    state.select_rows(raw, 0, default());
    assert!(!pick.explicit_all && pick.single_item() == Some(node));
    assert!(!state.row_selected(second, index.get(second).unwrap(), &pick, path));
    for expected in [vec![node, other], vec![node]] {
        state.select_rows(second, 0, TreeModifiers { toggle: true, range: false });
        pick.select(path.to_owned(), Some(other), true, false, false);
        state.project_rows(&mut pick, false);
        assert_eq!(next.resolve_content(&pick.document_spans(path, &next)).unwrap(), expected);
    }
    // 末次点击是减选。即使 reloaded_row 能按旧编号找到该项，也不可再选中。
    assert!(!pick.retain_verified_primary(state.selection_document.clone()));
    assert!(pick.path.is_none());
}

#[test]
fn directory_change_withdraws_queued_file_edits_before_a_late_result() {
    bevy::tasks::AsyncComputeTaskPool::get_or_init(bevy::tasks::TaskPool::new);
    let doc = Arc::new(feathrise_editor_animation_model::data::tests::test_document());
    let next = Arc::new((*doc).clone());
    let path = doc.source_path();
    let node = ContentItem { kind: ContentKind::Node, id: 0 };
    let mut pick = GlbTreeSelection::default();
    pick.select(path.to_owned(), Some(node), false, false, false);
    pick.all_in_document(&doc, ContentKind::Node);
    pick.all_in_document(&doc, ContentKind::Animation);
    pick.select(path.to_owned(), Some(node), true, false, false);
    let mut state = TreeState {
        selected: Some(Source::new(Path::new(""), path.to_str().unwrap(), 1, None)), ..default()
    };
    state.poll_rows(&mut pick);
    assert!(pick.projecting && state.content_task.is_some());
    pick.select(path.to_owned(), Some(node), true, false, false);
    assert!(!pick.retain_verified_primary(Some(Arc::downgrade(&next))));
    assert!(!pick.projecting && !pick.explicit_all && pick.file_edit().is_none());
    state.revision += 1;
    pick.select(path.to_owned(), Some(node), false, false, true);
    assert!(pick.retain_verified_primary(Some(Arc::downgrade(&next))));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while state.content_task.is_some() {
        state.poll_rows(&mut pick);
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert!(pick.open && pick.single_item() == Some(node));
    assert_eq!(next.resolve_content(&pick.document_spans(path, &next)).unwrap(), [node]);
}

#[test]
fn viewport_projection_survives_reveal_but_rejects_a_replaced_directory() {
    bevy::tasks::AsyncComputeTaskPool::get_or_init(bevy::tasks::TaskPool::new);
    let count = super::MAX_GLTF_ENTRY_ROWS_PER_FRAME + 1;
    let cancel = AtomicBool::new(false);
    let directory = |generation| {
        let json = serde_json::json!({
            "scenes": [{"nodes": (0..count).collect::<Vec<_>>()}], "nodes": vec![serde_json::json!({}); count],
        });
        let index = Arc::new(data::from_json(&json, None, &cancel).unwrap());
        let source = Source::new(Path::new("project"), "model.glb", generation, Some(&index));
        (source, data::Tree::new(index, &cancel).unwrap())
    };
    for (replace, refresh) in [(false, false), (true, false), (true, true)] {
        let (source, tree) = directory(1);
        let mut pick = GlbTreeSelection::default();
        let item = ContentItem { kind: ContentKind::Node, id: count - 1 };
        pick.select(source.absolute.clone(), Some(item), false, false, false);
        pick.properties = tree.properties(count);
        let mut state = TreeState {
            selected: Some(source.clone()), complete: Some((source, Ok(tree))),
            selected_row: Some(count), selected_rows: Arc::new((1..=count).collect()), ..default()
        };
        state.project_rows(&mut pick, true);
        assert!(pick.projecting && state.content_task.is_some());
        // 先跟随最后选中的可见节点，再取回后台投影。任务即便已计算完，也尚未采用。
        assert!(state.reveal_raw(state.revision, count).is_some());
        if replace {
            let (next, tree) = directory(2);
            if refresh {
                // 与 scene_tree::asset::project 顺序一致，先在新目录复核主项并刷新属性，再换代和轮询。
                let retained = tree.reloaded_row(state.search_index().unwrap(), state.selected_row, pick.item);
                assert_eq!(retained, Some(count));
                assert!(!pick.retain_verified_primary(None));
                assert!(pick.properties.is_none() && !pick.projecting);
                state.content_request = None;
            }
            state.selected = Some(next.clone());
            state.complete = Some((next, Ok(tree)));
            state.revision += 1;
            if refresh { state.clear_selection(); }
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while state.content_task.is_some() {
            state.poll_rows(&mut pick);
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert!(!pick.projecting);
        assert!(state.content_request.is_none());
        if replace { assert!(state.viewport_rows().is_empty() && pick.item.is_none()); }
        assert_eq!(pick.visible_count(), (!replace).then_some(count));
        assert_eq!(pick.only_kind(ContentKind::Node), !replace);
    }
}
