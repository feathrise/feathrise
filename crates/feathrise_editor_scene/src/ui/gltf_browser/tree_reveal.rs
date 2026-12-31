//! 场景树的跟随与查找共用一次性定位。先展开真实祖先，再让原行池和滚动区域采用同一个稳定目标。

use crate::ui::gltf_browser::mounted::MountedRow;
use super::{EditorGltfBrowserEntryKind, EditorGltfBrowserState, EditorGltfMeshSelection, SceneEditorGltfBrowserRow,
    SceneTreePanel, entries::request_visible_entries_rebuild, mounted::FileRow};
use crate::{SceneEditorSystemSet, authoring::{EditorAuthoringSession, scene_motion::SceneTreeClip}, components::SceneEditorLeftPanelScroll,
    resources::SceneEditorState, ui::{asset_preview::{gltf_tree::{Slot, TreeInput, TreeItemBinding, TreeState, TreeView}, weights::TreePick}, scene_context_menu::{SceneObjectKey, SceneObjectRow},
        list_layout::{physical_rect, scroll_item_into_view}, sidebars::SceneEditorSidebarState}, viewport::content_selection::{LayerCandidateState, LayerTarget}};
use bevy::prelude::*;
use feathrise_editor_ui::button_input::EditorButtonClick;
use feathrise_scene_content::SceneId;
use feathrise_editor_animation_model::request::{RevealGlbResource, SourceAnimationNode};
use std::path::{Path, PathBuf};
mod missing;

#[derive(Clone, Debug)]
pub(crate) enum TreeTarget {
    Placement { id: String, mesh: Option<EditorGltfMeshSelection> },
    Folder(String),
    Object(SceneObjectKey),
    MainAnimation { key: SceneObjectKey, index: usize },
    Mounted(FileRow),
    Asset { path: String, revision: u64, raw: usize },
}

impl TreeTarget {
    fn matches_row(&self, row: &crate::ui::scene_context_menu::SceneObjectTarget) -> bool {
        match (self, &row.key) {
            (Self::Placement { id, mesh }, SceneObjectKey::Placement { id: found, mesh: actual, .. }) =>
                id == found && matches_mesh(mesh.as_ref(), actual.as_ref()),
            (Self::Folder(name), SceneObjectKey::PlacementFolder { .. } | SceneObjectKey::Group { .. }) => name == &row.name,
            (Self::Object(key), actual) => matches_object(key, actual),
            (Self::MainAnimation { key, .. }, actual) => key == actual,
            _ => false,
        }
    }
}

pub(super) fn main_clip(clip: SceneTreeClip<'_>) -> (SceneObjectKey, &str) {
    match clip {
        SceneTreeClip::Editable { id, name, .. } => (SceneObjectKey::MainSceneAnimation(id.into()), name),
        SceneTreeClip::ReadOnly { source, name } => (SceneObjectKey::MainFileAnimation(source), name),
    }
}

fn matches_entry(target: &TreeTarget, kind: &EditorGltfBrowserEntryKind, browser: &EditorGltfBrowserState) -> bool {
    match (target, kind) {
        (TreeTarget::Folder(name), EditorGltfBrowserEntryKind::Group { name: actual, .. }) => name == actual,
        (TreeTarget::Placement { id, mesh: None }, EditorGltfBrowserEntryKind::Placement { placement_id, .. }) => id == placement_id,
        (TreeTarget::Placement { id, mesh: None }, EditorGltfBrowserEntryKind::FileContent(file)) => file.main_placement_id(browser) == Some(id),
        (TreeTarget::Mounted(wanted), EditorGltfBrowserEntryKind::FileContent(actual)) => wanted.same_row(actual),
        // 移入作者文件夹的内嵌节点由摆放行承担；其余后代仍是同一份主 GLB 的文件行。
        (TreeTarget::Mounted(wanted), EditorGltfBrowserEntryKind::Placement { placement_id, .. }) => wanted.main_placement_id(browser) == Some(placement_id),
        _ => false,
    }
}

pub(crate) fn matches_object(wanted: &SceneObjectKey, actual: &SceneObjectKey) -> bool {
    match (wanted, actual) {
        (SceneObjectKey::Terrain { id, .. }, SceneObjectKey::Terrain { id: found, .. }) => id == found,
        (SceneObjectKey::Subscene { id, .. }, SceneObjectKey::Subscene { id: found, .. }) => id == found,
        (SceneObjectKey::Boundary { id, .. }, SceneObjectKey::Boundary { id: found, .. }) => id == found,
        (SceneObjectKey::Water { id, kind, terrain, .. }, SceneObjectKey::Water { id: found, kind: found_kind, terrain: source, .. }) =>
            id == found && kind == found_kind && terrain == source,
        (SceneObjectKey::Vegetation { id, terrain, output, .. }, SceneObjectKey::Vegetation { id: found, terrain: source, output: derived, .. }) =>
            id == found && terrain == source && output == derived,
        // 同一地表层从保存定义换到作者画布时，下标和冷来源标记都不参与定位。
        (SceneObjectKey::Surface { id, terrain, .. }, SceneObjectKey::Surface { id: found, terrain: source, .. }) =>
            id == found && terrain == source,
        (SceneObjectKey::Domain { id, kind, .. }, SceneObjectKey::Domain { id: found, kind: found_kind, .. }) => id == found && kind == found_kind,
        _ => wanted == actual,
    }
}

fn matches_mesh(wanted: Option<&EditorGltfMeshSelection>, actual: Option<&EditorGltfMeshSelection>) -> bool {
    match (wanted, actual) {
        (Some(wanted), Some(actual)) => wanted.node_path == actual.node_path && wanted.mesh_name == actual.mesh_name
            && (wanted.node_index.is_none() || actual.node_index.is_none() || wanted.node_index == actual.node_index),
        (None, None) => true,
        _ => false,
    }
}

struct Pending {
    issue: Option<missing::Location>,
    scene: Option<SceneId>,
    target: TreeTarget,
    inspection: Option<RevealGlbResource>,
    viewport_ticket: Option<u64>,
    activate: bool,
    projection: u64,
    cursor: usize,
    inner: Option<usize>,
    ancestors: Option<Ancestor>,
}

enum Ancestor { Start, File(usize), Placement, Folder(String) }

/// 只传递工具意图，实际操作仍由属性面板和网格编辑的原输入系统执行。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SourceTool {
    RigOrWeights(Option<TreePick>),
    Morph(Option<usize>),
    Mesh,
}

struct SourceReveal {
    root: PathBuf,
    path: String,
    tab: u64,
    node: Option<SourceAnimationNode>,
    materials: bool,
    tool: Option<SourceTool>,
    issue: Option<missing::Location>,
}

#[derive(Resource, Default)]
pub(crate) struct TreeReveal {
    source: Option<SourceReveal>,
    resource: Option<RevealGlbResource>,
    pending: Option<Pending>,
    activation: Option<(Entity, Pending)>,
    search_click: Option<Entity>,
    pub(super) open_materials: bool,
    pub(in crate::ui) ready_tool: Option<(TreeItemBinding, SourceTool)>,
}

impl TreeReveal {
    pub(in crate::ui) fn open_source(&mut self, root: &Path, path: &str, tab: u64, node: Option<SourceAnimationNode>,
        materials: bool, tool: Option<SourceTool>) {
        self.cancel_source();
        self.pending = None;
        self.activation = None;
        self.source = Some(SourceReveal { root: root.into(), path: path.into(), tab, node, materials, tool, issue: None });
    }

    pub(in crate::ui) fn cancel_source(&mut self) {
        self.source = None;
        self.resource = None;
        self.ready_tool = None;
    }

    pub(in crate::ui) fn opening_tool(&self, tab: u64) -> bool {
        self.source.as_ref().is_some_and(|source| source.tab == tab && source.tool.is_some())
            || self.ready_tool.as_ref().is_some_and(|(file, _)| file.tab == tab)
    }

    // 原位工具直接选中目录行，不切换左栏，也不等待一条虚构的文件树点击。
    fn resolve_source(&mut self, view: &TreeView, browser: &EditorGltfBrowserState, editor: &mut SceneEditorState)
        -> Option<(usize, TreeItemBinding, SourceTool)> {
        let source = self.source.as_ref()?;
        if !view.owns_source_tab(&source.root, &source.path, source.tab) {
            self.source = None;
            return None;
        }
        if !view.menu_active(editor) { return None; }
        if view.state().is_some_and(TreeState::search_failed) {
            self.source = None;
            return None;
        }
        let index = view.ready_index(browser)?;
        let tool = if let Some(tool) = source.tool {
            let file = view.source_tool_ready()?;
            Some((file, tool))
        } else { None };
        let source = self.source.take().unwrap();
        let raw = if let Some(issue) = &source.issue {
            // 主 GLB 中的外部引用可以是空节点，不能要求缺失模型先产生网格实例。
            let Some(raw) = issue.file_row(index).filter(|&row| index.view_depth(row, view.compact()).is_some()) else {
                editor.status = "场景引用已改变或无法定位，请在问题面板查看来源并复查。".into();
                return None;
            };
            raw
        } else if let Some(node) = source.node {
            let Some(raw) = index.node_row(node.index).filter(|&raw| index.is_scene_zero_row(raw)
                && browser.mounted_file(&source.path).and_then(|file| file.node_binding(node.index))
                    .is_some_and(|mesh| mesh.node_path == node.path && mesh.mesh_index == node.mesh_index))
            else {
                editor.status = "源 GLB 中的网格或层级已变化，请重新选择节点".into();
                return None;
            };
            if let Some(SourceTool::Morph(primitive)) = source.tool {
                let Some(row) = index.morph_row(node.index, primitive) else {
                    editor.status = "请在完整树中选择一个三角形图元，再新建形态键".into();
                    return None;
                };
                row
            } else { raw }
        } else { usize::MAX };
        if let Some((file, tool)) = tool { return Some((raw, file, tool)); }
        self.find(None, TreeTarget::Asset { path: source.path, revision: view.revision(), raw });
        self.pending.as_mut()?.issue = source.issue;
        self.open_materials = source.materials;
        None
    }

    fn request(&mut self, scene: Option<SceneId>, target: TreeTarget, viewport_ticket: Option<u64>) {
        self.open_materials = false;
        self.cancel_source();
        self.pending = Some(Pending { scene, target, inspection: None, issue: None, viewport_ticket, activate: viewport_ticket.is_none(), projection: 0, cursor: 0, inner: None,
            ancestors: Some(Ancestor::Start) });
        self.activation = None; // 新的正式选择取代尚未送达的旧定位。
    }

    /// 视口已提交真实选区，此处只定位树行，不合成第二次点击。
    pub(in crate::ui) fn follow_asset(&mut self, path: &str, revision: u64, raw: usize) {
        self.request(None, TreeTarget::Asset { path: path.into(), revision, raw }, Some(revision));
    }

    pub(super) fn find(&mut self, scene: Option<SceneId>, target: TreeTarget) { self.request(scene, target, None); }

    pub(in crate::ui) fn find_object(&mut self, scene: SceneId, key: SceneObjectKey) {
        self.find(Some(scene), TreeTarget::Object(key));
    }

    /// 发起创建的对象已经取得选择，展开和滚动后无需再合成一次点击。
    pub(crate) fn scroll_to_object(&mut self, scene: SceneId, key: SceneObjectKey) {
        self.find_object(scene, key);
        if let Some(pending) = self.pending.as_mut() { pending.activate = false; }
    }

    pub(crate) fn cancel_object(&mut self, scene: &SceneId, key: &SceneObjectKey) {
        if self.object().is_some_and(|(active_scene, active_key)|
            active_scene == scene && matches_object(key, active_key))
        {
            self.pending = None;
        }
    }

    pub(super) fn search_click(&self) -> Option<Entity> { self.search_click }

    pub(crate) fn object(&self) -> Option<(&SceneId, &SceneObjectKey)> {
        let pending = self.pending.as_ref()?;
        if let TreeTarget::Object(key) = &pending.target { Some((pending.scene.as_ref()?, key)) } else { None }
    }

    pub(super) fn inner_index(&self) -> Option<usize> { self.pending.as_ref()?.inner }

    pub(super) fn scene_inner_index(&self, main_rows: usize) -> Option<usize> {
        let pending = self.pending.as_ref()?;
        pending.inner.map(|index| if matches!(pending.target, TreeTarget::MainAnimation { .. }) { index } else { index + main_rows })
    }
}

pub(super) fn install(app: &mut App) {
    missing::install(app);
    app.init_resource::<TreeReveal>()
        .add_observer(locate_resource)
        .add_systems(Update, activate_result.after(feathrise_editor_ui::EditorUiSystemSet::NumericInput)
            .before(SceneEditorSystemSet::Input))
        .add_systems(Update, prepare.after(crate::viewport::apply_layer_candidate)
            .after(crate::viewport::multi_select::advance_multi_selection)
            .after(super::refresh_gltf_browser_cache).in_set(SceneEditorSystemSet::Tasks))
        .add_systems(PostUpdate, finish.after(bevy::ui::UiSystems::PostLayout));
}

/// 体检和依赖页只指定引用来源。展开、滚动、选择及虚拟行复核继续走查找的同一条路径。
fn locate_resource(event: On<RevealGlbResource>, mut reveal: ResMut<TreeReveal>, mut sidebar: ResMut<SceneEditorSidebarState>) {
    reveal.cancel_source();
    reveal.pending = None;
    reveal.activation = None;
    reveal.resource = Some(event.event().clone());
    sidebar.navigator = crate::ui::sidebars::EditorNavigatorTab::SceneTree;
    if !matches!(event.owner.kind, "nodes" | "animations") { sidebar.scene_tree.compact = false; }
}

fn resource_current(request: &RevealGlbResource, view: &TreeView) -> bool {
    let (Some(media), Some(workspace), Some(state)) = (&view.media, &view.workspace, &view.animation) else { return false; };
    request.cancel.upgrade().is_some_and(|flag| !flag.load(std::sync::atomic::Ordering::Acquire))
        && view.selection.as_ref().is_some_and(|s| s.revision == request.revision)
        && view.preview.as_ref().is_some_and(|p| p.selected_tab == request.tab && p.external_preview.is_none())
        && media.animation_target(workspace.active_tab).map(|(id, _)| id) == request.target
        && state.model_generation.as_ref().filter(|(path, _)| state.active.as_ref() == Some(path)).map(|(_, id)| *id) == request.generation
        && state.active != state.failed && state.rig_preview.is_none()
        && state.current().is_some_and(|s| request.version.matches(s) && !s.source_changed && s.pose.is_none())
}

fn resource_target(request: &RevealGlbResource, view: &TreeView, browser: &EditorGltfBrowserState,
    editor: &SceneEditorState) -> Option<(Option<SceneId>, TreeTarget)> {
    let active = view.animation.as_ref()?.active.as_ref()?;
    if let Some(path) = view.path() {
        if !view.menu_active(editor) || view.documents.as_ref()?.asset_root().join(path) != *active { return None; }
        let raw = view.ready_index(browser)?.resource_row(request.owner)?;
        return Some((None, TreeTarget::Asset { path: path.into(), revision: view.revision(), raw }));
    }
    // 场景中同一 GLB 可出现多次。只沿当前动画实例的挂载关系定位，不回退到任意同源对象。
    let source = view.media.as_ref()?.scene_animation.as_ref()?;
    if editor.selected_scene_id.as_ref() != Some(&source.scene)
        || browser.placement_asset_paths.get(&source.instance) != Some(&source.path) { return None; }
    let file = browser.mounted_file(&source.path)?;
    let index = browser.ready_index(&source.path, Some(&view.animation.as_ref()?.current()?.document))?;
    if &file.path != active || !std::sync::Arc::ptr_eq(index, &file.index) { return None; }
    let raw = file.index.resource_row(request.owner)?;
    file.index.scene_row(raw, browser.compact_tree).ok()?;
    Some((Some(source.scene.clone()), TreeTarget::Mounted(FileRow::at(file, Some(source.instance.clone()), raw, browser))))
}

fn prepare(
    mut editor: ResMut<SceneEditorState>, session: Res<EditorAuthoringSession>,
    mut asset: ParamSet<(TreeView, Option<ResMut<TreeState>>, (TreeInput, ResMut<SceneEditorSidebarState>))>,
    candidates: Res<LayerCandidateState>, mut browser: ResMut<EditorGltfBrowserState>,
    mut reveal: ResMut<TreeReveal>, mut seen: Local<Option<u64>>,
) {
    let selection = candidates.viewport_tree_selection();
    let current = selection.map(|selection| selection.revision);
    reveal.ready_tool = None;
    let (tree_visible, follow_selection) = {
        let (_, sidebar) = asset.p2();
        (sidebar.scene_tree_visible(), sidebar.scene_tree.follow_selection)
    };
    if !editor.open || editor.scene_transition_in_progress || editor.close_requested || !tree_visible
    {
        reveal.pending = None;
        reveal.cancel_source();
        *seen = current;
        return;
    }
    let tool;
    let asset_scope = {
        let view = asset.p0();
        if reveal.pending.as_ref().and_then(|p| p.inspection.as_ref()).is_some_and(|r| !resource_current(r, &view)) {
            reveal.pending = None;
        }
        if let Some(request) = reveal.resource.take() && resource_current(&request, &view) {
            // 切换完整树后须等待原投影采用，旧 revision 不能选中新行。
            if view.path().is_some() && view.state().and_then(TreeState::result)
                .and_then(|rows| rows.as_ref().ok()).is_some_and(|tree| tree.compact() != view.compact()) {
                reveal.resource = Some(request);
                return;
            }
            let Some((scene, target)) = resource_target(&request, &view, &browser, &editor) else {
                editor.status = "当前目录没有可定位的行，请按报告中的编号和字段检查来源。".into();
                return;
            };
            reveal.find(scene, target);
            if let Some(pending) = reveal.pending.as_mut() { pending.inspection = Some(request); }
        }
        tool = reveal.resolve_source(&view, &browser, &mut editor);
        view.path().map(|path| {
            let available = reveal.pending.as_ref().is_some_and(|request| matches!(&request.target,
                TreeTarget::Asset { path: wanted, raw, .. } if wanted == path && (*raw == usize::MAX
                    || view.state().and_then(TreeState::search_index)
                        .and_then(|index| index.view_depth(*raw, view.compact())).is_some())));
            (available, view.revision())
        })
    };
    if let Some((raw, file, tool)) = tool {
        let (mut input, mut sidebar) = asset.p2();
        if raw == usize::MAX || input.select_row(file.revision, raw, 0, &mut editor, &mut sidebar, default()) {
            reveal.ready_tool = Some((file, tool));
        }
        *seen = current;
        return;
    }
    if let Some((available, live_revision)) = asset_scope {
        *seen = current;
        let Some(request) = reveal.pending.as_mut() else { return; };
        let TreeTarget::Asset { revision, raw, .. } = &mut request.target else { reveal.pending = None; return; };
        if !available || *revision != live_revision || request.viewport_ticket.is_some() && !follow_selection {
            reveal.pending = None; return;
        }
        if *raw == usize::MAX { request.inner = Some(0); }
        else if request.inner.is_none() && let Some(mut state) = asset.p1() {
            request.inner = state.reveal_raw(*revision, *raw);
            if request.inner.is_some() { *revision = revision.wrapping_add(1); }
            else { reveal.pending = None; }
        }
        return;
    }
    if editor.selected_scene_id.as_ref() != session.draft.as_ref().map(|draft| &draft.scene_id) {
        reveal.pending = None; *seen = current; return;
    }
    if reveal.pending.as_ref().and_then(|request| request.viewport_ticket).is_some_and(|ticket|
        !follow_selection || Some(ticket) != current)
    {
        reveal.pending = None;
    }
    if follow_selection && *seen != current
        && reveal.pending.as_ref().is_none_or(|request| request.viewport_ticket.is_some())
    {
        if let Some(selection) = selection.filter(|selection| Some(&selection.scene_id) == editor.selected_scene_id.as_ref()) {
            let target = match &selection.target {
                LayerTarget::Placement(id) => Some(TreeTarget::Placement { id: id.clone(),
                    mesh: browser.selection.as_ref().filter(|mesh| &mesh.placement_id == id && mesh.valid).cloned() }),
                _ => crate::ui::scene_layers::tree_key(selection).map(TreeTarget::Object),
            };
            if let Some(target) = target { reveal.request(Some(selection.scene_id.clone()), target, current); }
        }
    }
    *seen = current;

    let Some(request) = reveal.pending.as_mut() else { return; };
    let Some(scene) = request.scene.as_ref().filter(|scene| Some(*scene) == editor.selected_scene_id.as_ref())
        else { reveal.pending = None; return; };
    if let TreeTarget::Mounted(file) = &request.target
        && file.file.index.scene_row(file.raw, browser.compact_tree).is_err()
    {
        reveal.pending = None; // 当前场景树隐藏的旧查找结果不再展开祖先或进入行池。
        return;
    }
    if browser.collapsed_main_glb.as_ref() == Some(scene) { browser.collapsed_main_glb = None; }
    if matches!(request.target, TreeTarget::Object(_)) { return; }
    if let TreeTarget::MainAnimation { key, index } = &request.target {
        request.inner = session.draft.as_ref().and_then(|draft| draft.motion.tree_clip_at(*index))
            .filter(|clip| match (clip, key) {
                (SceneTreeClip::Editable { id, .. }, SceneObjectKey::MainSceneAnimation(wanted)) => *id == wanted,
                (SceneTreeClip::ReadOnly { source, .. }, SceneObjectKey::MainFileAnimation(wanted)) => source == wanted,
                _ => false,
            }).map(|_| *index);
        if request.inner.is_none() { reveal.pending = None; }
        return;
    }
    if !browser.document_selection_ready(scene) { return; }
    if let TreeTarget::Placement { id, mesh } = &request.target
        && let Some(file) = placement_file_row(&browser, id, mesh.as_ref()) {
        request.target = TreeTarget::Mounted(file);
        request.ancestors = Some(Ancestor::Start);
        request.cursor = 0;
        request.inner = None;
    }
    if let TreeTarget::Mounted(file) = &request.target && !file.current(&browser) {
        reveal.pending = None;
        return;
    }
    if open_ancestors(&mut browser, request) { request_visible_entries_rebuild(&mut browser); }
    if request.ancestors.is_some() { return; }
    if browser.entries_build.is_some() { return; }
    if request.projection != browser.published_entries_revision {
        request.projection = browser.published_entries_revision;
        request.cursor = 0;
        request.inner = None;
    }
    if request.inner.is_some() { return; }
    // 只在一次定位未完成时访问发布投影，远处目标沿用行树的操作预算，不依赖当前可见槽位。
    let end = (request.cursor + super::MAX_GLTF_ENTRY_OPERATIONS_PER_FRAME).min(browser.entries.len());
    for (offset, entry) in browser.entries[request.cursor..end].iter().enumerate() {
        if matches_entry(&request.target, &entry.kind, &browser) { request.inner = Some(request.cursor + offset); return; }
    }
    request.cursor = end;
    if end == browser.entries.len() {
        if let TreeTarget::Placement { id, mesh: mesh @ Some(_) } = &mut request.target {
            let loading = browser.placement_asset_paths.get(id).and_then(|path| browser.assets.get(path))
                .is_none_or(|asset| asset.phase == super::CachedGltfAssetPhase::Loading && asset.file.is_none());
            if loading && browser.expanded_placements.contains(id) { return; }
            // 资源已就绪但没有该网格行时，保留正式选中目标并滚到所属实例。
            *mesh = None;
            request.cursor = 0;
        } else { reveal.pending = None; }
    }
}

fn placement_file_row(browser: &EditorGltfBrowserState, id: &str, mesh: Option<&EditorGltfMeshSelection>) -> Option<FileRow> {
    let record = browser.signature.get(*browser.placement_record_indices.get(id)?)?;
    if record.is_embedded_in(browser.main_glb_path.as_deref()) {
        let main = browser.main_file.as_ref()?;
        return if let Some(raw) = main.raw_for_placement(id) {
            Some(FileRow::at(&main.file, None, raw, browser))
        } else {
            let builtin = browser.hierarchy().builtin_placement(id)?;
            FileRow::draft_builtin(main.draft_builtin(&builtin.asset_target), id, 0, browser)
        };
    }
    let mesh = mesh?;
    let file = browser.mounted_file(&record.asset_path)?;
    let binding = if let Some(node) = mesh.node_index { file.node_binding(node) }
        else { file.find_mesh(&mesh.node_path, &mesh.mesh_name) }?;
    if binding.node_path != mesh.node_path || binding.mesh_name != mesh.mesh_name { return None; }
    let node = binding.node_index?;
    let raw = file.index.viewport_node_row(node, browser.compact_tree)?;
    Some(FileRow::at(file, Some(id.to_owned()), raw, browser))
}

fn open_ancestors(browser: &mut EditorGltfBrowserState, request: &mut Pending) -> bool {
    let folders = browser.object_folders.upgrade();
    let mut changed = false;
    for _ in 0..super::MAX_GLTF_ENTRY_ROWS_PER_FRAME {
        let Some(next) = request.ancestors.take() else { break; };
        request.ancestors = match next {
            Ancestor::Start => Some(match &request.target {
                TreeTarget::Mounted(row) => row.file.index.parent(row.raw).map_or(Ancestor::Placement, Ancestor::File),
                _ => Ancestor::Placement,
            }),
            Ancestor::File(raw) => {
                let TreeTarget::Mounted(row) = &request.target else { break; };
                changed |= browser.set_file_branch(row, raw, false);
                Some(row.file.index.parent(raw).map_or(Ancestor::Placement, Ancestor::File))
            }
            Ancestor::Placement => {
                let placement = match &request.target {
                    TreeTarget::Placement { id, mesh } => Some((id.as_str(), mesh.is_some())),
                    TreeTarget::Mounted(row) => row.owner(browser).map(|id| (id, row.main_placement_id(browser).is_none())),
                    _ => None,
                };
                if let Some((id, expand)) = placement {
                    let id = id.to_owned();
                    let Some(record) = browser.placement_record_indices.get(&id).and_then(|i| browser.signature.get(*i)) else { break; };
                    let group = record.editor.group.clone();
                    if expand && browser.hierarchy().builtin_placement(&id).is_none() {
                        changed |= browser.set_placement_expanded(&id, true);
                    }
                    (!group.is_empty()).then_some(Ancestor::Folder(group))
                } else if let TreeTarget::Folder(name) = &request.target {
                    folders.as_ref().and_then(|folders| folders.parent(name)).map(|parent| Ancestor::Folder(parent.into()))
                } else { None }
            }
            Ancestor::Folder(name) => {
                changed |= browser.expanded_groups.insert(name.clone());
                folders.as_ref().and_then(|folders| folders.parent(&name)).map(|parent| Ancestor::Folder(parent.into()))
            }
        };
    }
    changed
}

fn finish(
    mut reveal: ResMut<TreeReveal>,
    browser: Res<EditorGltfBrowserState>,
    rows: Query<(Entity, Option<&SceneObjectRow>, Option<&Slot>, Option<&SceneEditorGltfBrowserRow>, &Node, &ComputedNode, &UiGlobalTransform), Or<(With<SceneObjectRow>, With<Slot>)>>,
    parents: Query<&ChildOf>,
    mut scrolls: Query<(&ComputedNode, &UiGlobalTransform, &mut ScrollPosition), With<SceneEditorLeftPanelScroll>>,
    panel: Query<Entity, With<SceneTreePanel>>,
) {
    let Some(request) = reveal.pending.as_ref() else { return; };
    if !matches!(request.target, TreeTarget::Object(_)) && request.inner.is_none() { return; }
    let Ok(panel) = panel.single() else { return; };
    let Some((entity, _, _, _, _, row, transform)) = rows.iter().find(|(entity, row, slot, binding, node, computed, _)|
        node.display != Display::None && computed.size().y > 0.0 && matches_binding(&request.target, request.scene.as_ref(), *row, *slot, *binding, &browser)
        && parents.iter_ancestors(*entity).any(|parent| parent == panel)) else { return; };
    if let Some(scroll) = parents.iter_ancestors(entity).find(|entity| scrolls.contains(*entity))
        && let Ok((viewport, viewport_transform, mut scroll)) = scrolls.get_mut(scroll)
    {
        if viewport.size().y <= 0.0 { return; }
        scroll_item_into_view(viewport, viewport_transform, physical_rect(row, transform), &mut scroll);
    }
    let request = reveal.pending.take().expect("已核对当前定位");
    if request.activate {
        reveal.activation = Some((entity, request));
    }
}

fn activate_result(mut reveal: ResMut<TreeReveal>, mut editor: ResMut<SceneEditorState>, sidebar: Res<SceneEditorSidebarState>,
    mut location: missing::Context,
    asset: TreeView, browser: Res<EditorGltfBrowserState>, mut rows: Query<(Option<&SceneObjectRow>, Option<&Slot>, Option<&SceneEditorGltfBrowserRow>, &mut EditorButtonClick), Or<(With<SceneObjectRow>, With<Slot>)>>) {
    reveal.search_click = None;
    if let Some(place) = reveal.activation.as_mut().and_then(|(_, request)| request.issue.as_mut()) {
        if !place.owns_file(&location, &asset, &browser) { reveal.activation = None; return; }
        match place.adoptable(&mut location, &mut editor) {
            None => return,
            Some(false) => { reveal.activation = None; return; }
            Some(true) => {}
        }
    }
    let Some((entity, Pending { scene, target, inspection, .. })) = reveal.activation.take() else { return; };
    if inspection.as_ref().is_some_and(|request| !resource_current(request, &asset)) { return; }
    let current = if let TreeTarget::Asset { path, revision, .. } = &target {
        asset.path() == Some(path.as_str()) && asset.revision() == *revision
    } else { asset.path().is_none() && editor.selected_scene_id.as_ref() == scene.as_ref() };
    if current && sidebar.scene_tree_visible() && let Ok((row, slot, binding, mut click)) = rows.get_mut(entity)
        && matches_binding(&target, scene.as_ref(), row, slot, binding, &browser)
    {
        // 查找沿用正文选择入口。只标记本帧的目标行，当前修饰键属于其他输入手势。
        reveal.search_click = Some(entity);
        *click = EditorButtonClick::triggered();
    }
}

fn matches_binding(target: &TreeTarget, scene: Option<&SceneId>, row: Option<&SceneObjectRow>, slot: Option<&Slot>,
    binding: Option<&SceneEditorGltfBrowserRow>, browser: &EditorGltfBrowserState) -> bool {
    if let TreeTarget::Asset { revision, raw, .. } = target {
        return slot.and_then(Slot::identity) == Some((*revision, *raw));
    }
    if let TreeTarget::Mounted(file) = target {
        return file.current(browser) && binding.and_then(|slot| slot.bound_entry(browser)).and_then(|i| browser.entries.get(i))
            .is_some_and(|entry| matches_entry(target, &entry.kind, browser));
    }
    row.and_then(|row| row.0.as_ref()).is_some_and(|row| Some(&row.scene_id) == scene && target.matches_row(row))
}

#[cfg(test)]
mod tests;
