//! 中央界面、动画状态机和剧情演出共用文档保存和历史，命令按当前文件身份发出。

use super::{components::SharedDocumentTarget, resources::DocumentState, types::{Document, SourceKey, UiDocumentCommandStatus}, ui_layout::UiLayouts};
use super::super::{AnimationEditorState, AssetPreviewState, AssetPreviewWorkspace};
use crate::{components::SceneEditorActionButton, types::EditorAction};
use crate::ui::sidebars::{EditorRightSidebarTab, SceneEditorSidebarState};
use crate::ui::vegetation_preset_editor::{PresetWorkspaceTab, VegetationPresetEditorState};
use bevy::{ecs::system::SystemParam, prelude::*};
use super::animation_controller::Studio;
use crate::resources::SceneEditorState;
use feathrise_editor_ui::EditorButtonClick;
use feathrise_editor_animation_model::{
    data::AnimationDocument, host::AnimationHost, media::AssetPreviewContent,
    resources::{PendingAction, Session},
};
use std::{path::Path, sync::{Arc, Weak}};

impl DocumentState {
    pub(crate) fn ui_layout_in_center(&self) -> bool {
        self.in_center() && self.current().is_some_and(|doc| {
            self.expanded.as_ref().is_some_and(|tab| tab.path == doc.path)
                && super::ui_layout::is_document(&doc.path, &doc.source)
        })
    }

    pub(super) fn ui_layout_target(&self) -> Option<SourceKey> {
        self.ui_layout_in_center().then(|| self.current().unwrap().source_key())
    }

    pub(crate) fn ui_layout_command_status(&self, layouts: Option<&UiLayouts>) -> Option<super::types::UiDocumentCommandStatus> {
        if !self.ui_layout_in_center() { return None; }
        let doc = self.current().unwrap();
        Some(super::types::UiDocumentCommandStatus {
            dirty: doc.dirty(),
            undo: doc.history.can_undo(),
            redo: doc.history.can_redo(),
            saving: self.io.is_some() || self.pending_load.is_some(),
            blocked: if !self.visible {
                Some("文档尚未显示")
            } else if self.file_change_pending(&doc.path) || self.is_loading(&doc.path) {
                Some("文件整理或重新载入尚未完成")
            } else if layouts.is_some_and(|layouts| layouts.edit_pending_for(self)) {
                Some("正在采用上一笔界面编辑")
            } else {
                None
            },
        })
    }
}

impl SharedDocumentTarget {
    pub(super) fn matches(&self, documents: &DocumentState) -> bool {
        self.ui_layout.is_some() && self.ui_layout == documents.ui_layout_target()
    }
}

/// 在所有按钮接收端之前换绑身份，防止旧按下在另一标签上松开后执行。
pub(super) fn bind(
    mut commands: Commands,
    documents: DocumentCommands,
    mut buttons: Query<(Entity, &SceneEditorActionButton, &mut EditorButtonClick, Option<&mut SharedDocumentTarget>)>,
) {
    let active = documents.workspace.as_ref().map(|workspace| workspace.active_tab);
    let central = documents.documents.as_deref().filter(|_| active.is_none_or(|tab| tab == PresetWorkspaceTab::Document));
    let next = SharedDocumentTarget {
        ui_layout: central.and_then(DocumentState::ui_layout_target),
        visual_document: documents.visual_document().map(Document::source_key),
        glb: documents.glb().zip(documents.animation.as_deref())
            .map(|((tab, _, _), animation)| (tab, animation.source_revision())),
        preset_tab: active.filter(|tab| matches!(tab, PresetWorkspaceTab::Surface(_) | PresetWorkspaceTab::Vegetation(_) | PresetWorkspaceTab::Water(_))),
    };
    for (entity, action, mut click, binding) in &mut buttons {
        if !matches!(action.0, EditorAction::Save | EditorAction::Undo | EditorAction::Redo) { continue; }
        if let Some(mut binding) = binding {
            if *binding != next {
                click.invalidate();
                *binding = next.clone();
            }
        } else {
            if next != SharedDocumentTarget::default() { click.invalidate(); }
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

fn status(documents: &DocumentState, studio: Option<&Studio>) -> Option<super::types::UiDocumentCommandStatus> {
    let doc = current(documents)?;
    let saving = documents.io.is_some() || documents.pending_load.is_some();
    // 公共历史和保存保护当前演出的未应用表单及正在采用的编辑。
    let blocked = if doc.has_cinematic_form(&documents.cinematic_forms) {
        Some(super::cinematic::FORM_NOTICE)
    } else {
        (saving || documents.json.exit_pending() || documents.file_change_pending(&doc.path)
            || !super::cinematic::is_path(&doc.path)
                && studio.is_some_and(|studio| studio.command_busy() || studio.modal_open()))
            .then_some("当前文档操作尚未完成")
    };
    Some(super::types::UiDocumentCommandStatus {
        saving,
        blocked,
        dirty: doc.dirty(),
        undo: doc.history.can_undo(),
        redo: doc.history.can_redo(),
    })
}

#[derive(Message)]
pub(in crate::ui) struct RequestDocumentCommand {
    action: EditorAction,
    target: CommandTarget,
}

enum CommandTarget {
    Text { key: SourceKey, revision: u64 },
    Glb { tab: Option<u64>, source_revision: u64, document: Weak<AnimationDocument> },
}

fn glb_status<'a>(
    documents: &DocumentState, media: &AssetPreviewWorkspace, tab: PresetWorkspaceTab, preview: &AssetPreviewState,
    animation: &'a AnimationEditorState, sidebar: Option<&SceneEditorSidebarState>, host: Option<&AnimationHost>,
) -> Option<(Option<u64>, &'a Session, UiDocumentCommandStatus)> {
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
                    // 单独运行的侧栏时间轴在悬停时处理自身历史，离开后由场景接收快捷键。
                    && host.is_some_and(|host| host.shared_document_commands && host.sidebar_assets_visible
                        && host.selected_asset.as_deref() == Some(path)))))
    };
    let pose = session.pose.is_some();
    let author = author_source && animation.editable();
    let pending_save = author_source && !session.document.read_only && session.saved_cursor != Some(session.cursor);
    let (dirty, undo, redo) = if author {
        (session.dirty() && !pose, session.cursor > 0 || pose, session.cursor < session.history.len() && !pose)
    } else if geometry {
        // 材质槽和节点结构共用当前 GLB 的历史游标。仅在相邻项确属文件编辑时放行，
        // 避免时间轴关闭后误撤销其他片段的曲线编辑或把命令传给后台场景。
        let file_edit = |action: &PendingAction| session.structure_action(action) || session.material_action(action);
        (pending_save || file_edit(&PendingAction::Save), file_edit(&PendingAction::Undo), file_edit(&PendingAction::Redo))
    } else { (pending_save, false, false) };
    let file_blocker = documents.file_writes.write_blocker(source);
    // 原位工具命令只属于当前模型。首次编辑尚未入栈时也要阻止快捷键穿透到场景。
    if !author && !(geometry && media.scene_tool_active()) && !(dirty || undo || redo) && file_blocker.is_none() { return None; }
    let busy = animation.busy() || file_blocker.is_some();
    let blocked = if let Some(reason) = file_blocker { Some(reason) }
        else if busy { Some("GLB 文件操作尚未完成") }
        else if animation.owns_mouse() { Some("请先结束当前动画操作") }
        else if !author && pose { Some("请先插入或还原当前临时姿势") }
        else if !author && session.source_changed { Some("GLB 源文件已变化，请先处理磁盘更新") }
        else { None };
    Some((animation_target.map(|(id, _)| id), session,
        UiDocumentCommandStatus { dirty, undo, redo, saving: busy, blocked }))
}

/// 全局控件只读当前作者会话，未安装文档插件的场景仍使用原场景命令。
#[derive(SystemParam)]
pub(crate) struct DocumentCommands<'w> {
    documents: Option<Res<'w, DocumentState>>,
    studio: Option<Res<'w, Studio>>,
    layouts: Option<Res<'w, UiLayouts>>,
    workspace: Option<Res<'w, VegetationPresetEditorState>>,
    text_guard: Option<Res<'w, crate::resources::EditorTextInputGuard>>,
    animation: Option<Res<'w, AnimationEditorState>>,
    media: Option<Res<'w, AssetPreviewWorkspace>>,
    preview: Option<Res<'w, AssetPreviewState>>,
    sidebar: Option<Res<'w, SceneEditorSidebarState>>,
    host: Option<Res<'w, AnimationHost>>,
}

impl DocumentCommands<'_> {
    fn cinematic_active(&self) -> bool {
        self.workspace.as_ref().is_some_and(|workspace| workspace.active_tab == PresetWorkspaceTab::Scene)
            && self.documents.as_deref().is_some_and(super::cinematic::in_scene)
    }

    fn visual_document(&self) -> Option<&Document> {
        let documents = self.documents.as_deref()?;
        (self.cinematic_active() || self.workspace.as_ref().is_none_or(|workspace|
            workspace.active_tab == PresetWorkspaceTab::Document)).then(|| current(documents)).flatten()
    }

    pub(in crate::ui) fn status(&self) -> Option<super::types::UiDocumentCommandStatus> {
        let documents = self.documents.as_deref()?;
        let mut status = if self.cinematic_active() {
            status(documents, self.studio.as_deref()).unwrap_or(UiDocumentCommandStatus {
                dirty: false, undo: false, redo: false, saving: false, blocked: Some("剧情演出尚未载入"),
            })
        } else if self.workspace.as_ref().is_none_or(|workspace| workspace.active_tab == PresetWorkspaceTab::Document) {
            status(documents, self.studio.as_deref())
                .or_else(|| documents.ui_layout_command_status(self.layouts.as_deref()))?
        } else {
            self.glb()?.2
        };
        if self.text_guard.as_ref().is_some_and(|guard| guard.block_shortcuts) {
            status.blocked = Some("请先确认中文输入或等待粘贴完成");
        }
        Some(status)
    }

    pub(in crate::ui) fn modal_open(&self) -> bool {
        self.studio.as_ref().is_some_and(|studio| studio.modal_open())
    }

    pub(in crate::ui) fn request(&self, action: EditorAction) -> Option<RequestDocumentCommand> {
        if !matches!(action, EditorAction::Save | EditorAction::Undo | EditorAction::Redo)
            || self.status()?.reason(action).is_some() { return None; }
        if let Some(doc) = self.visual_document() {
            return Some(RequestDocumentCommand { action, target: CommandTarget::Text { key: doc.source_key(), revision: doc.revision } });
        }
        if let Some((tab, session, _)) = self.glb() {
            return Some(RequestDocumentCommand { action,
                target: CommandTarget::Glb { tab, source_revision: self.animation.as_ref()?.source_revision(),
                    document: Arc::downgrade(&session.document) } });
        }
        None // 原生界面由自己的输入端接收命令。
    }

    fn glb(&self) -> Option<(Option<u64>, &Session, UiDocumentCommandStatus)> {
        glb_status(self.documents.as_deref()?, self.media.as_deref()?, self.workspace.as_ref()?.active_tab,
            self.preview.as_deref()?, self.animation.as_deref()?, self.sidebar.as_deref(), self.host.as_deref())
    }
}

fn receive(
    mut requests: MessageReader<RequestDocumentCommand>,
    mut documents: ResMut<DocumentState>,
    studio: Option<Res<Studio>>,
    editor: Res<SceneEditorState>,
    workspace: Option<Res<VegetationPresetEditorState>>,
    media: Option<Res<AssetPreviewWorkspace>>,
    preview: Option<Res<AssetPreviewState>>,
    sidebar: Option<Res<SceneEditorSidebarState>>,
    host: Option<Res<AnimationHost>>,
    mut animation: Option<ResMut<AnimationEditorState>>,
) {
    for request in requests.read() {
        if !editor.open || editor.close_requested { continue; }
        let (key, revision) = match &request.target {
            CommandTarget::Text { key, revision } => (key, *revision),
            CommandTarget::Glb { tab, source_revision, document } => {
                if let (Some(media), Some(workspace), Some(preview), Some(animation)) =
                    (media.as_deref(), workspace.as_deref(), preview.as_deref(), animation.as_deref_mut())
                    && let Some((active_tab, session, status)) = glb_status(
                        &documents, media, workspace.active_tab, preview, animation, sidebar.as_deref(), host.as_deref())
                    && active_tab == *tab && Arc::as_ptr(&session.document) == document.as_ptr()
                    && animation.source_revision() == *source_revision
                    && status.reason(request.action).is_none()
                {
                    // 原动画撤销先还原临时姿势；此时不能移动已提交动作的历史游标。
                    if request.action == EditorAction::Undo && animation.revert_temporary_pose() { continue; }
                    animation.pending = match request.action {
                        EditorAction::Save => Some(PendingAction::Save),
                        EditorAction::Undo => Some(PendingAction::Undo),
                        EditorAction::Redo => Some(PendingAction::Redo),
                        _ => None,
                    };
                }
                continue;
            }
        };
        let tab = workspace.as_ref().map_or(PresetWorkspaceTab::Document, |workspace| workspace.active_tab);
        if !(tab == PresetWorkspaceTab::Document && documents.in_center()
            || super::cinematic::in_scene(&documents) && documents.cinematic_in_scene(&editor, tab))
            || status(&documents, studio.as_deref()).is_none_or(|status| status.reason(request.action).is_some())
            || current(&documents).is_none_or(|doc| &doc.source_key() != key || doc.revision != revision)
        { continue; }
        // 排队后切标签、确认另一笔编辑或打开弹框，都不能把旧命令写入新的作者现场。
        match request.action {
            EditorAction::Save => documents.request_save(),
            EditorAction::Undo | EditorAction::Redo => {
                if let Some(doc) = documents.current_mut() { doc.travel(request.action == EditorAction::Redo); }
            }
            _ => {}
        }
    }
}

pub(super) fn install(app: &mut App) {
    app.add_message::<RequestDocumentCommand>()
        .add_systems(Update, receive
            .after(crate::ui::actions::handle_editor_action_buttons)
            .after(crate::ui::actions::handle_editor_shortcuts)
            .before(super::session::sync_selection)
            .in_set(crate::SceneEditorSystemSet::Input));
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;

    #[test]
    fn shared_header_expires_pressed_save_when_the_preset_tab_changes() {
        let mut app = App::new();
        app.init_resource::<VegetationPresetEditorState>().add_systems(Update, bind);
        app.world_mut().resource_mut::<VegetationPresetEditorState>().active_tab = PresetWorkspaceTab::Surface(1);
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
            app.world_mut().resource_mut::<VegetationPresetEditorState>().active_tab = next;
            app.update();
            assert!(!app.world().get::<EditorButtonClick>(save).unwrap().is_clicked());
        }
    }

    #[test]
    fn glb_header_history_stays_with_active_author_source() {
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
            app.world_mut().resource_mut::<VegetationPresetEditorState>().active_tab = PresetWorkspaceTab::AssetPreview;
            install(&mut app);
            let undo = app.world_mut().spawn((SceneEditorActionButton(EditorAction::Undo), EditorButtonClick::default())).id();
            let save = app.world_mut().spawn((SceneEditorActionButton(EditorAction::Save), EditorButtonClick::default())).id();
            app.update();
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
                animation.exit_animation_edit();
            }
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
        use crate::ui::vegetation_preset_editor::{PresetWorkspaceTab, VegetationPresetEditorState};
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
        app.world_mut().resource_mut::<VegetationPresetEditorState>().active_tab = PresetWorkspaceTab::Document;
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
