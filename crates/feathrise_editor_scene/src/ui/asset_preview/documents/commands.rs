//! 中央界面、动画状态机和剧情演出共用文档保存和历史，命令按当前文件身份发出。

mod text;
pub(super) use text::{DocumentShortcuts, NativeText};

use super::{components::{DocumentAction, SharedDocumentTarget, TextTarget}, resources::DocumentState, types::{Document, UiDocumentCommandStatus}, ui_layout::UiLayouts};
use super::super::{AnimationEditorState, AssetPreviewState, AssetPreviewWorkspace, gltf_tree::TreeItemBinding};
use crate::{components::SceneEditorActionButton, types::EditorAction};
use crate::ui::sidebars::{EditorRightSidebarTab, SceneEditorSidebarState};
use feathrise_editor_core::{PresetWorkspaceTab, PresetWorkspaceState};
use bevy::{ecs::system::SystemParam, prelude::*};
use super::animation_controller::ControllerActivity;
use crate::{authoring::EditorAuthoringSession, resources::SceneEditorState, ui::asset_preview::weights::WeightCommands};
use crate::authoring::mesh_edit::MeshEditState;
use feathrise_editor_ui::{EditorButtonClick, workspace_tabs::WorkspaceTabButton};
use feathrise_editor_documents_model::history::components::HistoryAction;
use feathrise_editor_animation_model::{
    host::AnimationHost, media::AssetPreviewContent,
    resources::{AnimationDocumentVersion, PendingAction, Session},
};
use std::path::Path;

impl TextTarget {
    pub(super) fn of(docs: &DocumentState) -> Option<TextTarget> {
        let doc = docs.current()?;
        Some(TextTarget {
            key: doc.source_key(),
            revision: doc.revision,
            tab: docs.active_tab_id(),
            mode: doc.mode,
        })
    }
}

pub(crate) fn ui_layout_command_status(docs: &DocumentState, layouts: Option<&UiLayouts>) -> Option<super::types::UiDocumentCommandStatus> {
    if !docs.ui_layout_in_center() { return None; }
    let doc = docs.current().unwrap();
    Some(super::types::UiDocumentCommandStatus {
        mesh_confirming: false,
        source_changed: false,
        dirty: doc.dirty(),
        undo: doc.history.can_undo(),
        redo: doc.history.can_redo(),
        saving: docs.io.is_some() || docs.pending_load.is_some(),
        blocked: if !docs.visible {
            Some("文档尚未显示")
        } else if docs.file_change_pending(&doc.path) || docs.is_loading(&doc.path) {
            Some("文件整理或重新载入尚未完成")
        } else if layouts.is_some_and(|layouts| layouts.edit_pending_for(&doc.path, doc.generation)) {
            Some("正在采用上一笔界面编辑")
        } else {
            None
        },
    })
}

impl SharedDocumentTarget {
    pub(super) fn matches_scene(&self, id: &feathrise_scene_content::SceneId, revision: u64) -> bool {
        self.scene.as_ref().is_some_and(|(bound, rev)| bound == id && *rev == revision)
    }

    pub(super) fn matches_text(&self, documents: &DocumentState) -> bool {
        self.text.as_ref().is_some_and(|target| target.matches(documents))
    }
}

/// 顶栏和正文共用手势换代。稳定帧只比较借用的身份，不复制路径或场景名，也不遍历工作区标签。
pub(super) fn bind(
    mut commands: Commands,
    documents: DocumentCommands,
    session: Option<Res<EditorAuthoringSession>>,
    weights: WeightCommands,
    mut header: Local<SharedDocumentTarget>,
    mut native: Local<SharedDocumentTarget>,
    mut buttons: Query<
        (Entity, AnyOf<(&SceneEditorActionButton, &DocumentAction, &HistoryAction)>,
            &mut EditorButtonClick, Option<&mut SharedDocumentTarget>),
        (Without<WorkspaceTabButton>, Without<super::rules::AuthorButton>),
    >,
) {
    if let Some(changed) = documents.changed_binding(&header, session.as_deref(), &weights) {
        *header = changed;
    }
    if let Some(docs) = documents.documents.as_deref().filter(|docs| docs.visible) {
        if !native.matches_text(docs) { native.text = TextTarget::of(docs); }
    } else {
        native.text = None;
    }
    for (entity, (shared, local, history), mut click, binding) in &mut buttons {
        let next = if shared.is_some_and(|button| button.0.is_document_command()) {
            &*header
        } else if local == Some(&DocumentAction::Save) || history.is_some() {
            &*native
        } else {
            continue;
        };
        if let Some(mut binding) = binding {
            if *binding != *next {
                click.invalidate();
                *binding = next.clone();
            }
        } else {
            if next.scene.is_none() && *next != SharedDocumentTarget::default() { click.invalidate(); }
            commands.entity(entity).insert(next.clone());
        }
    }
}

pub(super) fn owns_document(doc: &Document) -> bool {
    super::animation_controller::owns_document(&doc.path, doc.mode) || super::cinematic::is_path(&doc.path)
}

fn current(documents: &DocumentState) -> Option<&Document> {
    documents.current().filter(|doc| super::cinematic::in_scene(documents) || documents.in_center()
        && documents.expanded.as_ref().is_none_or(|tab| tab.path == doc.path)
        && owns_document(doc))
}

fn status(documents: &DocumentState, studio: Option<&ControllerActivity>) -> Option<super::types::UiDocumentCommandStatus> {
    let doc = current(documents)?;
    let saving = documents.io.is_some() || documents.pending_load.is_some();
    // 公共历史和保存保护当前演出的未应用表单及正在采用的编辑。
    let blocked = if doc.has_cinematic_form(&documents.cinematic_forms) {
        Some(super::cinematic::FORM_NOTICE)
    } else {
        (saving || documents.json.exit_pending() || documents.file_change_pending(&doc.path)
            || !super::cinematic::is_path(&doc.path)
                && studio.is_some_and(|studio| studio.task.is_some() || studio.modal_open))
            .then_some("当前文档操作尚未完成")
    };
    Some(super::types::UiDocumentCommandStatus {
        mesh_confirming: false,
        source_changed: false,
        saving,
        blocked,
        dirty: doc.dirty(),
        undo: doc.history.can_undo(),
        redo: doc.history.can_redo(),
    })
}

#[derive(Message)]
pub(crate) struct RequestDocumentCommand {
    action: EditorAction,
    target: CommandTarget,
}

enum CommandTarget {
    Text(TextTarget),
    Glb { owner: GlbOwner, source_revision: u64, version: AnimationDocumentVersion },
}

enum GlbOwner {
    Tab(Option<u64>),
    ConfirmedMesh(TreeItemBinding),
}

impl RequestDocumentCommand {
    /// 确认可能更换整个 GLB。命令绑定实际入栈的版本，工作台换代后拒绝转发。
    pub(crate) fn after_mesh(binding: &TreeItemBinding, source_revision: u64, session: &Session) -> Self {
        Self { action: EditorAction::Save, target: CommandTarget::Glb {
            owner: GlbOwner::ConfirmedMesh(binding.clone()), source_revision,
            version: AnimationDocumentVersion::capture(session),
        } }
    }
}

pub(in crate::ui::asset_preview) fn mesh_owns_document(mesh: &MeshEditState, documents: &DocumentState,
    media: &AssetPreviewWorkspace, tab: PresetWorkspaceTab, preview: &AssetPreviewState, session: &Session) -> bool {
    mesh.file_binding().is_some_and(|binding| binding.matches(documents.asset_root(), media, tab, preview))
        && mesh.owns_file_document(session)
}

/// 顶栏和网格手势结束时都按同一工作台、文件版本与历史游标判断保存资格。
pub(crate) struct GlbCommand<'a> {
    tab: Option<u64>,
    pub(in crate::ui) session: &'a Session,
    pub(in crate::ui) path: &'a Path,
    pub(crate) mesh_owned: bool,
    pub(crate) status: UiDocumentCommandStatus,
}

fn glb_status<'a>(
    documents: &DocumentState, media: &AssetPreviewWorkspace, tab: PresetWorkspaceTab, preview: &AssetPreviewState,
    animation: &'a AnimationEditorState, sidebar: Option<&SceneEditorSidebarState>, host: Option<&AnimationHost>,
    mesh: Option<&MeshEditState>,
) -> Option<GlbCommand<'a>> {
    if sidebar.is_some_and(|sidebar| sidebar.right == EditorRightSidebarTab::Weights) { return None; }
    let animation_target = media.animation_target(tab);
    let source = animation.author_path()?;
    let session = animation.sessions.get(source)?;
    let relative = source.strip_prefix(documents.asset_root()).ok()?;
    let geometry = media.model_tool_target(tab).is_some_and(|(_, path)| Path::new(path) == relative);
    // 工程动作与角色预览同屏时，顶栏写入经过原请求复验的动作源文件。
    let author_source = if let Some(rig) = &animation.rig_preview {
        rig.request.matches(preview, media, tab, documents.asset_root())
    } else {
        matches!(preview.content, AssetPreviewContent::Model { .. }) && preview.external_preview.is_none()
            && preview.selected_path.as_deref().is_some_and(|path| Path::new(path) == relative
                && (animation_target.is_some_and(|(_, target)| target == path) || (tab == PresetWorkspaceTab::Scene
                    // 侧栏选择在切回场景后仍保留。只认时间轴本帧发布的真实悬停，
                    // 独立标签和场景原位工具则始终由上面的文档身份决定。
                    && animation_target.is_none() && animation.wheel_owned
                    && host.is_some_and(|host| host.shared_document_commands && host.sidebar_assets_visible
                        && host.selected_asset.as_deref() == Some(path)))))
    };
    // 后台源的写锁也只约束它自己的保存，不能阻断场景命令。
    if !author_source && !geometry { return None; }
    let pose = session.pose.is_some();
    // 查看修复时仍由当前 GLB 接收命令。不能因动画暂不可写，改去撤销上次集合或材质编辑。
    let previewing_fix = author_source && animation.previewing_quality(source);
    let author = author_source && (animation.editable() || previewing_fix);
    let pending_save = author_source && !session.document.read_only && session.saved_cursor != Some(session.cursor);
    let (dirty, undo, redo) = if author {
        (session.dirty() && !pose, session.cursor > 0 || pose, session.cursor < session.history.len() && !pose)
    } else if geometry {
        // 材质槽和节点结构共用当前 GLB 的历史游标。仅在相邻项确属文件编辑时放行，
        // 避免时间轴关闭后误撤销其他片段的曲线编辑或把命令传给后台场景。
        let file_edit = |action: &PendingAction| session.structure_action(action) || session.material_action(action)
            || session.import_action(action);
        (pending_save || file_edit(&PendingAction::Save), file_edit(&PendingAction::Undo), file_edit(&PendingAction::Redo))
    } else { (pending_save, false, false) };
    let file_blocker = documents.file_writes.write_blocker(source);
    // 独立模型首笔修改前历史为空，仍应让顶栏绑定原标签，避免点击落到场景。
    let editing = mesh.filter(|state| geometry && mesh_owns_document(state, documents, media, tab, preview, session));
    if !author && editing.is_none() && !(geometry && media.scene_tool_active()) && !(dirty || undo || redo) && file_blocker.is_none() { return None; }
    // 当前确认正在用文件槽入栈或释放旧文档时仍可预约保存。其他文件、写盘和已排队的命令保持互斥。
    let confirming_work = editing.is_some_and(MeshEditState::awaiting_file_history)
        && animation.pending.is_none() && animation.pending_model.is_none()
        && animation.saving_source().is_none() && animation.composition_output.is_none()
        && animation.work.as_ref().is_some_and(|work| work.path == source);
    let busy = animation.busy() && !confirming_work || file_blocker.is_some();
    // 磁盘冲突保留原几何历史，不能因此开放结构、材质历史或写盘。动画编辑沿用自己的冲突流程。
    let source_changed = (!author || editing.is_some()) && session.source_changed;
    let undo = undo && (!source_changed || session.conflicted_mesh_history(&PendingAction::Undo));
    let redo = redo && (!source_changed || session.conflicted_mesh_history(&PendingAction::Redo));
    let blocked = if let Some(reason) = file_blocker { Some(reason) }
        else if busy { Some("GLB 文件操作尚未完成") }
        else if previewing_fix || animation.owns_mouse() { Some("请先结束当前动画操作") }
        else if !author && pose { Some("请先插入或还原当前临时姿势") }
        else { None };
    Some(GlbCommand { tab: animation_target.map(|(id, _)| id), session, path: relative, mesh_owned: editing.is_some(),
        status: UiDocumentCommandStatus { dirty, undo, redo, saving: busy, blocked, source_changed,
            mesh_confirming: editing.is_some_and(|mesh| mesh.confirming()) } })
}

/// 全局控件只读当前作者会话，未安装文档插件的场景仍使用原场景命令。
#[derive(SystemParam)]
pub(crate) struct DocumentCommands<'w> {
    pub(in crate::ui) mesh_edit: Option<Res<'w, MeshEditState>>,
    documents: Option<Res<'w, DocumentState>>,
    studio: Option<Res<'w, ControllerActivity>>,
    layouts: Option<Res<'w, UiLayouts>>,
    workspace: Option<Res<'w, PresetWorkspaceState>>,
    text_guard: Option<Res<'w, crate::resources::EditorTextInputGuard>>,
    animation: Option<Res<'w, AnimationEditorState>>,
    media: Option<Res<'w, AssetPreviewWorkspace>>,
    preview: Option<Res<'w, AssetPreviewState>>,
    sidebar: Option<Res<'w, SceneEditorSidebarState>>,
    host: Option<Res<'w, AnimationHost>>,
}

impl DocumentCommands<'_> {
    /// 与顶栏保存共用文档判定。文件键和写入时使用的物理路径可能不同。
    pub(in crate::ui) fn save_key(&self) -> Option<(feathrise_editor_core::save_report::SaveKind, &Path, u64)> {
        use feathrise_editor_core::save_report::SaveKind;
        // 普通文本也走文档的原 Ctrl+S。工具栏的专用命令筛选只包含控制器和演出。
        if let Some(documents) = self.documents.as_deref()
            && (self.cinematic_active() || documents.in_center()
                && self.workspace.as_ref().is_none_or(|tabs| tabs.active_tab == PresetWorkspaceTab::Document))
            && let Some(document) = documents.current()
        {
            return Some((SaveKind::Text, Path::new(&document.path), document.content_revision()));
        }
        self.glb()?;
        // 此处只标识当前来源。草稿和未插键姿态由原分帧盘点的文档版本统一通知。
        let animation = self.animation.as_ref()?;
        Some((SaveKind::Animation, animation.author_path()?, animation.source_revision()))
    }

    pub(in crate::ui) fn changed_binding(
        &self,
        previous: &SharedDocumentTarget,
        session: Option<&EditorAuthoringSession>,
        weights: &WeightCommands,
    ) -> Option<SharedDocumentTarget> {
        let tab = self.workspace.as_ref().map(|workspace| workspace.active_tab);
        let mut target = SharedDocumentTarget::default();
        if let Some(tab @ (PresetWorkspaceTab::Surface(_) | PresetWorkspaceTab::Vegetation(_) | PresetWorkspaceTab::Water(_))) = tab {
            target.preset_tab = Some(tab);
        } else if let Some(documents) = self.text_document() {
            if previous.matches_text(documents) { return None; }
            target.text = TextTarget::of(documents);
        } else if let Some(glb) = self.glb() {
            target.glb = Some((glb.tab, self.animation.as_ref()?.source_revision(), glb.session.cursor));
        } else if let Some(binding) = weights.binding() {
            target.weights = Some(binding);
        } else if tab == Some(PresetWorkspaceTab::Scene) && let Some(session) = session
            && let Some(draft) = &session.draft
        {
            if previous.matches_scene(&draft.scene_id, session.revision) {
                return None;
            }
            target.scene = Some((draft.scene_id.clone(), session.revision));
        }
        (previous != &target).then_some(target)
    }

    pub(in crate::ui) fn has_glb_target(&self) -> bool {
        self.text_document().is_none() && self.glb().is_some()
    }

    fn cinematic_active(&self) -> bool {
        self.workspace.as_ref().is_some_and(|workspace| workspace.active_tab == PresetWorkspaceTab::Scene)
            && self.documents.as_deref().is_some_and(super::cinematic::in_scene)
    }

    fn text_document(&self) -> Option<&DocumentState> {
        let documents = self.documents.as_deref()?;
        let center = self.workspace.as_ref().is_none_or(|workspace| workspace.active_tab == PresetWorkspaceTab::Document);
        (self.cinematic_active() || center && (current(documents).is_some() || documents.ui_layout_in_center()))
            .then_some(documents)
    }

    /// 普通中央正文也可只读查看自己的记录，输入与撤销仍由原生控件接收。
    pub(in crate::ui) fn history_text(&self) -> Option<&Document> {
        if let Some(documents) = self.text_document() {
            return documents.current();
        }
        let documents = self.documents.as_deref()?;
        let doc = documents.current()?;
        (self.workspace.as_ref()?.active_tab == PresetWorkspaceTab::Document
            && documents.in_center() && documents.visible
            && documents.expanded.as_ref().is_none_or(|tab| tab.path == doc.path))
            .then_some(doc)
    }

    pub(in crate::ui) fn local_history_text(&self) -> Option<&Document> {
        self.documents.as_deref().filter(|docs| docs.visible)?.current()
    }

    /// 没有可执行命令的独立模型仍有只读游标。只接受已实际显示的对应文档，不给顶栏新增写权限。
    pub(in crate::ui) fn displayed_glb_history(&self) -> Option<(&str, &Session)> {
        let media = self.media.as_deref()?;
        let path = feathrise_editor_animation_model::media::central_glb(media, self.workspace.as_ref()?.active_tab)?;
        let animation = self.animation.as_deref()?;
        let preview = self.preview.as_deref()?;
        if animation.rig_preview.is_some() || preview.external_preview.is_some() || preview.selected_path.as_deref() != Some(path) {
            return None;
        }
        let session = animation.sessions.get(&self.documents.as_ref()?.asset_root().join(path))?;
        preview.displayed_model_document(&session.document)?;
        Some((path, session))
    }

    pub(in crate::ui) fn status(&self) -> Option<super::types::UiDocumentCommandStatus> {
        self.button_status(false)
    }

    pub(in crate::ui) fn button_status(&self, menu: bool) -> Option<super::types::UiDocumentCommandStatus> {
        let documents = self.documents.as_deref()?;
        let mut status = if self.cinematic_active() {
            status(documents, self.studio.as_deref()).unwrap_or(UiDocumentCommandStatus {
                dirty: false, undo: false, redo: false, saving: false, mesh_confirming: false, source_changed: false,
                blocked: Some("剧情演出尚未载入"),
            })
        } else if self.workspace.as_ref().is_none_or(|workspace| workspace.active_tab == PresetWorkspaceTab::Document) {
            status(documents, self.studio.as_deref())
                .or_else(|| ui_layout_command_status(documents, self.layouts.as_deref()))?
        } else {
            self.glb()?.status
        };
        if !menu && self.text_guard.as_ref().is_some_and(|guard| guard.block_shortcuts) {
            status.blocked = Some("请先确认中文输入或等待粘贴完成");
        }
        Some(status)
    }

    pub(in crate::ui) fn modal_open(&self) -> bool {
        self.studio.as_ref().is_some_and(|studio| studio.modal_open)
    }

    pub(in crate::ui) fn request(&self, action: EditorAction) -> Option<RequestDocumentCommand> {
        if !action.is_document_command()
            || self.status()?.reason(action).is_some() { return None; }
        if let Some(documents) = self.text_document() {
            return Some(RequestDocumentCommand { action, target: CommandTarget::Text(TextTarget::of(documents)?) });
        }
        if let Some(GlbCommand { tab, session, .. }) = self.glb() {
            return Some(RequestDocumentCommand { action,
                target: CommandTarget::Glb { owner: GlbOwner::Tab(tab), source_revision: self.animation.as_ref()?.source_revision(),
                    version: AnimationDocumentVersion::capture(session) } });
        }
        None
    }

    pub(in crate::ui) fn glb(&self) -> Option<GlbCommand<'_>> {
        glb_status(self.documents.as_deref()?, self.media.as_deref()?, self.workspace.as_ref()?.active_tab,
            self.preview.as_deref()?, self.animation.as_deref()?, self.sidebar.as_deref(), self.host.as_deref(),
            self.mesh_edit.as_deref())
    }
}

pub(super) fn receive(
    mut requests: MessageReader<RequestDocumentCommand>,
    mut documents: ResMut<DocumentState>,
    studio: Option<Res<ControllerActivity>>,
    mut editor: ResMut<SceneEditorState>,
    workspace: Option<Res<PresetWorkspaceState>>,
    media: Option<Res<AssetPreviewWorkspace>>,
    preview: Option<Res<AssetPreviewState>>,
    sidebar: Option<Res<SceneEditorSidebarState>>,
    host: Option<Res<AnimationHost>>,
    mut animation: Option<ResMut<AnimationEditorState>>,
    mesh: Option<Res<MeshEditState>>,
    mut native: NativeText,
    guard: Option<Res<crate::resources::EditorTextInputGuard>>,
    replacement: Option<Res<super::search::AssetReplaceState>>,
) {
    for request in requests.read() {
        // 预约保存已经受理，后续关闭或失焦不能取消原命令。仍须复验已采用的文档和文件写入权。
        let confirmed = matches!(request.target, CommandTarget::Glb { owner: GlbOwner::ConfirmedMesh(_), .. });
        if !confirmed && (!editor.open || editor.close_requested || editor.new_scene_dialog_open
            || editor.scene_transition_in_progress || editor.pending_scene_transition.is_some()
            || editor.unsaved_changes_confirmation_open()
            || guard.as_ref().is_some_and(|guard| guard.block_shortcuts))
        {
            continue;
        }
        let target = match &request.target {
            CommandTarget::Text(target) => target,
            CommandTarget::Glb { owner, source_revision, version } => {
                if let (Some(media), Some(workspace), Some(preview), Some(animation)) =
                    (media.as_deref(), workspace.as_deref(), preview.as_deref(), animation.as_deref_mut())
                    && let Some(GlbCommand { tab, session, mut status, .. }) = glb_status(
                        &documents, media, workspace.active_tab, preview, animation, sidebar.as_deref(), host.as_deref(), mesh.as_deref())
                    && !status.mesh_confirming && version.matches(session)
                    && animation.source_revision() == *source_revision
                    && match owner {
                        GlbOwner::Tab(expected) => tab == *expected,
                        GlbOwner::ConfirmedMesh(binding) =>
                            binding.matches(documents.asset_root(), media, workspace.active_tab, preview),
                    }
                {
                    // 同帧退出网格后，GLB 也不能按动画的冲突恢复规则放行网格保存。
                    status.source_changed |= confirmed && session.source_changed;
                    if let Some(reason) = status.reason(request.action) {
                        if confirmed { editor.status = reason.into(); }
                        continue;
                    }
                    // 原动画撤销先还原临时姿势；此时不能移动已提交动作的历史游标。
                    if request.action == EditorAction::Undo && animation.revert_temporary_pose() { continue; }
                    animation.pending = match request.action {
                        EditorAction::Save => Some(PendingAction::Save),
                        EditorAction::Undo => Some(PendingAction::Undo),
                        EditorAction::Redo => Some(PendingAction::Redo),
                        _ => None,
                    };
                } else if confirmed {
                    editor.status = "原 GLB 修改已保留，文件或工作台状态已变化，未执行保存".into();
                }
                continue;
            }
        };
        let tab = workspace.as_ref().map_or(PresetWorkspaceTab::Document, |workspace| workspace.active_tab);
        if !(tab == PresetWorkspaceTab::Document && documents.in_center()
            || super::cinematic::in_scene(&documents) && super::cinematic::active_in_scene(&documents, &editor, tab))
        { continue; }
        if documents.ui_layout_in_center() {
            if !replacement.as_ref().is_some_and(|state| state.preview_visible()) {
                native.apply(&mut documents, target, request.action);
            }
        } else if status(&documents, studio.as_deref()).is_some_and(|status| status.reason(request.action).is_none()) {
            target.apply(&mut documents, request.action, None);
        }
    }
}

pub(crate) fn install(app: &mut App) {
    app.add_message::<RequestDocumentCommand>()
        .add_systems(Update, receive
            .after(crate::authoring::mesh_edit::MeshEditInput)
            .before(feathrise_editor_animation_model::assembly::AnimationSystems::Drive)
            .after(crate::ui::actions::handle_editor_action_buttons)
            .after(crate::ui::actions::handle_editor_shortcuts)
            .before(super::session::sync_selection)
            .in_set(crate::SceneEditorSystemSet::Input));
}

#[cfg(test)]
pub(in crate::ui::asset_preview) fn install_test_controls(app: &mut App) {
    crate::ui::action_availability::install_test_commands(app);
    app.world_mut().resource_mut::<PresetWorkspaceState>().active_tab = PresetWorkspaceTab::Document;
    install(app);
    app.add_systems(Update, bind
        .after(super::session::capture_edits)
        .before(super::interaction::actions)
        .before(crate::ui::actions::handle_editor_action_buttons));
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;

    #[test]
    fn shared_header_expires_pressed_save_when_the_preset_tab_changes() {
        let mut app = App::new();
        app.init_resource::<PresetWorkspaceState>().add_systems(Update, bind);
        app.world_mut().resource_mut::<PresetWorkspaceState>().active_tab = PresetWorkspaceTab::Surface(1);
        let save = app.world_mut().spawn((SceneEditorActionButton(EditorAction::Save), EditorButtonClick::default())).id();
        app.update();

        for next in [
            PresetWorkspaceTab::Surface(2),
            PresetWorkspaceTab::Vegetation(2), // 不同种类的标签可能有相同数字 ID。
            PresetWorkspaceTab::Vegetation(3),
            PresetWorkspaceTab::Water(3),
            PresetWorkspaceTab::Water(4),
            PresetWorkspaceTab::Scene,
        ] {
            app.world_mut().entity_mut(save).insert(EditorButtonClick::triggered());
            app.update();
            assert!(app.world().get::<EditorButtonClick>(save).unwrap().is_clicked());
            app.world_mut().resource_mut::<PresetWorkspaceState>().active_tab = next;
            app.update();
            assert!(!app.world().get::<EditorButtonClick>(save).unwrap().is_clicked());
        }
    }

    #[test]
    fn shared_header_checks_scene_revision_at_binding_and_dispatch() {
        use crate::ui::actions::handle_editor_action_buttons;
        let mut app = crate::ui::action_availability::test_editor_app(true);
        app.add_systems(Update, bind.before(handle_editor_action_buttons));
        app.world_mut().resource_mut::<SceneEditorState>().dirty = true;
        let save = app.world_mut().spawn((
            SceneEditorActionButton(EditorAction::Save), EditorButtonClick::default(),
        )).id();
        app.update();
        app.world_mut().entity_mut(save).insert(EditorButtonClick::triggered());
        app.world_mut().resource_mut::<EditorAuthoringSession>().revision += 1;
        // 用一次独立消费模拟绑定后、按钮执行前恰好采用另一笔作者编辑。
        app.world_mut().run_system_once(handle_editor_action_buttons).unwrap();
        assert!(!app.world().resource::<SceneEditorState>().save_requested);
        app.update();
        assert!(!app.world().get::<EditorButtonClick>(save).unwrap().is_clicked());
        assert!(!app.world().resource::<SceneEditorState>().save_requested);
        app.world_mut().entity_mut(save).insert(EditorButtonClick::triggered());
        app.update();
        assert!(app.world().resource::<SceneEditorState>().save_requested);
    }

    #[test]
    fn sidebar_glb_only_owns_save_while_its_timeline_is_hovered() {
        use feathrise_editor_animation::test_support::set_track_hover;
        use feathrise_editor_ui::UiInteraction;

        let mut app = crate::ui::action_availability::test_editor_app(true);
        app.add_plugins(MinimalPlugins);
        install(&mut app);
        let lane = crate::ui::asset_preview::animation::tests::install_timeline_input_for_tests(&mut app);
        app.world_mut().resource_mut::<SceneEditorState>().dirty = true;
        let mut animation = app.world_mut().resource_mut::<AnimationEditorState>();
        animation.current_mut().unwrap().saved_cursor = None;
        let path = animation.author_path().unwrap().to_owned();
        let save = |app: &mut App| {
            let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            keys.reset_all();
            keys.press(KeyCode::ControlLeft);
            keys.press(KeyCode::KeyS);
            drop(keys);
            app.update();
        };
        save(&mut app);
        assert!(!app.world().resource::<SceneEditorState>().save_requested);
        assert!(matches!(app.world_mut().resource_mut::<AnimationEditorState>().pending.take(), Some(PendingAction::Save)));

        // 场景已在前台，右侧属性仍显示同一份脏 GLB。离开时间轴无需再点一次场景对象。
        set_track_hover(&mut app, lane, false);
        *app.world_mut().get_mut::<UiInteraction>(lane).unwrap() = UiInteraction::None;
        save(&mut app);
        assert!(app.world().resource::<SceneEditorState>().save_requested);
        assert!(app.world().resource::<AnimationEditorState>().pending.is_none());
        let no_glb = |commands: DocumentCommands| commands.save_key().is_none();
        assert!(app.world_mut().run_system_once(no_glb).unwrap());
        app.world_mut().resource_mut::<DocumentState>().file_writes.add(1, 1,
            [feathrise_editor_project_browser_model::file_operations::FileSources::from(vec![path])], 0);
        assert!(app.world_mut().run_system_once(no_glb).unwrap());
    }

    #[test]
    fn glb_header_history_stays_with_active_author_source() {
        use crate::ui::action_availability::EditorActionInputs;
        use feathrise_editor_animation_model::{
            data::tests::test_document,
            media::{AssetPreviewModelSession, AssetPreviewPhase, ExpandedAssetPreview},
            request::{PreviewRigAnimation, RigPreviewRequest},
            resources::Edit,
        };
        for rigged in [false, true] {
            let fixture = super::super::tests::Fixture::new();
            let model = "model.glb";
            let motion = if rigged { "motion.glb" } else { model };
            let source = fixture.root.join(motion);
            let mut session = Session::new(test_document());
            session.history.push(Edit::Interpolation { clip: 0, channel: 0, before: "STEP".into(), after: "LINEAR".into() });
            session.cursor = 1;
            let mut animation = AnimationEditorState::default();
            animation.active = Some(fixture.root.join(model));
            animation.sessions.insert(source.clone(), session);
            if rigged {
                animation.rig_preview = Some(RigPreviewRequest { ticket: 1, source: source.clone(), ready: true, failed: false,
                    request: PreviewRigAnimation { model_path: model.into(), animation_path: motion.into(), clip_index: 0,
                        host_path: model.into(), host_generation: 7, host_tab: 42, asset_root: fixture.root.clone(), recheck_source: false } });
            }
            assert!(animation.select_current_clip() && animation.enter_animation_edit());
            let mut app = crate::ui::action_availability::test_editor_app(true);
            app.insert_resource(DocumentState { root: fixture.root.clone(), ..default() })
                .insert_resource(AssetPreviewWorkspace { expanded: Some(ExpandedAssetPreview { id: 42, path: model.into(),
                    return_tab: PresetWorkspaceTab::Scene, view: default(), image: default(),
                    framed: false, target: default(), audio_position: 0.0 }), ..default() })
                .insert_resource(AssetPreviewState { selected_path: Some(model.into()),
                    content: AssetPreviewContent::Model { handle: default(), root: Entity::PLACEHOLDER, phase: AssetPreviewPhase::Ready },
                    model: Some(AssetPreviewModelSession::new(7, default())), ..default() })
                .insert_resource(animation)
                .add_systems(Update, bind.before(crate::ui::actions::handle_editor_action_buttons));
            app.world_mut().resource_mut::<PresetWorkspaceState>().active_tab = PresetWorkspaceTab::AssetPreview;
            install(&mut app);
            let undo = app.world_mut().spawn((SceneEditorActionButton(EditorAction::Undo), EditorButtonClick::default())).id();
            let save = app.world_mut().spawn((SceneEditorActionButton(EditorAction::Save), EditorButtonClick::default())).id();
            app.update();
            let shown = app.world_mut().run_system_once(|inputs: EditorActionInputs, editor: Res<SceneEditorState>| {
                let history = inputs.history(&inputs.snapshot(&editor, None)).unwrap();
                (history.title().to_owned(), history.cursor, history.saved())
            }).unwrap();
            assert_eq!(shown, (motion.to_owned(), 1, Some(0)));
            app.world_mut().entity_mut(undo).insert(EditorButtonClick::triggered());
            app.update();
            {
                let mut animation = app.world_mut().resource_mut::<AnimationEditorState>();
                assert!(matches!(animation.pending.take(), Some(PendingAction::Undo)));
                assert_eq!(animation.author_path(), Some(source.as_path()));
                animation.timeline_document_command = Some((animation.source_revision(), feathrise_editor_core::EditorShortcutAction::Undo));
            }
            // 工程动作的源与画布文件可以不同，时间轴交回的命令仍受源文件写锁约束。
            app.world_mut().resource_mut::<DocumentState>().file_writes.add(1, 1,
                [feathrise_editor_project_browser_model::file_operations::FileSources::from(vec![source.clone()])], 0);
            app.update();
            assert!(app.world().resource::<AnimationEditorState>().pending.is_none());
            app.world_mut().resource_mut::<DocumentState>().file_writes = default();
            {
                let mut animation = app.world_mut().resource_mut::<AnimationEditorState>();
                animation.timeline_document_command = None;
                animation.current_mut().unwrap().cursor = 0;
            }
            let press = |app: &mut App, key| {
                let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
                keys.reset_all();
                keys.press(KeyCode::ControlLeft);
                keys.press(key);
                drop(keys);
                app.update();
                app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
            };
            press(&mut app, KeyCode::KeyY);
            {
                let mut animation = app.world_mut().resource_mut::<AnimationEditorState>();
                assert!(matches!(animation.pending.take(), Some(PendingAction::Redo)));
                animation.current_mut().unwrap().cursor = 1;
            }
            if !rigged {
                use feathrise_editor_animation_model::resources::QualityPreview;
                let mut animation = app.world_mut().resource_mut::<AnimationEditorState>();
                let before = animation.document_snapshot().unwrap();
                animation.quality = feathrise_editor_animation_model::resources::QualityReport::new(&animation);
                animation.quality_preview = Some(QualityPreview {
                    index: 0, binding: 0, draft: default(), published: true,
                });
                drop(animation);
                for key in [KeyCode::KeyZ, KeyCode::KeyY, KeyCode::KeyS] {
                    press(&mut app, key);
                    let state = app.world().resource::<AnimationEditorState>();
                    assert!(state.pending.is_none() && state.current().unwrap().cursor == 1);
                    assert!(std::sync::Arc::ptr_eq(&before, &state.document_snapshot().unwrap()));
                    let editor = app.world().resource::<SceneEditorState>();
                    assert!(!editor.undo_requested && !editor.redo_requested && !editor.save_requested);
                }
                app.world_mut().resource_mut::<AnimationEditorState>().quality_preview = None;
            }
            app.world_mut().resource_mut::<AnimationEditorState>().exit_animation_edit();
            press(&mut app, KeyCode::KeyS);
            assert!(matches!(app.world_mut().resource_mut::<AnimationEditorState>().pending.take(), Some(PendingAction::Save)));

            // 同一标签重新采用动作源时，已经发出的命令和仍在按钮上的旧点击都失效。
            let stale = app.world_mut().run_system_once(|commands: DocumentCommands| commands.request(EditorAction::Save))
                .unwrap().unwrap();
            app.world_mut().entity_mut(save).insert(EditorButtonClick::triggered());
            app.world_mut().resource_mut::<AnimationEditorState>().source_revision += 1;
            app.world_mut().write_message(stale);
            app.update();
            assert!(app.world().resource::<AnimationEditorState>().pending.is_none());
            assert!(!app.world().get::<EditorButtonClick>(save).unwrap().is_clicked());
            let editor = app.world().resource::<SceneEditorState>();
            assert!(!editor.save_requested && !editor.undo_requested && !editor.redo_requested);

            if !rigged {
                use feathrise_editor_animation_model::data::{MaterialSlot, tests::test_scene};
                let document = test_scene(&serde_json::json!({
                    "asset":{"version":"2.0"}, "scenes":[{"nodes":[0]}], "nodes":[{"mesh":0}],
                    "meshes":[{"primitives":[{"attributes":{}, "material":0}]}], "materials":[{},{}]
                }));
                let change = document.plan_material(MaterialSlot { node: 0, primitive: 0 }, 1).unwrap();
                let mut session = Session::new(document);
                session.history.push(Edit::MaterialSlot(change));
                session.cursor = 1;
                app.world_mut().resource_mut::<AnimationEditorState>().sessions.insert(source, session);
                app.update();
                app.world_mut().entity_mut(undo).insert(EditorButtonClick::triggered());
                app.update();
                let mut animation = app.world_mut().resource_mut::<AnimationEditorState>();
                assert!(!animation.editable() && matches!(animation.pending.take(), Some(PendingAction::Undo)),
                    "无动画 GLB 的材质槽也应使用顶栏历史");
                animation.current_mut().unwrap().cursor = 0;
                drop(animation);
                press(&mut app, KeyCode::KeyY);
                assert!(matches!(app.world_mut().resource_mut::<AnimationEditorState>().pending.take(), Some(PendingAction::Redo)));
            }
        }
    }

    #[test]
    fn central_controller_shortcut_precedes_the_visible_domain_tool() {
        use crate::ui::sidebars::{EditorLeftSidebarTab, EditorRightSidebarTab, SceneEditorSidebarState};
        use feathrise_editor_core::{PresetWorkspaceTab, PresetWorkspaceState};
        let fixture = super::super::tests::Fixture::new();
        let path = "按键.animation_controller.json";
        std::fs::write(fixture.root.join(path), "{}").unwrap();
        let mut doc = fixture.document_at(path);
        doc.mode = super::super::types::ViewMode::Preview;
        doc.edit("{\"changed\":true}");
        // 复用正式按钮/键盘夹具，验证空世界中央文档与仍打开的领域工具之间的优先级。
        let mut app = crate::ui::action_availability::test_editor_app(false);
        app.insert_resource(DocumentState { root: fixture.root.clone(), active: Some(path.into()),
            central_active: true, visible: true, documents: vec![doc], ..default() })
            .insert_resource(crate::game_authoring::DomainToolLabels([("fixture.tool", "插件工具".into())].into()))
            .init_resource::<SceneEditorSidebarState>();
        app.world_mut().resource_mut::<PresetWorkspaceState>().active_tab = PresetWorkspaceTab::Document;
        {
            let mut sidebar = app.world_mut().resource_mut::<SceneEditorSidebarState>();
            sidebar.left = EditorLeftSidebarTab::Domain("fixture.tool");
            sidebar.right = EditorRightSidebarTab::Tools;
            assert!(sidebar.tool_page_visible(sidebar.left));
        }
        install(&mut app);
        let mut keyboard = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keyboard.press(KeyCode::ControlLeft);
        keyboard.press(KeyCode::KeyZ);
        drop(keyboard);
        app.update();
        assert_eq!(app.world().resource::<DocumentState>().current().unwrap().source_text(), "{}");
        assert!(!app.world().resource::<SceneEditorState>().undo_requested);
    }

    #[test]
    fn controller_state_edits_reach_global_undo_redo_and_save() {
        use feathrise_editor_animation_controller::testing::{self, settled, wait};
        use feathrise_editor_document_session::testing::{drive_tasks, json};
        use feathrise_editor_documents_model::session::DocumentStage;
        use feathrise_scene_facade::character_animation::ControllerDefinition;

        let fixture = super::super::tests::Fixture::new();
        let path = "角色.animation_controller.json";
        fixture.write_at(path, serde_json::to_vec_pretty(&ControllerDefinition::empty()).unwrap());
        let doc = fixture.document_at(path);
        let original = doc.source.clone();
        let mut app = App::new();
        testing::install(&mut app, fixture.root.clone(), doc);
        app.insert_resource(SceneEditorState { open: true, ..default() })
            .insert_resource(feathrise_editor_documents::content_operations())
            .add_systems(Update, (drive_tasks, json::drive).chain()
                .in_set(DocumentStage::Drive).in_set(crate::SceneEditorSystemSet::Tasks));
        install(&mut app);
        wait(&mut app, settled);
        let id = testing::create_state(&mut app, "待机");
        let source = |app: &App| app.world().resource::<DocumentState>().current().unwrap().source.clone();
        let edited = source(&app);
        assert_ne!(edited, original);
        // 在场景边界真实发出并消费顶栏命令，防止控制器独立后误改隐藏场景。
        let global = |app: &mut App, action| {
            let request = app.world_mut().run_system_once(move |commands: DocumentCommands| {
                commands.request(action).expect("当前控制器应接受顶栏命令")
            }).unwrap();
            app.world_mut().write_message(request);
            wait(app, settled);
            let editor = app.world().resource::<SceneEditorState>();
            assert!(!editor.save_requested && !editor.undo_requested && !editor.redo_requested);
        };
        global(&mut app, EditorAction::Undo);
        assert_eq!(source(&app), original);
        global(&mut app, EditorAction::Redo);
        assert_eq!(source(&app), edited);
        global(&mut app, EditorAction::Save);
        wait(&mut app, |world| !world.resource::<DocumentState>().current().unwrap().dirty());
        let saved: ControllerDefinition = serde_json::from_slice(&std::fs::read(fixture.root.join(path)).unwrap()).unwrap();
        assert_eq!(saved.layers[0].states[0].id, id);
    }

    #[test]
    fn current_controller_header_history_uses_document_and_rejects_stale_requests() {
        let fixture = super::super::tests::Fixture::new();
        let path = "空白.animation_controller.json";
        std::fs::write(fixture.root.join(path), "{}").unwrap();
        let mut doc = fixture.document_at(path);
        doc.mode = super::super::types::ViewMode::Preview;
        doc.edit("{\"value\":1}");
        let mut app = App::new();
        app.insert_resource(SceneEditorState { open: true, ..default() })
            .insert_resource(DocumentState { active: Some(path.into()), central_active: true,
                documents: vec![doc], ..default() });
        install(&mut app);
        let request = |app: &mut App, action| app.world_mut()
            .run_system_once(move |commands: DocumentCommands| commands.request(action)).unwrap().unwrap();
        let undo = request(&mut app, EditorAction::Undo);
        app.world_mut().resource_mut::<Messages<RequestDocumentCommand>>().write(undo);
        app.update();
        assert_eq!(app.world().resource::<DocumentState>().current().unwrap().source_text(), "{}");
        assert!(!app.world().resource::<SceneEditorState>().undo_requested);
        let stale = request(&mut app, EditorAction::Redo);
        app.world_mut().resource_mut::<DocumentState>().current_mut().unwrap().edit("{\"new\":true}");
        app.world_mut().resource_mut::<Messages<RequestDocumentCommand>>().write(stale);
        app.update();
        assert_eq!(app.world().resource::<DocumentState>().current().unwrap().source_text(), "{\"new\":true}");
    }
}
