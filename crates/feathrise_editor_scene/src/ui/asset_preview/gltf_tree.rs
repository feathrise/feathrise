//! GLB 场景树的数据适配。行池、布局及树交互由公共场景树承载。

use super::{AssetPreviewState, AssetPreviewWorkspace, DocumentState};
use feathrise_editor_core::{PresetWorkspaceTab, PresetWorkspaceState};
use crate::{
    SceneEditorSystemSet,
    resources::{SceneEditorNumericScrubMouseGuard, SceneEditorState},
    ui::{
        sidebars::{EditorNavigatorTab, EditorRightSidebarTab, SceneEditorSidebarState},
    },
};
use bevy::{
    ecs::system::SystemParam,
    prelude::*,
};
use feathrise_editor_ui::EditorButtonClick;
#[cfg(test)]
use feathrise_editor_ui::localization::EditorLocale;
#[cfg(test)]
use feathrise_editor_animation_model::types::SkeletonMapping;
use feathrise_editor_animation_model::{
    data::ContentItem, request::{GlbTreeProperties, GlbTreeRow, GlbTreeSelection},
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
#[cfg(test)]
use std::sync::atomic::AtomicBool;

use crate::ui::gltf_browser::{TreeModifiers, content as data};

pub(crate) use feathrise_editor_scene_model::tree::{Slot, TreeItemBinding};

pub(crate) use feathrise_editor_scene_model::tree::asset::{
    FocusTarget, TreeState, current_source, weight_pick,
};
#[cfg(test)]
use feathrise_editor_scene_model::tree::asset::PoseWeightSelection;
use feathrise_editor_scene_model::tree::asset::{AnimationBoneRows, AssetTreeFrame, AssetTreeView, ProjectAssetTree, Source, animation_rows};

pub(super) fn install(app: &mut App) {
    app.init_resource::<TreeState>()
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
                .after(feathrise_editor_scene_model::preview::PreviewStage::Poll)
                .in_set(SceneEditorSystemSet::Tasks),
        )
        .add_systems(Update, inspect_picked_node.after(update).in_set(SceneEditorSystemSet::Tasks));
}

/// 两种 glTF 容器共享场景树和视口，二进制动画/蒙皮写入仍使用各自的格式校验。
pub(crate) use feathrise_editor_animation_model::media::central_glb;

/// 右栏文件选择独立于中央标签。只有作者正在查看该模型的属性时才显示它的工程动作。
pub(crate) fn owns_properties(
    media: &AssetPreviewWorkspace,
    tab: PresetWorkspaceTab,
    selected_asset: Option<&str>,
) -> bool {
    central_glb(media, tab).is_some_and(|path| selected_asset == Some(path))
}

impl TreeInput<'_> {
    pub(in crate::ui) fn weight_instance(&self, instance: Option<&str>) -> bool {
        self.media.as_ref().and_then(|media| media.scene_animation.as_ref())
            .is_some_and(|target| target.model_tool && Some(target.instance.as_str()) == instance)
    }
}

pub(super) fn weight_row_input(
    state: Res<TreeState>,
    sidebar: Res<SceneEditorSidebarState>,
    documents: Res<DocumentState>,
    media: Res<AssetPreviewWorkspace>,
    preview: Res<AssetPreviewState>,
    workspace: Res<PresetWorkspaceState>,
    guard: Option<Res<SceneEditorNumericScrubMouseGuard>>,
    browser: Option<Res<crate::ui::gltf_browser::EditorGltfBrowserState>>,
    clicks: Query<(&Slot, &EditorButtonClick, Option<&crate::ui::gltf_browser::SceneEditorGltfBrowserRow>),
        Changed<EditorButtonClick>>,
    mut picks: MessageWriter<super::weights::TreePick>,
) {
    if sidebar.right != EditorRightSidebarTab::Weights || !sidebar.scene_tree_visible()
        || guard.as_ref().is_some_and(|guard| guard.blocked())
        || !current_source(&state, &documents, &media, &preview, &workspace) { return; }
    let Some(Ok(rows)) = state.result() else { return };
    for (slot, click, row) in &clicks {
        if !click.is_clicked() { continue; }
        // 只把正在调权的那份摆放映射到同一目录的原始行，其他同源摆放不能替它切骨。
        let raw = if let Some(target) = media.scene_animation.as_ref().filter(|target| target.model_tool) {
            let Some((directory, raw)) = row.zip(browser.as_deref())
                .and_then(|(row, browser)| row.mounted_row(browser, &target.instance)) else { continue };
            if !preview.scene_tool_active() || !std::ptr::eq(directory, &**rows) { continue; }
            raw
        } else {
            let Some((revision, raw, _, _)) = slot.bound else { continue };
            if revision != state.revision { continue; }
            raw
        };
        if let Some(pick) = weight_pick(rows, raw) {
            picks.write(pick);
            break;
        }
    }
}

fn animation_row_input(
    mut state: ResMut<TreeState>,
    selection: Option<Res<GlbTreeSelection>>,
    documents: Res<DocumentState>,
    media: Res<AssetPreviewWorkspace>,
    preview: Res<AssetPreviewState>,
    workspace: Res<PresetWorkspaceState>,
    mut animation: Option<ResMut<super::animation::AnimationEditorState>>,
    browser: Option<Res<crate::ui::gltf_browser::EditorGltfBrowserState>>,
    binding: Option<Res<super::animation::WeightBinding>>,
) {
    let Some(request) = state.pose_pick else { return; };
    let Some(pick) = selection.as_ref().filter(|s| s.revision == request) else { state.pose_pick = None; return; };
    let Some(animation) = animation.as_mut() else { state.pose_pick = None; return; };
    let picked = pick.item.filter(|item| item.kind == feathrise_editor_animation_model::data::ContentKind::Node);
    let (target, row) = if let Some(source) = &media.scene_animation {
        // 场景树使用当前摆放已经发布的文件目录，不能把相同路径的另一个实例选为姿势目标。
        let Some(browser) = browser.as_deref().filter(|browser|
            browser.selected_placement_id.as_ref() == Some(&source.instance) && preview.selected_tab == Some(source.id)
                && pick.path.as_deref().is_some_and(|path| animation.source() == Some(path)
                    && browser.is_current_file_item(path, pick.item))) else { state.pose_pick = None; return; };
        let Some(Ok(rows)) = browser.file_index(&source.path) else { return; };
        (AnimationBoneRows::Direct, picked.and_then(|item| rows.get(rows.node_row(item.id)?)))
    } else {
        if !current_source(&state, &documents, &media, &preview, &workspace) { return; }
        if pick.path.as_deref() != state.selected.as_ref().map(|source| source.absolute.as_path()) { state.pose_pick = None; return; }
        let Some(target) = animation_rows(&state, animation, binding.as_deref()) else { state.pose_pick = None; return; };
        let Some(Ok(rows)) = state.result() else { return; };
        (target, picked.and_then(|item| rows.get(rows.node_row(item.id)?)))
    };
    // 忙碌时先撤下旧手柄，等文档采用后再按当前目录定位，避免迟到的编辑回执恢复旧轨道。
    if animation.busy() { animation.clear_pose_node(); return; }
    let node = row.and_then(|row| target.node(row)).filter(|&node| animation.current().is_some_and(|s|
        node < s.document.nodes.len() && (s.document.read_only || s.document.can_animate_node(node))));
    let pending_mapping = matches!(target, AnimationBoneRows::Mapped(None))
        && row.is_some_and(|row| matches!(row.kind, data::Kind::Node | data::Kind::Joint));
    if let Some(node) = node { animation.select_pose_node(node); } else { animation.clear_pose_node(); }
    if !pending_mapping { state.pose_pick = None; }
}

pub(super) fn update(
    project: Res<ProjectAssetTree>,
    animation: Option<Res<super::AnimationEditorState>>,
    editor: Res<SceneEditorState>,
    documents: Res<DocumentState>,
    workspace: Res<PresetWorkspaceState>,
    media: Res<AssetPreviewWorkspace>,
    preview: Res<AssetPreviewState>,
    mut directory: ResMut<crate::ui::gltf_browser::EditorGltfBrowserState>,
    mut selection: Option<ResMut<GlbTreeSelection>>,
    mut sidebar: ResMut<SceneEditorSidebarState>,
    mut state: ResMut<TreeState>,
    mut commands: Commands,
) {
    let target = media.model_tool_target(workspace.active_tab);
    let current = target.map(|(_, path)| path);
    let root = documents.asset_root();
    if editor.open && !editor.close_requested {
        let tab = target.map(|(tab, _)| tab);
        if state.last_central_glb != tab {
            state.last_central_glb = tab;
            if tab.is_some() && sidebar.navigator != EditorNavigatorTab::SceneTree {
                // 仅新激活的模型标签带到场景树。用户随后进入工程找参考时，稳定标签不抢回左栏。
                sidebar.navigator = EditorNavigatorTab::SceneTree;
            }
        }
    }
    // 保存或热更可暂时撤下模型代次。仍打开同一文件时保留目录需求与已显示的完整树。
    let file = current.filter(|_| editor.open && !editor.close_requested && !root.as_os_str().is_empty()
        && preview.external_preview.is_none());
    let wanted = file.filter(|path| preview.selected_path.as_deref() == Some(*path))
        .and_then(|path| Some((root, path, preview.model.as_ref()?.generation)));
    // 三维点选依赖同一份对象目录。即使左栏收起，也为活动文档异步准备索引，保留原折叠和滚动。
    // 唯一模型在场景页暂停时保留上次完整行表，仍撤下 selected 与活动标签，禁止旧行参与拾取。
    // 回切后由下方同一份索引复用或换代校验恢复选区，属性、变换和轮廓使用相同的行身份。
    let same_display = state.complete.as_ref().is_some_and(|(source, rows)| source.root == root
        && (Some(source.path.as_str()) == file || file.is_none()
            && super::workspace::idle_model_tab(&media, &preview).is_some_and(|tab| tab.path == source.path)
            && selection.as_ref().is_some_and(|pick| pick.path.as_ref() == Some(&source.absolute)
                && state.selected_row.and_then(|raw| rows.as_ref().ok()?.get(raw)?.content_item()) == pick.item)));
    let available = directory.request_standalone_file(file, &preview);
    // 草稿重排资源后同名旧行可能已指向另一项。可保留完整旧树展示，只给当前文档的目录交互权。
    let draft = wanted.and_then(|(root, path, _)| animation.as_ref()?.sessions.get(&root.join(path))).map(|s| &s.document);
    let loaded = wanted.filter(|_| available).and_then(|(_, path, _)| {
        match directory.file_index(path)? {
            Ok(_) => directory.ready_index(path, draft).map(Ok),
            error => Some(error),
        }
    });
    // 纯磁盘目录中的动画号不是草稿稳定编号。尚未绑定草稿的旧组选区不能自动转交给迟到的会话。
    state.selection_document = loaded.and_then(Result::ok).map(|_| draft.map_or_else(std::sync::Weak::new, Arc::downgrade));
    (project.0)(AssetTreeFrame {
        state: &mut state, selection: selection.as_deref_mut(), wanted, loaded,
        same_display, compact: sidebar.scene_tree.compact,
    }, &mut commands);
}

/// 文件树直接使用共享窗口，只有草稿绑定、网格接管和场景菜单依赖当前会话。
#[derive(SystemParam, Deref)]
pub(crate) struct TreeView<'w>(AssetTreeView<'w>);

/// 材质行、树定位共用同一检查，旧行号不能匹配刚换版的文档。
pub(super) fn ready_tree_index<'a>(state: &'a TreeState, browser: &crate::ui::gltf_browser::EditorGltfBrowserState,
    draft: Option<&Arc<feathrise_editor_animation_model::data::AnimationDocument>>) -> Option<&'a data::Index> {
    let directory = browser.ready_index(&state.selected.as_ref()?.path, draft)?;
    state.search_index().filter(|index| std::ptr::eq(*index, directory.as_ref()))
}

impl TreeView<'_> {
    /// 文件标签可先于目录恢复。等已发布的树与当前动画草稿使用同一索引后才能定位。
    pub(in crate::ui) fn ready_index(&self, browser: &crate::ui::gltf_browser::EditorGltfBrowserState) -> Option<&data::Index> {
        let state = self.state()?;
        let source = state.selected.as_ref()?;
        let draft = self.animation.as_ref().and_then(|a| a.sessions.get(&source.absolute)).map(|s| &s.document);
        ready_tree_index(state, browser, draft)
    }

    pub(crate) fn menu_active(&self, editor: &SceneEditorState) -> bool {
        let (Some(state), Some(documents), Some(media), Some(preview), Some(workspace)) = (
            self.state(), self.documents.as_deref(), self.media.as_deref(), self.preview.as_deref(), self.workspace.as_deref(),
        ) else { return false; };
        tree_input_allowed(editor, self.hosted.as_deref()) && current_source(state, documents, media, preview, workspace)
    }

    /// 关闭时树会先卸下选区。只允许已发起的网格手势复核同一标签、模型代次和节点，不能借此开始新操作。
    pub(crate) fn viewport_node(&self, editor: &SceneEditorState, frozen: Option<(&TreeItemBinding, usize)>)
        -> Option<(TreeItemBinding, usize)> {
        if editor.close_requested || editor.pending_scene_transition.is_some() {
            let (binding, node) = frozen?;
            return (editor.open && !editor.scene_transition_in_progress
                && binding.matches(self.documents.as_ref()?.asset_root(), self.media.as_deref()?,
                    self.workspace.as_ref()?.active_tab, self.preview.as_deref()?)
                && self.state()?.keeps_mesh_focus(binding, node)).then(|| (binding.clone(), node));
        }
        if !self.menu_active(editor) { return None; }
        let binding = self.freeze_file()?;
        let FocusTarget::Node(node) = self.state()?.focus_target(
            &binding.asset_root, &binding.path, binding.generation, binding.tab)? else { return None; };
        Some((binding, node))
    }

    /// 目录换代期间树会暂时无结果；同一标签保留编辑会话，真实换文件或选中其他节点则退出。
    pub(crate) fn owns_mesh_node(&self, editor: &SceneEditorState, binding: &TreeItemBinding, node: usize) -> bool {
        let same_file = self.owns_source_tab(&binding.asset_root, &binding.path, binding.tab)
            && self.preview.as_ref().is_some_and(|preview| preview.external_preview.is_none());
        if !same_file { return false; }
        if !self.menu_active(editor) { return true; }
        let Some(state) = self.state() else { return true; };
        // 新目录结果尚未原子发布时，旧选区仍属于被冻结的节点，不得参与拾取。
        let Some(current) = self.freeze_file() else { return false; };
        state.keeps_mesh_focus(&current, node)
    }

    pub(crate) fn freeze_file(&self) -> Option<TreeItemBinding> {
        let state = self.state()?;
        let source = state.selected.as_ref()?;
        if !Path::new(&source.path).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("glb"))
            || self.preview.as_ref()?.external_preview.is_some()
        { return None; }
        Some(TreeItemBinding {
            asset_root: source.root.clone(),
            path: source.path.clone(),
            tab: state.last_central_glb?,
            revision: state.revision,
            generation: source.generation,
        })
    }

    pub(in crate::ui) fn scene_file_selection(&self) -> Option<&GlbTreeSelection> {
        if self.sidebar.as_ref()?.right != EditorRightSidebarTab::Assets || self.media.as_ref()?.central_active {
            return None;
        }
        self.selection.as_deref()
    }

    pub(in crate::ui) fn scene_animation(&self) -> Option<&feathrise_editor_animation_model::media::SceneAnimationTarget> {
        self.media.as_ref()?.scene_animation.as_ref().filter(|target| !target.model_tool)
    }

    /// 文件页和场景都按显式选区显示节点属性。打开片段时默认定位的第一条通道只用于时间轴。
    pub(in crate::ui) fn inspected_node(&self, editor: &SceneEditorState) -> Option<(TreeItemBinding, usize)> {
        let right = self.sidebar.as_ref()?.right;
        if right != EditorRightSidebarTab::Assets && !(right == EditorRightSidebarTab::Scene && self.scene_animation().is_some()) {
            return None;
        }
        let selected = self.selection.as_deref()?;
        let ContentItem { kind: feathrise_editor_animation_model::data::ContentKind::Node, id } = selected.single_item()? else { return None; };
        if selected.properties.as_ref()?.local.is_none() { return None; }
        if let Some(source) = self.scene_animation() {
            let preview = self.preview.as_ref()?;
            let animation = self.animation.as_ref()?;
            if preview.selected_tab != Some(source.id) || editor.selected_scene_id.as_ref() != Some(&source.scene)
                || editor.selected_asset.as_ref() != Some(&source.path) || !animation.timeline_shown()
                || !animation.visible() || animation.directory_pick.is_some()
                || !selected.matches_file(&source.asset_root, &source.path) || animation.current()?.selected_node != Some(id)
            { return None; }
            return Some((TreeItemBinding {
                asset_root: source.asset_root.clone(), path: source.path.clone(), tab: source.id,
                revision: animation.source_revision(), generation: preview.model.as_ref()?.generation,
            }, id));
        }
        if !self.menu_active(editor) { return None; }
        let state = self.state()?;
        let source = state.selected.as_ref()?;
        if state.selected_rows.len() != 1 || editor.selected_asset.as_deref() != Some(&source.path)
            || selected.path.as_ref() != Some(&source.absolute)
            || self.preview.as_ref()?.selected_tab != state.last_central_glb
        { return None; }
        let binding = self.freeze_file()?;
        matches!(state.focus_target(&binding.asset_root, &binding.path, binding.generation, binding.tab),
            Some(FocusTarget::Node(index)) if index == id).then_some((binding, id))
    }

    pub(crate) fn file_binding_matches(&self, binding: &TreeItemBinding) -> bool {
        self.state().is_some_and(|state| {
            state.revision == binding.revision && state.last_central_glb == Some(binding.tab)
                && state.selected.as_ref().map(Source::key)
                    == Some((binding.asset_root.as_path(), binding.path.as_str(), binding.generation))
        }) && self.preview.as_ref().is_some_and(|preview| preview.external_preview.is_none())
    }

    /// 场景发起的工具只能交到当前标签已发布的同版本画布上，树索引就绪不代表模型也已就绪。
    pub(in crate::ui) fn source_tool_ready(&self) -> Option<TreeItemBinding> {
        let file = self.freeze_file()?;
        let preview = self.preview.as_deref()?;
        let animation = self.animation.as_deref()?;
        if !file.matches(self.documents.as_ref()?.asset_root(), self.media.as_deref()?, self.workspace.as_ref()?.active_tab, preview)
            || animation.busy() || animation.active.as_ref()? != &file.asset_root.join(&file.path)
            || self.sidebar.as_ref()?.right != EditorRightSidebarTab::Assets
        { return None; }
        let session = animation.current()?;
        if session.source_changed || session.pose.is_some() { return None; }
        preview.modeling_base_document(&session.document)?;
        Some(file)
    }

    /// 形态键属于网格。选区必须指向 Scene0 中实际实例化该网格的节点。
    pub(super) fn morph_source(&self) -> Option<crate::authoring::mesh_edit::MorphSource> {
        use super::types::{AssetPreviewContent, AssetPreviewModelTarget, AssetPreviewPhase};
        use feathrise_editor_animation_model::media::AssetPreviewPrimitiveId;
        let state = self.state()?;
        let preview = self.preview.as_deref()?;
        let model = preview.model.as_ref()?;
        if !matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. })
            || (!preview.render_visible && !preview.scene_tool_active()) || model.target != AssetPreviewModelTarget::Scene0
            || self.sidebar.as_ref()?.right != EditorRightSidebarTab::Assets
            || state.selected_rows.len() != 1
        { return None; }
        let file = self.freeze_file()?;
        if !file.matches(self.documents.as_ref()?.asset_root(), self.media.as_deref()?, self.workspace.as_ref()?.active_tab, preview) {
            return None;
        }
        let raw = state.selected_row?;
        let tree = state.result()?.as_ref().ok()?;
        let node = tree.owner_node(raw)?;
        let raw = match tree.get(raw)?.kind {
            data::Kind::Node | data::Kind::Mesh(_) => tree.morph_row(node, None)?,
            _ => raw,
        };
        let row = tree.get(raw)?;
        let data::Kind::Primitive { mesh } = row.kind else { return None; };
        if !tree.is_triangle_list(mesh, row.index) { return None; }
        let primitive = AssetPreviewPrimitiveId { mesh, primitive: row.index };
        model.catalog.primitive(primitive)?;
        model.scene_nodes.get(&node)?;
        Some(crate::authoring::mesh_edit::MorphSource { file, node, primitive })
    }

    /// 材质分组和每个材质行都对整份 GLB 清理未用材质，不能把右击的材质当成删除目标。
    pub(crate) fn menu_file(&self, raw: usize) -> Option<TreeItemBinding> {
        if raw != usize::MAX && !self.state()?.result()?.as_ref().ok()?.get(raw)?.kind.is_material() {
            return None;
        }
        self.freeze_file()
    }

    /// 挂点只能创建在实际场景的节点行。冻结右键行的 GLB 编号，不借用上一次左键选区。
    pub(in crate::ui) fn socket_target(&self, browser: &crate::ui::gltf_browser::EditorGltfBrowserState,
        raw: usize) -> Option<(usize, bool)> {
        let index = self.ready_index(browser)?;
        let row = index.get(raw)?;
        if !index.is_scene_zero_row(raw) || !matches!(row.kind, data::Kind::Node | data::Kind::Joint)
            || index.is_source_folder(row.index)
        { return None; }
        let removable = row.kind == data::Kind::Node && !index.has_children(raw)
            && feathrise_scene_content::sockets::valid(&row.name);
        Some((row.index, removable))
    }

    pub(crate) fn root_selected(&self, editor: &SceneEditorState) -> bool {
        let Some(path) = self.path().filter(|path| editor.selected_asset.as_deref() == Some(*path)) else { return false; };
        if self.sidebar.as_ref().is_some_and(|sidebar| sidebar.right == EditorRightSidebarTab::Weights)
            && self.weights.as_ref().is_some_and(|weights| weights.selected_tree(self.state().and_then(|s| s.last_central_glb)).is_some())
        { return false; }
        !self.selection.as_ref().is_some_and(|selection| {
            selection.path.as_deref().and_then(|p| p.strip_prefix(self.documents.as_ref()?.asset_root()).ok()) == Some(Path::new(path))
                && (selection.item.is_some() || selection.properties.is_some())
        })
    }
}

pub(crate) enum ViewportRows {
    Click { hit: Option<usize>, additive: bool },
    Box { rows: Vec<usize>, additive: bool },
}

/// 公共树的点击仅在当前资产与模型代次一致时转交给 GLB 业务。
#[derive(SystemParam)]
pub(crate) struct TreeInput<'w> {
    state: Option<ResMut<'w, TreeState>>,
    media: Option<Res<'w, AssetPreviewWorkspace>>,
    workspace: Option<Res<'w, PresetWorkspaceState>>,
    preview: Option<Res<'w, AssetPreviewState>>,
    documents: Option<Res<'w, DocumentState>>,
    hosted: Option<Res<'w, crate::workbench::WorkbenchModel>>,
    selection: Option<ResMut<'w, GlbTreeSelection>>,
}

fn tree_input_allowed(editor: &SceneEditorState, host: Option<&crate::workbench::WorkbenchModel>) -> bool {
    editor.open && !editor.close_requested && !editor.new_scene_dialog_open
        && !editor.unsaved_changes_confirmation_open() && editor.pending_scene_transition.is_none()
        && host.is_none_or(|host| host.visible && !host.modal && !host.busy)
}

impl TreeInput<'_> {
    /// 两个正常入口共用一次选区提交；行选择只查看，打开动画交给已验收的树双击。
    pub(crate) fn inspect_content(&mut self, path: PathBuf, item: Option<ContentItem>, properties: Option<GlbTreeProperties>, modifiers: TreeModifiers) {
        let Some(selection) = self.selection.as_mut() else { return; };
        // 属性选区和可见行必须消费同一次手势，查找、聚焦和切换标签不会继承键盘上的 Ctrl/Shift。
        selection.select(path, item, modifiers.toggle, modifiers.range, false);
        selection.properties = properties;
    }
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
        let Some(state) = self.state.as_mut() else { return; };
        if state.last_central_glb != self.media.as_ref().and_then(|media| media.expanded.as_ref().map(|entry| entry.id)) { return; }
        if !slot.bound.is_some_and(|(revision, raw, _, _)| revision == state.revision && raw == usize::MAX) { return; }
        self.inspect_root(editor, sidebar);
    }

    fn inspect_root(&mut self, editor: &mut SceneEditorState, sidebar: &mut SceneEditorSidebarState) {
        let Some(path) = self.media.as_deref().zip(self.workspace.as_ref())
            .and_then(|(media, workspace)| central_glb(media, workspace.active_tab)) else { return; };
        let Some(state) = self.state.as_mut() else { return; };
        if editor.selected_asset.as_deref() != Some(path) { editor.selected_asset = Some(path.to_owned()); }
        state.clear_selection();
        let source = state.selected.as_ref().map(|s| s.absolute.clone())
            .or_else(|| self.documents.as_ref().map(|doc| doc.asset_root().join(path)));
        if let Some(source) = source { self.inspect_tree_row(source, None, None, default()); }
        sidebar.reveal_asset_properties();
    }

    /// 视口 Shift 切换实际命中项，不按树中可见行范围连选。跟随开关只控制展开与滚动。
    pub(crate) fn select_viewport(&mut self, revision: u64, rows: ViewportRows,
        editor: &mut SceneEditorState, sidebar: &mut SceneEditorSidebarState,
        reveal: Option<&mut crate::ui::gltf_browser::TreeReveal>) {
        if !self.allowed(editor) || !self.current() { return; }
        let Some(state) = self.state.as_deref_mut().filter(|s| s.viewport_revision() == Some(revision)) else { return; };
        let multiple = !matches!(&rows, ViewportRows::Click { additive:false, .. });
        let file = self.selection.as_ref().is_some_and(|pick| pick.explicit_all)
            && matches!(&rows, ViewportRows::Click { additive:true, .. } | ViewportRows::Box { additive:true, .. });
        let mut modifiers = TreeModifiers::default();
        let primary = match rows {
            ViewportRows::Click { hit: Some(raw), .. } if file => {
                // 全选后 Ctrl 减项不再对应行号快照。视口与树共用文件增减，网格命中先还原成所属节点。
                let Some(node) = state.search_index().and_then(|index| index.node_row(index.owner_node(raw)?)) else { return; };
                modifiers.toggle = true;
                state.select_rows(node, 0, default());
                Some(node)
            }
            ViewportRows::Click { hit: Some(raw), additive } => {
                let remove = additive && state.selected_rows.binary_search(&raw).is_ok();
                let primary = if remove {
                    state.selected_rows.iter().rev().copied().find(|&old| old != raw)
                } else { Some(raw) };
                state.select_rows(raw, 0, TreeModifiers { toggle: additive, range: false });
                primary
            }
            ViewportRows::Click { hit: None, additive: true } => return,
            ViewportRows::Click { hit: None, .. } => None,
            ViewportRows::Box { rows, .. } if file => {
                editor.status.clear(); // 框内命中数不等于文件选区总数，由完成后的计数显示。
                let Some(raw) = self.selection.as_deref_mut().and_then(|pick| state.append_viewport_rows(pick, rows)) else { return; };
                Some(raw)
            }
            ViewportRows::Box { rows, .. } => {
                // 公共框选按目录序递增收集，直接接管完整结果，避免在发布帧重扫层级或重排大选集。
                state.clear_selection();
                state.selected_row = rows.last().copied();
                state.selection_anchor = state.selected_row;
                state.selected_rows = Arc::new(rows);
                state.selected_row
            }
        };
        let Some(raw) = primary else {
            self.inspect_root(editor, sidebar);
            return;
        };
        self.inspect_row(raw, editor, sidebar, file && !modifiers.toggle, modifiers);
        if multiple && !file && let Some((state, pick)) = self.state.as_mut().zip(self.selection.as_mut()) {
            state.project_rows(pick, true);
        }
        if sidebar.scene_tree.follow_selection && sidebar.scene_tree_visible()
            && let (Some(reveal), Some(path)) = (reveal, editor.selected_asset.as_deref())
        {
            reveal.follow_asset(path, revision, raw);
        }
    }
    pub(crate) fn select(&mut self, slot: &Slot, editor: &mut SceneEditorState, sidebar: &mut SceneEditorSidebarState,
        modifiers: TreeModifiers, open_materials: bool) {
        let Some((revision, index, visible, _)) = slot.bound else { return; };
        if !self.select_row(revision, index, visible, editor, sidebar, modifiers) { return; }
        if open_materials && let Some(selection) = self.selection.as_deref_mut()
            && selection.item.is_some_and(|item| item.kind == feathrise_editor_animation_model::data::ContentKind::Node)
        {
            selection.open = true;
        }
    }

    /// 树点击与画布命中共用一次提交，选区、对象属性和姿势目标同步更新。仅 Shift 连选依赖可见序号。
    pub(in crate::ui) fn select_row(&mut self, revision: u64, index: usize, visible: usize,
        editor: &mut SceneEditorState, sidebar: &mut SceneEditorSidebarState,
        modifiers: TreeModifiers) -> bool {
        if !self.allowed(editor) || !self.current() { return false; }
        let Some(state) = self.state.as_mut().filter(|s| s.revision == revision) else { return false; };
        // 精简显示把图元收在所属节点下。工具仍须选中原图元，树只把高亮投到可见节点。
        if state.result().and_then(|result| result.as_ref().ok())
            .and_then(|tree| tree.view_target(index, tree.compact())).is_none() { return false; }
        let modifiers = if sidebar.right == EditorRightSidebarTab::Weights { Default::default() } else { modifiers };
        // 末行种类不能代表整组。只有显式 Ctrl+A 保留未展开行的稳定选择。
        let projected = modifiers.range || modifiers.toggle && !self.selection.as_ref().is_some_and(|s| s.explicit_all);
        state.select_rows(index, visible, modifiers);
        self.inspect_row(index, editor, sidebar, false, modifiers);
        if sidebar.right != EditorRightSidebarTab::Weights
            && let Some((state, pick)) = self.state.as_mut().zip(self.selection.as_mut())
        {
            if projected || modifiers.toggle && pick.item.is_none() { state.project_rows(pick, false); }
        }
        true
    }

    fn inspect_row(&mut self, index: usize, editor: &mut SceneEditorState, sidebar: &mut SceneEditorSidebarState, already_selected: bool, modifiers: TreeModifiers) {
        let Some(state) = self.state.as_mut() else { return; };
        let Some(tree) = state.result().and_then(|result| result.as_ref().ok()) else { return; };
        let Some(row) = tree.get(index) else { return; };
        // 调权的树行同时选择骨骼、网格或蒙皮；其他页面应回到该 GLB 的资产属性。
        let item = if sidebar.right == EditorRightSidebarTab::Weights { None } else {
            let Some(source) = state.selected.as_ref() else { return; };
            if editor.selected_asset.as_deref() != Some(source.path.as_str()) { editor.selected_asset = Some(source.path.clone()); }
            Some((source.absolute.clone(), row.content_item(), tree.properties(index)))
        };
        if already_selected { state.select_rows(index, 0, Default::default()); }
        if let Some((source, item, properties)) = item {
            let document = state.selection_document.clone();
            if already_selected {
                if let (Some(selection), Some(properties)) = (self.selection.as_mut(), properties) {
                    selection.properties = Some(properties);
                    selection.revision = selection.revision.wrapping_add(1);
                }
            } else {
                self.inspect_tree_row(source, item, properties, modifiers);
            }
            if let Some(selection) = self.selection.as_mut() { selection.bind_primary(document); }
            sidebar.reveal_asset_properties();
        }
    }

    pub(in crate::ui) fn animating_instance(&self, instance: Option<&str>, path: &str) -> bool {
        self.media.as_ref().and_then(|media| media.scene_animation.as_ref())
            .is_some_and(|source| !source.model_tool && Some(source.instance.as_str()) == instance && source.path == path)
    }

    pub(in crate::ui) fn inspect_tree_row(&mut self, path: PathBuf, item: Option<ContentItem>, properties: Option<GlbTreeProperties>, modifiers: TreeModifiers) {
        self.inspect_content(path, item, properties, modifiers);
        if let Some((state, selection)) = self.state.as_mut().zip(self.selection.as_ref()) { state.pose_pick = Some(selection.revision); }
    }

    pub(crate) fn open_clip(&mut self, slot: &Slot, bound: &GlbTreeRow) -> bool {
        if !self.current() { return false; }
        let Some(state) = self.state.as_deref() else { return false; };
        let Some((_, raw, _, _)) = slot.bound.filter(|(revision, ..)| *revision == state.revision) else { return false; };
        let Some(tree) = state.result().and_then(|tree| tree.as_ref().ok()) else { return false; };
        let Some(row) = tree.get(raw) else { return false; };
        if !matches!(row.kind, data::Kind::Animation) || row.content_item() != Some(bound.item)
            || !state.selected.as_ref().is_some_and(|s| s.absolute == bound.path) { return false; }
        let Some(selection) = self.selection.as_mut() else { return false; };
        selection.select(bound.path.clone(), Some(bound.item), false, false, true);
        selection.bind_primary(state.selection_document.clone());
        selection.properties = tree.properties(raw);
        true
    }
    pub(crate) fn toggle(&mut self, (revision, index): (u64, usize)) {
        if !self.current() { return; }
        let Some(state) = self.state.as_mut() else { return; };

        if revision != state.revision { return; }
        if index == usize::MAX { state.root_collapsed = !state.root_collapsed; }
        else if !state.result_mut().and_then(|result| result.as_mut().ok()).is_some_and(|tree| tree.toggle(index)) { return; }
        state.branch_edit = None;
        state.revision = state.revision.wrapping_add(1);
    }

    pub(crate) fn queue_branch_edit(&mut self, (revision, index): (u64, usize), operation: data::BranchOperation) {
        if !self.current() { return; }
        let Some(state) = self.state.as_mut().filter(|state| state.revision == revision) else { return; };
        let Some(tree) = state.result().and_then(|result| result.as_ref().ok()) else { return; };
        let collapse_root = index == usize::MAX && operation == data::BranchOperation::CollapseAll;
        state.branch_edit = tree.start_branch_edit(index, operation).map(|edit| (edit, collapse_root));
    }

    pub(crate) fn advance_branch_edit(&mut self) {
        if !self.current() { return; }
        let Some(state) = self.state.as_mut().filter(|state| state.branch_edit.is_some()) else { return; };
        let Some((mut edit, collapse_root)) = state.branch_edit.take() else { return; };
        let Some(tree) = state.result_mut().and_then(|result| result.as_mut().ok()) else { return; };
        let (done, changed) = edit.advance(tree);
        let next_root = if collapse_root && !done { state.root_collapsed } else { collapse_root };
        if changed || state.root_collapsed != next_root { state.revision = state.revision.wrapping_add(1); }
        state.root_collapsed = next_root;
        if !done { state.branch_edit = Some((edit, collapse_root)); }
    }
}

/// 画布和轨道的显式选骨与树行共用单项检查；目录在后台建成后只需一次节点下标查询。
fn inspect_picked_node(
    mut tree: TreeInput, mut editor: ResMut<SceneEditorState>, mut sidebar: ResMut<SceneEditorSidebarState>,
    animation: Option<Res<super::animation::AnimationEditorState>>, binding: Option<Res<super::animation::WeightBinding>>,
    runtime: Option<Res<super::animation::AnimationPreviewRuntime>>, indices: Query<&feathrise_editor_animation_model::types::EmbeddedNodeIndex>,
    mut browser: Option<ResMut<crate::ui::gltf_browser::EditorGltfBrowserState>>,
    session: Res<crate::authoring::EditorAuthoringSession>,
) {
    let Some(selection) = tree.selection.as_deref().filter(|s| s.properties.is_none() && (s.item.is_some() || s.pending_rig_node.is_some())) else { return; };
    if !tree.allowed(&editor) || sidebar.right == EditorRightSidebarTab::Weights { return; }
    if let Some(source) = tree.media.as_ref().and_then(|media| media.scene_animation.as_ref()) {
        let Some(node) = animation.as_ref().and_then(|a| selection.pending_node(a.source()?))
            .filter(|node| animation.as_ref().and_then(|a| a.current()?.selected_node) == Some(*node)) else { return; };
        let Some(browser) = browser.as_deref_mut() else { return; };
        let Some(properties) = browser.inspect_animated_node(&source.instance, &source.path, node) else { return; };
        editor.selected_asset = Some(source.path.clone());
        tree.selection.as_mut().unwrap().properties = Some(properties);
        browser.reveal_item_properties(&editor, &session, &mut sidebar);
        return;
    }
    if !tree.current() { return; }
    let Some(state) = tree.state.as_deref() else { return; };
    let Some(source) = state.selected.as_ref().filter(|source| selection.path.as_ref() == Some(&source.absolute)) else { return; };
    let node = if let Some((ticket, clip, node)) = selection.pending_rig_node {
        let Some(animation) = animation.as_deref().filter(|a| a.rig_preview.as_ref().is_some_and(|rig|
            rig.ticket == ticket && rig.request.clip_index == clip && rig.request.model_path == source.path)
            && a.current().and_then(|s| s.selected_node) == Some(node)) else {
            tree.selection.as_mut().unwrap().pending_rig_node = None;
            return;
        };
        let (Some(binding), Some(runtime)) = (binding.as_deref(), runtime.as_deref()) else { return; };
        if !matches!(animation_rows(state, animation, Some(binding)), Some(AnimationBoneRows::Mapped(Some(_))))
            || runtime.weight_frame_root(binding, &source.path).is_none()
        { return; }
        // 已显示角色的骨实体同时持有加载器写入的真实 glTF 编号，不扫描骨架也不依赖两份文件节点同序。
        let Some(index) = binding.node(runtime.front, node).and_then(|entity| indices.get(entity).ok()) else { return; };
        index.0
    } else {
        let Some(node) = selection.pending_node(&source.absolute) else { return; };
        // 轨道先选骨、目录后到达时，旧请求没有已发布的主行可供换代复核。
        if animation.as_ref().and_then(|a| a.sessions.get(&source.absolute))
            .is_some_and(|s| !selection.matches_document(&source.absolute, &s.document))
        {
            tree.selection.as_mut().unwrap().clear();
            return;
        }
        node
    };
    let Some(raw) = state.result().and_then(|tree| tree.as_ref().ok()).and_then(|tree| tree.node_row(node)) else { return; };
    if selection.pending_rig_node.is_some() {
        let item = ContentItem { kind: feathrise_editor_animation_model::data::ContentKind::Node, id: node };
        tree.selection.as_mut().unwrap().select(source.absolute.clone(), Some(item), false, false, false);
    }
    tree.inspect_row(raw, &mut editor, &mut sidebar, true, default());
}

#[cfg(feature = "validation")]
pub(crate) fn validation_file_index<'a>(world: &'a World, absolute: &Path) -> Option<&'a data::Index> {
    let state = world.get_resource::<TreeState>()?;
    (state.selected.as_ref()?.absolute == absolute).then_some(())?;
    state.result()?.as_ref().ok().map(|tree| &**tree)
}

/// 截图前核对当前文件目录、实际可见文字与行底色。动画会话的默认骨骼不能让第二行高亮。
#[cfg(feature = "validation")]
pub(crate) fn validation_tree_settled(world: &mut World, absolute: &Path) -> bool {
    let Some((relative, labels)) = validation_rows(world) else { return false; };
    let mut rows = world.query::<(&Slot, &Node, &ComputedNode, &BackgroundColor, &feathrise_editor_ui::UiInteraction,
        Has<crate::ui::gltf_browser::SceneTreeRootRow>)>();
    let state = world.resource::<TreeState>();
    let Some((source, Ok(tree))) = &state.complete else { return false; };
    if state.work.is_some() || state.selected.as_ref() != Some(source) || source.absolute != absolute
        || source.path != relative || labels.is_empty() || tree.visible_len() == 0 { return false; }
    let draft = world.get_resource::<super::animation::AnimationEditorState>()
        .and_then(|animation| animation.sessions.get(absolute)).map(|s| &s.document);
    let Some(directory) = world.resource::<crate::ui::gltf_browser::EditorGltfBrowserState>().ready_index(&relative, draft) else { return false; };
    if !source.index.as_ref().is_some_and(|index| index.as_ptr() == Arc::as_ptr(directory)) { return false; }
    let pick = world.resource::<GlbTreeSelection>();
    let picked_here = pick.path.as_deref() == Some(absolute) && (pick.item.is_some() || pick.properties.is_some());
    let file_selected = world.resource::<SceneEditorState>().selected_asset.as_deref() == Some(&relative);
    let mut has_root = false;
    for (slot, node, bounds, background, interaction, root) in rows.iter(world) {
        if node.display != Display::Flex || bounds.size().y <= 0.0 { continue; }
        let Some((revision, raw, ..)) = slot.bound else { continue; };
        if revision != state.revision { return false; }
        let selected = if root {
            has_root = true;
            file_selected && !picked_here
        } else {
            let Some(row) = tree.get(raw) else { return false; };
            picked_here && state.row_selected(raw, row, pick, absolute)
        };
        if background.0 != crate::ui::scene_sidebar::tree_row_colors(selected, false, *interaction).0 { return false; }
    }
    has_root
}

#[cfg(feature = "validation")]
pub(crate) fn validation_header(world: &mut World) -> Option<(Entity, bool)> {
    let root = world.query_filtered::<Entity, With<crate::ui::gltf_browser::SceneTreeRootRow>>()
        .single(world).ok()?;
    let active = central_glb(world.get_resource::<AssetPreviewWorkspace>()?,
        world.get_resource::<PresetWorkspaceState>()?.active_tab).is_some();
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
    validation_row(world, |kind, index| matches!(kind, data::Kind::Node | data::Kind::Joint) && index == node)
}

#[cfg(feature = "validation")]
pub(crate) fn validation_row(world: &mut World, matches: impl Fn(data::Kind, usize) -> bool) -> Option<Entity> {
    let mut slots = world.query::<(Entity, &Slot, &Node)>();
    let state = world.get_resource::<TreeState>()?;
    let tree = state.result()?.as_ref().ok()?;
    slots.iter(world).find_map(|(entity, slot, layout)| {
        let (revision, raw, ..) = slot.bound?;
        let row = tree.get(raw)?;
        (layout.display == Display::Flex && revision == state.revision && matches(row.kind, row.index)).then_some(entity)
    })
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
mod outline_tests;

#[cfg(test)]
fn test_tree(rows: Vec<data::Row>) -> data::Tree {
    let cancel = AtomicBool::new(false);
    data::Tree::new(Arc::new(data::Index::new(rows, &cancel).unwrap()), &cancel).unwrap()
}

#[cfg(test)]
mod focus_tests {
    use super::*;

    #[test]
    fn weight_tree_picks_the_owning_scene_node_and_exact_primitive() {
        use super::super::weights::TreePick;
        let row = |kind, index, depth| data::Row { kind, index, name: String::new(), depth };
        let tree = test_tree(vec![
            row(data::Kind::Scene, 0, 0),
            row(data::Kind::Node, 3, 1), row(data::Kind::Mesh(2), 0, 2),
            row(data::Kind::Primitive { mesh: 0 }, 0, 3), row(data::Kind::Primitive { mesh: 0 }, 1, 3),
            row(data::Kind::Skin(2), 0, 2),
            row(data::Kind::Node, 5, 1), row(data::Kind::Mesh(2), 0, 2),
            row(data::Kind::Primitive { mesh: 0 }, 0, 3), row(data::Kind::Skin(2), 1, 2),
            row(data::Kind::Scene, 1, 0), row(data::Kind::Node, 5, 1), row(data::Kind::Mesh(2), 0, 2),
        ]);
        assert_eq!(weight_pick(&tree, 2), Some(TreePick::Mesh { node: 3, mesh: 0, primitive: None }));
        assert_eq!(weight_pick(&tree, 4), Some(TreePick::Mesh { node: 3, mesh: 0, primitive: Some(1) }));
        assert_eq!(weight_pick(&tree, 5), Some(TreePick::Skin { node: 3, skin: 0 }));
        assert_eq!(weight_pick(&tree, 7), Some(TreePick::Mesh { node: 5, mesh: 0, primitive: None }));
        assert_eq!(weight_pick(&tree, 8), Some(TreePick::Mesh { node: 5, mesh: 0, primitive: Some(0) }));
        assert_eq!(weight_pick(&tree, 9), Some(TreePick::Skin { node: 5, skin: 1 }));
        assert_eq!(weight_pick(&tree, 12), None, "未挂载的其他场景不能认领当前画布节点");
    }

    #[test]
    fn focus_target_rejects_stale_generation_and_maps_mesh_rows_to_their_node() {
        let source = Source::new(Path::new("project"), "model.glb", 3, None);
        let row = |kind, index, depth| data::Row { kind, index, name: String::new(), depth };
        let rows = test_tree(vec![
            row(data::Kind::Scene, 0, 0), row(data::Kind::Node, 7, 1),
            row(data::Kind::Mesh(2), 4, 2), row(data::Kind::Skin(1), 0, 2),
        ]);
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
    fn mesh_focus_waits_for_rebuilt_directory_but_exits_for_real_selection_changes() {
        let rows = || {
            let row = |kind, index, depth| data::Row { kind, index, name: String::new(), depth };
            test_tree(vec![row(data::Kind::Scene, 0, 0), row(data::Kind::Node, 7, 1),
                row(data::Kind::Node, 8, 1)])
        };
        let source = Source::new(Path::new("project"), "model.glb", 3, None);
        let mut state = TreeState { last_central_glb: Some(4), selected: Some(source.clone()),
            complete: Some((source, Ok(rows()))), selected_row: Some(1), ..default() };
        let mut binding = TreeItemBinding { asset_root: "project".into(), path: "model.glb".into(),
            tab: 4, revision: 1, generation: 3 };
        assert!(state.keeps_mesh_focus(&binding, 7));
        let next = Source::new(Path::new("project"), "model.glb", 4, None);
        state.selected = Some(next.clone());
        binding.generation = 4;
        assert!(state.keeps_mesh_focus(&binding, 7), "目录正在重建时必须保留冻结的选区");
        state.complete = Some((next, Ok(rows())));
        assert!(state.keeps_mesh_focus(&binding, 7));
        state.selected_row = Some(2);
        assert!(!state.keeps_mesh_focus(&binding, 7), "用户改选其他节点时必须退出");
        state.selected_row = Some(0);
        assert!(!state.keeps_mesh_focus(&binding, 7), "用户改选场景根时必须退出");
        state.selected_row = None;
        assert!(!state.keeps_mesh_focus(&binding, 7), "用户清空树选区时必须退出");
    }

    #[test]
    fn animation_only_nodes_can_be_selected_from_the_scene_tree() {
        let row = data::Row { kind: data::Kind::Node, index: 6, name: "RightArm".into(), depth: 2 };
        assert_eq!(AnimationBoneRows::Direct.node(&row), Some(6));
        let mapping = SkeletonMapping { names: default(), embedded_nodes: default(), retarget: None };
        assert_eq!(AnimationBoneRows::Mapped(Some(&mapping)).node(&row), None);
        assert_eq!(AnimationBoneRows::Mapped(None).node(&row), None);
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
    use bevy::{asset::{AssetApp, AssetPlugin}, scene::ScenePlugin, text::TextPlugin};
    use feathrise_editor_animation_model::{
        data::{ContentKind, tests::test_document},
        media::{AssetPreviewModelSession, ExpandedAssetPreview},
        resources::{AnimationEditorState, Session},
    };

    #[derive(Resource, Default)]
    struct Picks(Vec<super::super::weights::TreePick>);

    fn collect_picks(mut reader: MessageReader<super::super::weights::TreePick>, mut picks: ResMut<Picks>) {
        picks.0.extend(reader.read().copied());
    }

    fn selected_primitive() -> (World, usize) {
        use bevy::ecs::system::RunSystemOnce;
        let path = "models/skin.glb";
        let documents = DocumentState::default();
        let directory = EditorGltfBrowserState::default().load_test_file(documents.asset_root(), path, serde_json::json!({
            "scenes":[{"nodes":[0]}], "nodes":[{"mesh":0}], "meshes":[{"primitives":[{}, {}]}]
        }));
        let source = Source::new(documents.asset_root(), path, 7, Some(&directory));
        let primitive = directory.morph_row(0, Some(1)).unwrap();
        let owner = directory.node_row(0).unwrap();
        let mut rows = data::Tree::new(directory, &AtomicBool::new(false)).unwrap();
        rows.set_compact(true);
        assert!(rows.tree_depth(primitive).is_none());
        let mut world = World::new();
        world.insert_resource(documents);
        world.insert_resource(TreeState { last_central_glb: Some(4), selected: Some(source.clone()),
            complete: Some((source, Ok(rows))), revision: 5, ..default() });
        world.insert_resource(AssetPreviewWorkspace { expanded: Some(ExpandedAssetPreview {
            id: 4, path: path.into(), return_tab: PresetWorkspaceTab::Scene, view: default(), image: default(),
            framed: true, target: default(), audio_position: 0.0,
        }), ..default() });
        world.insert_resource(AssetPreviewState { selected_path: Some(path.into()), selected_tab: Some(4),
            model: Some(AssetPreviewModelSession::new(7, Handle::default())), ..default() });
        world.init_resource::<GlbTreeSelection>();
        world.init_resource::<PresetWorkspaceState>();
        world.resource_mut::<PresetWorkspaceState>().active_tab = PresetWorkspaceTab::AssetPreview;
        world.run_system_once(move |mut input: TreeInput| {
            let mut editor = SceneEditorState::default();
            editor.open = true;
            let mut sidebar = SceneEditorSidebarState::default();
            assert!(!input.select_row(4, primitive, 0, &mut editor, &mut sidebar, default()));
            assert!(input.select_row(5, primitive, 0, &mut editor, &mut sidebar, default()));
        }).unwrap();
        assert_eq!(world.resource::<TreeState>().selected_row, Some(primitive));
        (world, owner)
    }

    #[test]
    fn compact_tree_keeps_the_requested_primitive_and_highlights_its_owner() {
        use bevy::ecs::system::RunSystemOnce;
        let (mut world, owner) = selected_primitive();
        world.run_system_once(move |view: TreeView| {
            let row = view.row(0).unwrap();
            assert!(row.selected && row.raw == owner);
        }).unwrap();
    }

    #[test]
    fn mesh_close_rechecks_frozen_file_after_the_tree_releases_its_selection() {
        use bevy::ecs::system::{RunSystemOnce, SystemState};
        let (mut world, _) = selected_primitive();
        let mut view = SystemState::<TreeView>::new(&mut world);
        let mut editor = SceneEditorState::default();
        editor.open = true;
        let (binding, node) = view.get(&world).unwrap().viewport_node(&editor, None).unwrap();
        let frozen = Some((&binding, node));
        editor.pending_scene_transition = Some(feathrise_scene_content::SceneId::parse("NEXT").unwrap());
        let tree = view.get(&world).unwrap();
        assert!(!tree.menu_active(&editor) && tree.viewport_node(&editor, None).is_none());
        assert_eq!(tree.viewport_node(&editor, frozen).unwrap().1, node);
        assert!(tree.viewport_node(&editor, Some((&binding, node + 1))).is_none());

        editor.pending_scene_transition = None;
        editor.close_requested = true;
        world.insert_resource(editor);
        world.init_resource::<EditorGltfBrowserState>();
        world.init_resource::<SceneEditorSidebarState>();
        world.insert_resource(feathrise_editor_scene_tree::asset_projection_for_test());
        world.run_system_once(update).unwrap();
        let tree = view.get(&world).unwrap();
        let editor = world.resource::<SceneEditorState>();
        assert!(tree.freeze_file().is_none() && tree.viewport_node(editor, None).is_none());
        assert_eq!(tree.viewport_node(editor, frozen).unwrap().1, node);
        world.resource_mut::<AssetPreviewState>().model.as_mut().unwrap().generation += 1;
        assert!(view.get(&world).unwrap().viewport_node(world.resource::<SceneEditorState>(), frozen).is_none());
    }

    #[test]
    fn material_library_tree_requires_both_the_ready_root_and_the_current_draft() {
        use feathrise_editor_animation_model::{data::AnimationDocument, media::AssetPreviewCatalogPhase::{Loading, Ready}};
        use feathrise_editor_mesh_projection::test_glb;

        let path = "models/tiles.glb";
        let documents = DocumentState::default();
        let root = documents.asset_root().to_owned();
        let media = AssetPreviewWorkspace { expanded: Some(ExpandedAssetPreview {
            id: 4, path: path.into(), return_tab: PresetWorkspaceTab::Scene, view: default(), image: default(),
            framed: true, target: default(), audio_position: 0.0,
        }), ..default() };
        let mut model = AssetPreviewModelSession::new(7, Handle::default());
        model.catalog.phase = Ready;
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(documents).insert_resource(media)
            .insert_resource(AssetPreviewState { selected_path: Some(path.into()), selected_tab: Some(4),
                model: Some(model), ..default() })
            .insert_resource(feathrise_editor_scene_tree::asset_projection_for_test())
            .init_resource::<EditorGltfBrowserState>().init_resource::<AnimationEditorState>()
            .init_resource::<TreeState>().init_resource::<GlbTreeSelection>()
            .init_resource::<SceneEditorState>().init_resource::<SceneEditorSidebarState>()
            .init_resource::<PresetWorkspaceState>().add_systems(Update, update);
        app.world_mut().resource_mut::<SceneEditorState>().open = true;
        app.world_mut().resource_mut::<PresetWorkspaceState>().active_tab = PresetWorkspaceTab::AssetPreview;
        app.update(); // 先订阅文件，再交付目录，等同首次打开没有 Scene0 的材质库。

        for name in ["青瓦", "改名后的青瓦"] {
            let json = serde_json::json!({"asset":{"version":"2.0"}, "materials":[{"name":name}]});
            let session = Session::new(AnimationDocument::from_glb_bytes(&root.join(path), test_glb::glb(json.clone())).unwrap());
            let draft = session.document.clone();
            app.world_mut().resource_mut::<AnimationEditorState>().sessions.insert(root.join(path), session);
            app.update();
            let state = app.world().resource::<TreeState>();
            assert!(state.selection_document.is_none() && state.result().is_none(), "同一行号不能冒用旧草稿目录");

            let mut cache = app.world_mut().resource_mut::<EditorGltfBrowserState>();
            cache.load_test_directory(&root, path, json, Some(&draft));
            cache.assets.get_mut(path).unwrap().handle = None; // 纯材质库没有 Scene0 句柄。
            let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
            loop {
                app.update();
                let state = app.world().resource::<TreeState>();
                if state.result().is_some_and(Result::is_ok) {
                    assert_eq!(state.selection_document.as_ref().unwrap().as_ptr(), Arc::as_ptr(&draft));
                    break;
                }
                assert!(std::time::Instant::now() < until, "没有采用 {name} 的目录");
                std::thread::yield_now();
            }
            app.world_mut().resource_mut::<AssetPreviewState>().model.as_mut().unwrap().catalog.phase = Loading;
            app.update();
            let state = app.world().resource::<TreeState>();
            assert!(state.complete.is_some() && state.result().is_none() && state.selection_document.is_none(),
                "预览根未就绪时只保留旧树显示，不能绑定草稿");
            app.world_mut().resource_mut::<AssetPreviewState>().model.as_mut().unwrap().catalog.phase = Ready;
            app.update();
            assert!(app.world().resource::<TreeState>().result().is_some(), "同代就绪后恢复原目录");
        }
        // 关闭后缓存来不及退役即重新打开。原始根和草稿都相同，仍须等目录完成复查。
        for closing in [true, false] {
            app.world_mut().resource_mut::<SceneEditorState>().close_requested = closing;
            app.update();
            let state = app.world().resource::<TreeState>();
            assert!(state.selection_document.is_none() && state.result().is_none());
        }
    }

    #[test]
    fn material_group_and_item_offer_cleanup_for_the_same_file_without_selection() {
        let row = |kind, depth| data::Row { kind, index: 0, name: String::new(), depth };
        let tree = test_tree(vec![
            row(data::Kind::Resources(ContentKind::Material), 0), row(data::Kind::Material, 1),
            row(data::Kind::Resources(ContentKind::Texture), 0), row(data::Kind::Texture, 1),
        ]);
        let source = Source::new(Path::new("project"), "model.glb", 1, None);
        let mut world = World::new();
        world.init_resource::<AssetPreviewState>();
        world.insert_resource(TreeState { last_central_glb: Some(7), selected: Some(source.clone()),
            complete: Some((source, Ok(tree))), ..default() });
        let mut params = bevy::ecs::system::SystemState::<TreeView>::new(&mut world);
        let view = params.get(&world).unwrap();
        let root = view.menu_file(usize::MAX).unwrap();
        assert!(view.menu_file(0).as_ref() == Some(&root) && view.menu_file(1).as_ref() == Some(&root));
        assert!(view.menu_file(2).is_none() && view.menu_file(3).is_none() && view.menu_file(4).is_none());
    }

    #[test]
    fn glb_eye_ignores_shared_nodes_in_unmounted_scenes() {
        let cancel = AtomicBool::new(false);
        let rows = data::decode(br#"{
            "animations":[{"name":"idle"}],
            "scenes":[{"nodes":[0]},{"nodes":[0]}],
            "nodes":[{"mesh":0}], "meshes":[{"primitives":[{}]}]
        }"#, &cancel).unwrap();
        let mut tree = data::Tree::new(Arc::new(rows), &cancel).unwrap();
        assert_eq!(tree.visible_len(), 4);
        assert!((0..4).filter_map(|offset| tree.visible_at(offset)).eq([0, 2, 3, 4]));
        assert_eq!((tree.tree_depth(2), tree.tree_depth(3)), (Some(0), Some(1)));
        assert_eq!((tree.reveal(1), tree.reveal(6)), (None, None));
        let source = Source::new(Path::new("project"), "model.glb", 1, None);
        let mut world = World::new();
        world.insert_resource(TreeState { selected: Some(source.clone()), complete: Some((source, Ok(tree))), ..default() });
        let mut params = bevy::ecs::system::SystemState::<TreeView>::new(&mut world);
        let view = params.get(&world).unwrap();
        assert_eq!(view.eye_node(2), Some((2, 0)));
        assert_eq!(view.eye_node(3), Some((2, 0)));
        assert_eq!(view.eye_node(4), None); // 图元只读。
        assert_eq!(view.eye_node(6), None);
        assert_eq!(view.eye_node(7), None);
        assert!(view.selection_eye_nodes(&[6, 7]).next().is_none());
        assert!(view.selection_eye_nodes(&[0, 1, 3, 6, 7]).eq([0]), "动作排在 Scene0 之前，也能定位选区里的真实网格");
    }

    #[test]
    fn glb_tree_keeps_full_names_and_ancestor_paths_for_details() {
        let long_name = format!("{}MixedSuffix", "长".repeat(200));
        let json = serde_json::json!({ "scenes": [{ "nodes": [0] }], "nodes": [
            { "name": long_name.as_str(), "children": [1] }, { "name": "目标" },
        ] });
        let cancel = AtomicBool::new(false);
        let rows = data::decode(&serde_json::to_vec(&json).unwrap(), &cancel).unwrap();
        let tree = data::Tree::new(Arc::new(rows), &cancel).unwrap();
        let source = Source::new(Path::new("project"), "model.glb", 1, None);
        let state = TreeState { selected: Some(source.clone()), complete: Some((source, Ok(tree))), ..default() };
        assert_eq!(state.full_name(1), Some(long_name.as_str()));
        assert_eq!(state.full_path(2).as_deref(), Some(long_name.as_str()));
        assert!(state.search_index().unwrap().extended_search_name(1).unwrap().ends_with("mixedsuffix"));
        assert_eq!(state.search_index().unwrap().search_label(1, EditorLocale::default()).unwrap(), "长".repeat(192));
    }

    #[test]
    fn shift_and_viewport_use_selected_rows_not_raw_node_number_ranges() {
        use feathrise_editor_animation_model::data::ContentKind;
        let row = |kind, index, depth| data::Row { kind, index, depth, name:String::new() };
        let tree = test_tree(vec![
            row(data::Kind::Scene,0,0), row(data::Kind::Node,4,1), row(data::Kind::Node,0,1),
            row(data::Kind::Scene,1,0), row(data::Kind::Node,2,1),
        ]);
        // 场景根不占显示行。按真实树槽的可见位置传参，不能用原行号模拟 Shift。
        let first = tree.visible_position(2).unwrap();
        let last = tree.visible_position(1).unwrap();
        let source = Source::new(Path::new("project"), "model.glb", 1, None);
        let path = source.absolute.clone();
        let mut state = TreeState { selected: Some(source.clone()), complete: Some((source, Ok(tree))), ..default() };
        let mut pick = GlbTreeSelection::default();
        let node = |id| ContentItem { kind:ContentKind::Node, id };
        state.select_rows(2, first, default());
        state.select_rows(1, last, TreeModifiers { range:true, toggle:false });
        pick.select(path.clone(), Some(node(4)), false, true, false);
        state.project_rows(&mut pick, true);
        assert_eq!(pick.visible_count(), Some(2));
        assert!(pick.contains(&path,node(0)) && pick.contains(&path,node(4)));
        assert!(!pick.contains(&path,node(2)), "第二场景的节点不能按数字连选");
        state.selected_rows = Arc::new(vec![1,4]);
        pick.select(path.clone(), Some(node(2)), false, false, false);
        state.project_rows(&mut pick, true);
        assert!(pick.contains(&path,node(4)) && pick.contains(&path,node(2)));
        assert!(!pick.contains(&path,node(0)), "框选必须交付完整结果并清理上次范围");
    }

    #[test]
    fn animation_only_requires_every_selected_row_to_be_an_animation() {
        use feathrise_editor_animation_model::data::ContentKind;
        let row = |kind, index, depth| data::Row { kind, index, depth, name:String::new() };
        let tree = test_tree(vec![row(data::Kind::Animation, 8, 0), row(data::Kind::Animation, 3, 0),
            row(data::Kind::Scene, 0, 0), row(data::Kind::Node, 5, 1)]);
        let source = Source::new(Path::new("project"), "model.glb", 1, None);
        let mut state = TreeState { selected:Some(source.clone()), complete:Some((source.clone(),Ok(tree))), ..default() };
        let mut pick = GlbTreeSelection::default();
        pick.select(source.absolute, Some(ContentItem { kind:ContentKind::Animation, id:8 }), false, false, false);
        for (rows, animations) in [(vec![0,1], true), (vec![0,2],false), (vec![0,1,2,3],false)] {
            state.selected_rows = Arc::new(rows);
            state.project_rows(&mut pick, false);
            assert_eq!(pick.only_animations(), animations);
        }
        pick.begin_visible();
        assert!(!pick.only_animations());
    }

    #[test]
    fn unsupported_primitive_rejects_the_whole_group_but_duplicate_node_rows_are_legal() {
        let row = |kind, index, depth| data::Row { kind,index,depth,name:String::new() };
        let tree = test_tree(vec![row(data::Kind::Scene,0,0),row(data::Kind::Node,0,1),
            row(data::Kind::Mesh(0),0,2),row(data::Kind::Primitive { mesh:0 },0,3),
            row(data::Kind::Node,8,1),row(data::Kind::Scene,1,0),row(data::Kind::Node,8,1)]);
        let source = Source::new(Path::new("project"), "model.glb", 1, None);
        let mut state = TreeState { selected:Some(source.clone()), complete:Some((source.clone(),Ok(tree))), ..default() };
        let mut pick = GlbTreeSelection::default();
        let path = source.absolute;
        let node = ContentItem { kind:feathrise_editor_animation_model::data::ContentKind::Node, id:8 };
        pick.select(path.clone(),Some(node),false,false,false);
        state.selected_rows = Arc::new(vec![3,4]);
        state.project_rows(&mut pick,false);
        assert!(pick.contains(&path,node) && !pick.has_items());
        assert!(pick.frozen_spans(&path).is_empty() && !pick.only_kind(node.kind));
        assert!(!pick.retain_verified_primary(None), "刷新目录不能让无法交付的混选退化成末行节点");
        assert!(pick.path.is_none() && pick.frozen_spans(&path).is_empty());
        pick.select(path.clone(),Some(node),false,false,false);
        state.selected_rows = Arc::new(vec![4,6]);
        state.project_rows(&mut pick,false);
        assert_eq!(pick.visible_count(), Some(1));
        assert!(pick.only_kind(node.kind) && pick.single_item() == Some(node));
    }

    #[test]
    fn glb_range_selects_visible_rows_and_keeps_queued_ctrl_toggles() {
        use crate::ui::gltf_browser::{MAX_GLTF_ENTRY_ROWS_PER_FRAME, MAX_GLTF_ENTRY_STRING_BYTES_PER_FRAME, TreeModifiers};

        let count = MAX_GLTF_ENTRY_STRING_BYTES_PER_FRAME / std::mem::size_of::<usize>() + 32;
        let rows = (0..count).map(|index| data::Row {
            kind: if index == 0 { data::Kind::Scene } else { data::Kind::Node },
            index, name: default(), depth: if index == 2 { 2 } else { usize::from(index != 0) },
        }).collect();
        let mut tree = test_tree(rows);
        assert!(tree.toggle(1));
        let source = Source::new(Path::new("project"), "model.glb", 1, None);
        let mut state = TreeState { selected: Some(source.clone()), complete: Some((source, Ok(tree))), ..default() };
        state.select_rows(1, 0, TreeModifiers::default());
        state.select_rows(count - 2, count - 4, TreeModifiers { range: true, ..default() });
        assert_eq!(state.selected_rows.as_slice(), &[1]);
        for _ in 0..count.div_ceil(MAX_GLTF_ENTRY_ROWS_PER_FRAME) { state.advance_selection(); }
        assert_eq!(state.selected_rows.len(), count - 3);
        assert_eq!(state.selected_row, Some(count - 2));
        assert!(state.selected_rows.binary_search(&2).is_err(), "折叠的行不在连选范围内");

        let frozen = state.selected_rows.clone();
        let ctrl = TreeModifiers { toggle: true, ..default() };
        state.select_rows(1, 0, ctrl);
        state.select_rows(count - 1, count - 3, ctrl);
        state.select_rows(3, 1, ctrl);
        for _ in 0..6 { state.advance_selection(); }
        assert!(state.pending_selection.is_none() && state.queued_toggles.is_empty());
        assert_eq!(state.selected_rows.first(), Some(&4));
        assert_eq!(state.selected_rows.last(), Some(&(count - 1)));
        assert_eq!(frozen.first(), Some(&1), "右键菜单冻结的旧选集保持原样");
    }

    #[test]
    fn glb_tree_selection_restores_matching_properties_and_preserves_weight_and_animation_picks() {
        use bevy::ecs::system::RunSystemOnce;
        let path = "models/A.glb";
        let documents = DocumentState::default();
        let root = documents.asset_root().to_owned();
        let mut browser = EditorGltfBrowserState::default();
        let document = |joint: &str, x: f32| serde_json::json!({
            "scenes":[{"nodes":[0]}], "nodes":[{"name":"模型","mesh":0,"skin":0,"children":[1]},{"name":joint,"translation":[x,0,0]}],
            "meshes":[{"primitives":[]}], "skins":[{"joints":[1]}],
        });
        // 正式缓存只授权当前动画草稿对应的目录，磁盘目录不能替草稿领取属性写入权。
        let session = Session::new(test_document());
        let draft = session.document.clone();
        let load = |cache: &mut EditorGltfBrowserState, json| cache.load_test_directory(&root, path, json, Some(&draft));
        let directory = load(&mut browser, document("骨骼", 0.0));
        assert!(browser.ready_index(path, None).is_none());
        let source = Source::new(&root, path, 7, Some(&directory));
        let rows = data::Tree::new(directory, &AtomicBool::new(false)).unwrap();
        let tree = TreeState { last_central_glb: Some(4), selected: Some(source.clone()),
            complete: Some((source, Ok(rows))), revision: 5, ..default() };
        let media = AssetPreviewWorkspace { expanded: Some(ExpandedAssetPreview {
            id: 4, path: path.into(), return_tab: PresetWorkspaceTab::Scene,
            view: default(), image: default(), framed: true, target: default(),
            audio_position: 0.0,
        }), ..default() };
        let preview = AssetPreviewState { selected_path: Some(path.into()), selected_tab: Some(4),
            model: Some(AssetPreviewModelSession::new(7, Handle::default())), ..default() };
        let mut animation = AnimationEditorState::default();
        animation.active = Some(root.join(path));
        animation.visible = true;
        animation.sessions.insert(root.join(path), session);
        assert!(animation.select_current_clip() && animation.enter_animation_edit());
        animation.current_mut().unwrap().select_node(0);

        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default(), ScenePlugin, TextPlugin))
            .init_asset::<bevy::world_serialization::WorldAsset>()
            .init_asset::<Image>()
            .init_resource::<SceneEditorState>()
            .init_resource::<SceneEditorSidebarState>()
            .init_resource::<SceneEditorNumericScrubMouseGuard>()
            .init_resource::<PresetWorkspaceState>()
            .init_resource::<EditorAuthoringSession>()
            .insert_resource(browser)
            .init_resource::<GlbTreeSelection>()
            .init_resource::<SelectedPlacementViewportState>()
            .init_resource::<EditorViewportSelectionState>()
            .init_resource::<LayerCandidateState>()
            .init_resource::<Picks>()
            .add_message::<super::super::weights::TreePick>()
            .insert_resource(feathrise_editor_scene_tree::asset_projection_for_test())
            .insert_resource(documents).insert_resource(tree).insert_resource(media)
            .insert_resource(preview).insert_resource(animation)
            .configure_sets(Update, (SceneEditorSystemSet::Input, SceneEditorSystemSet::Tasks).chain())
            .add_systems(Update, handle_gltf_browser_input.in_set(SceneEditorSystemSet::Input))
            .add_systems(Update, collect_picks.after(weight_row_input).in_set(SceneEditorSystemSet::Input));
        install(&mut app); // 使用正式安装顺序，验证配置页选骨与公共树分派同帧衔接。
        app.world_mut().resource_mut::<SceneEditorState>().open = true;
        app.world_mut().resource_mut::<PresetWorkspaceState>().active_tab = PresetWorkspaceTab::AssetPreview;
        let mut sidebar = app.world_mut().resource_mut::<SceneEditorSidebarState>();
        sidebar.navigator = EditorNavigatorTab::SceneTree;
        sidebar.scene_tree.compact = false; // 下方会按完整目录的行号依次点击网格、蒙皮和骨骼。
        // 有内嵌动作的模型只有打开时间轴才交给动画预览，切右栏本身不能增减眼睛。
        app.world_mut().resource_mut::<AssetPreviewState>().model.as_mut().unwrap().scene_mesh_count = 1;
        let check_eyes = |app: &mut App, available| {
            for tab in [EditorRightSidebarTab::Tools, EditorRightSidebarTab::Assets] {
                app.world_mut().resource_mut::<SceneEditorSidebarState>().right = tab;
                assert_eq!(app.world_mut().run_system_once(|tree: TreeView| tree.eye_source().is_some()).unwrap(), available);
            }
        };
        check_eyes(&mut app, false);
        let mut animation = app.world_mut().resource_mut::<AnimationEditorState>();
        assert!(animation.close_animation_timeline());
        check_eyes(&mut app, true);
        let mut animation = app.world_mut().resource_mut::<AnimationEditorState>();
        assert!(animation.select_current_clip() && animation.enter_animation_edit());
        animation.current_mut().unwrap().select_node(0);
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

        let presented = |app: &mut App| {
            app.world_mut().run_system_once(|view: TreeView, editor: Res<SceneEditorState>| {
                (view.len(), view.root_selected(&editor), (0..view.len()).filter(|&i| view.row(i).is_some_and(|row| row.selected)).count())
            }).unwrap()
        };
        let weight_joint = |app: &mut App| app.world_mut().run_system_once(|pick: PoseWeightSelection, animation: Res<AnimationEditorState>| {
            pick.joint(&animation)
        }).unwrap();
        app.world_mut().resource_mut::<SceneEditorState>().selected_asset = Some(path.into());
        assert_eq!(presented(&mut app), (4, true, 0), "动画会话虽有初始骨骼，树中只高亮正在检查的文件");
        assert_eq!(weight_joint(&mut app), None);
        app.world_mut().resource_mut::<SceneEditorState>().selected_asset = Some("models/B.glb".into());
        app.world_mut().resource_mut::<SceneEditorSidebarState>().reveal_asset_properties();
        click(&mut app, 5, 1);
        assert_eq!(app.world().resource::<SceneEditorState>().selected_asset.as_deref(), Some(path));
        assert_eq!(app.world().resource::<TreeState>().selected_row, Some(1));
        assert_eq!(app.world().resource::<GlbTreeSelection>().properties.as_ref().unwrap().name, "模型");
        let inspected = |app: &mut App| app.world_mut().run_system_once(
            |tree: TreeView, editor: Res<SceneEditorState>| tree.inspected_node(&editor).map(|(binding, node)| (binding.tab, node))
        ).unwrap();
        assert_eq!(inspected(&mut app), Some((4, 0)), "属性编辑绑定当前标签和节点号");

        app.world_mut().resource_mut::<SceneEditorSidebarState>().right = EditorRightSidebarTab::SceneConfig;
        assert_eq!(inspected(&mut app), None, "离开属性页后旧字段不能再写入文件");
        click(&mut app, 5, 4);
        assert_eq!(app.world().resource::<SceneEditorSidebarState>().right, EditorRightSidebarTab::Assets);
        assert_eq!(app.world().resource::<AnimationEditorState>().current().unwrap().selected_node, Some(1));
        let pick = app.world().resource::<GlbTreeSelection>();
        assert_eq!(pick.frozen_spans_in(&root.join(path), &draft).len(), 1);
        assert!(pick.frozen_spans_in(&root.join(path), &(*draft).clone()).is_empty(),
            "新草稿先于目录到达时，同路径同编号也不能认领旧树单选");
        assert_eq!(weight_joint(&mut app), Some(1), "修权直接使用当前角色树的骨骼编号");

        let draft = {
            use feathrise_editor_animation_model::types::PoseProperty;
            let mut animation = app.world_mut().resource_mut::<AnimationEditorState>();
            let session = animation.current_mut().unwrap();
            session.position = 0.25;
            for node in [0, 1] { session.set_pose(node, Transform::from_xyz(1., 0., 0.), PoseProperty::Translation); }
            session.pose.clone()
        };
        for raw in [2, 3, usize::MAX] {
            click(&mut app, 5, 4);
            assert_eq!(app.world().resource::<AnimationEditorState>().current().unwrap().selected_node, Some(1));
            if raw == usize::MAX { app.world_mut().entity_mut(row).insert(SceneTreeRootRow); }
            click(&mut app, 5, raw);
            assert_eq!(inspected(&mut app), None, "数据行和文件根不能接管节点变换");
            let session = app.world().resource::<AnimationEditorState>().current().unwrap();
            assert_eq!((session.selected_node, session.channel, session.key), (None, None, None), "数据行与文件根必须撤下前一骨骼的可写目标");
            assert!(session.pose == draft && session.clip == 0 && session.position == 0.25, "查看数据行保留当前帧的整组临时姿势");
            assert_eq!(weight_joint(&mut app), None);
            app.world_mut().entity_mut(row).remove::<SceneTreeRootRow>();
        }
        click(&mut app, 5, 1);
        assert_eq!(app.world().resource::<AnimationEditorState>().current().unwrap().selected_node, Some(0));

        app.world_mut().resource_mut::<SceneEditorSidebarState>().right = EditorRightSidebarTab::Weights;
        for (raw, pick) in [(2, super::super::weights::TreePick::Mesh { node: 0, mesh: 0, primitive: None }),
            (3, super::super::weights::TreePick::Skin { node: 0, skin: 0 }), (4, super::super::weights::TreePick::Joint(1))] {
            click(&mut app, 5, raw);
            assert_eq!(app.world().resource::<SceneEditorSidebarState>().right, EditorRightSidebarTab::Weights);
            assert_eq!(app.world().resource::<Picks>().0.last(), Some(&pick));
        }

        app.world_mut().resource_mut::<SceneEditorState>().selected_asset = Some("models/B.glb".into());
        app.world_mut().resource_mut::<SceneEditorSidebarState>().right = EditorRightSidebarTab::SceneConfig;
        click(&mut app, 4, 1); // 换绑前的迟到行不得带回过期属性。
        assert_eq!(app.world().resource::<SceneEditorState>().selected_asset.as_deref(), Some("models/B.glb"));
        assert_eq!(app.world().resource::<SceneEditorSidebarState>().right, EditorRightSidebarTab::SceneConfig);

        click(&mut app, 5, 4);
        load(&mut app.world_mut().resource_mut::<EditorGltfBrowserState>(), document("骨骼", 3.0));
        let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            app.update();
            assert_eq!(presented(&mut app).0, 4, "新目录尚在后台时保留上一份完整的可见树");
            let pick = app.world().resource::<GlbTreeSelection>();
            assert_eq!(pick.item, Some(ContentItem { kind: ContentKind::Node, id: 1 }));
            if app.world().resource::<TreeState>().result().is_some() && matches!(pick.properties.as_ref().and_then(|p| p.local),
                Some(feathrise_editor_animation_model::request::GlbNodeTransform::Trs(t)) if t.translation.x == 3.) { break; }
            assert!(std::time::Instant::now() < until, "应从新目录读取当前所选骨骼的姿态");
            std::thread::yield_now();
        }
        app.world_mut().resource_mut::<AssetPreviewState>().model = None;
        app.update();
        assert_eq!(presented(&mut app), (4, false, 1));
        app.world_mut().resource_mut::<AssetPreviewState>().model = Some(AssetPreviewModelSession::new(8, Handle::default()));
        app.update();
        let rebound = app.world().resource::<TreeState>();
        assert!(rebound.work.is_none(), "只换模型实例时立即沿用同一文件目录和已选骨骼");
        assert_eq!(rebound.focus_target(&root, path, 8, 4), Some(FocusTarget::Node(1)));
        load(&mut app.world_mut().resource_mut::<EditorGltfBrowserState>(), document("不同骨骼", 0.0));
        app.update();
        assert!(app.world().resource::<GlbTreeSelection>().item.is_none(), "相同行号的其他对象不能冒用先前的选择");
        app.world_mut().resource_mut::<AssetPreviewState>().model = None;
        app.update();
        assert_eq!(presented(&mut app), (4, true, 0), "同一文件暂时卸下模型也保留目录与唯一文件高亮");

        let mut with_clip = document("不同骨骼", 0.0);
        with_clip["animations"] = serde_json::json!([{"name":"转身"}]);
        app.world_mut().resource_mut::<AssetPreviewState>().model = Some(AssetPreviewModelSession::new(9, Handle::default()));
        load(&mut app.world_mut().resource_mut::<EditorGltfBrowserState>(), with_clip.clone());
        let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            app.update();
            if app.world().resource::<TreeState>().result().is_some() { break; }
            assert!(std::time::Instant::now() < until);
            std::thread::yield_now();
        }
        let revision = app.world().resource::<TreeState>().revision;
        click(&mut app, revision, 0);
        with_clip["animations"][0]["channels"] = serde_json::json!([{"target":{"node":1}}]);
        load(&mut app.world_mut().resource_mut::<EditorGltfBrowserState>(), with_clip);
        app.update();
        let pick = app.world().resource::<GlbTreeSelection>();
        assert_eq!(pick.item, Some(ContentItem { kind: ContentKind::Animation, id: 0 }));
        assert!(pick.properties.as_ref().unwrap().fields.contains(&("通道", "1 条".into())), "换代后仍检查所选动画并采用其新属性");

        // 外部动作源节点 0 映射到角色节点 1。画布/时间轴选骨和结束修权应恢复同一行。
        use feathrise_editor_animation_model::{request::{PreviewRigAnimation, RigPreviewRequest}, types::{BindingIdentity, EmbeddedNodeIndex}};
        let motion = root.join("motions/turn.glb");
        let (source, mapping) = feathrise_editor_animation::test_support::reordered_hip_binding();
        let (revision, request) = {
            let mut animation = app.world_mut().resource_mut::<AnimationEditorState>();
            animation.sessions.insert(motion.clone(), Session::new(source));
            animation.rig_preview = Some(RigPreviewRequest { ticket: 12, source: motion.clone(), ready: true, failed: false,
                request: PreviewRigAnimation { model_path: path.into(), animation_path: "motions/turn.glb".into(), clip_index: 0,
                    host_path: path.into(), host_generation: 9, host_tab: 4, asset_root: root, recheck_source: false } });
            animation.current_mut().unwrap().select_node(0);
            (animation.source_revision(), animation.model_binding_revision)
        };
        let restore = |app: &mut App| app.world_mut().run_system_once(|mut pick: PoseWeightSelection, animation: Res<AnimationEditorState>| {
            pick.restore(&animation);
        }).unwrap();
        restore(&mut app);
        app.update();
        assert_eq!(weight_joint(&mut app), None, "尚无角色绑定时保留选骨请求，不能把源节点 0 当作角色节点");
        let joint = app.world_mut().spawn(EmbeddedNodeIndex(1)).id();
        let mut binding = super::super::animation::WeightBinding {
            identity: Some(BindingIdentity { source: motion, revision, request, model: path.into(), retarget: true, target: None, embedded_generation: None }),
            active: true, mapping: Some(mapping), ..default()
        };
        binding.banks[0].root = Some(joint);
        binding.banks[0].nodes.insert(0, joint);
        for bank in &mut binding.banks { bank.scanned = true; }
        app.insert_resource(binding).insert_resource(super::super::animation::AnimationPreviewRuntime {
            in_place_hidden_scene: Some(Entity::PLACEHOLDER), ..default()
        });
        app.update();
        assert_eq!(weight_joint(&mut app), Some(1));
        assert_eq!(app.world().resource::<GlbTreeSelection>().properties.as_ref().unwrap().name, "不同骨骼");
        restore(&mut app);
        app.world_mut().resource_mut::<AnimationEditorState>().rig_preview.as_mut().unwrap().request.clip_index += 1;
        app.update();
        assert_eq!(weight_joint(&mut app), None, "过期的选骨请求不得改变新动作的树选区");
    }
}
