//! 中央界面与动画状态机共用文档保存和历史；各入口保留原有输入及文件身份校验。

use super::{components::SharedDocumentTarget, resources::DocumentState, types::SourceKey, ui_layout::UiLayouts};
use crate::{components::SceneEditorActionButton, types::EditorAction};
use crate::ui::vegetation_preset_editor::{PresetWorkspaceTab, VegetationPresetEditorState};
use bevy::{ecs::system::SystemParam, prelude::*};
use super::animation_controller::Studio;
use crate::resources::SceneEditorState;
use feathrise_editor_ui::EditorButtonClick;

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
        self.0.is_some() && self.0 == documents.ui_layout_target()
    }
}

/// 在所有按钮接收端之前换绑身份，防止旧按下在另一标签上松开后执行。
pub(super) fn bind(
    mut commands: Commands,
    documents: Res<DocumentState>,
    workspace: Option<Res<VegetationPresetEditorState>>,
    mut buttons: Query<(Entity, &SceneEditorActionButton, &mut EditorButtonClick, Option<&mut SharedDocumentTarget>)>,
) {
    let target = if workspace.as_ref().is_none_or(|workspace| workspace.active_tab == PresetWorkspaceTab::Document) {
        documents.ui_layout_target()
    } else { None };
    for (entity, action, mut click, binding) in &mut buttons {
        if !matches!(action.0, EditorAction::Save | EditorAction::Undo | EditorAction::Redo) { continue; }
        if let Some(mut binding) = binding {
            if binding.0 != target {
                click.invalidate();
                binding.0 = target.clone();
            }
        } else {
            if target.is_some() { click.invalidate(); }
            commands.entity(entity).insert(SharedDocumentTarget(target.clone()));
        }
    }
}

fn current(documents: &DocumentState) -> Option<&super::types::Document> {
    documents.current().filter(|doc| documents.in_center()
        && super::animation_controller::owns_document(&doc.path, doc.mode))
}

fn status(documents: &DocumentState, studio: Option<&Studio>) -> Option<super::types::UiDocumentCommandStatus> {
    let doc = current(documents)?;
    Some(super::types::UiDocumentCommandStatus {
        saving: documents.io.is_some() || documents.pending_load.is_some(),
        blocked: (documents.io.is_some() || documents.pending_load.is_some()
            || documents.json.exit_pending() || documents.file_change_pending(&doc.path)
            || studio.is_some_and(|studio| studio.command_busy() || studio.modal_open()))
            .then_some("当前状态机文档操作尚未完成"),
        dirty: doc.dirty(),
        undo: doc.history.can_undo(),
        redo: doc.history.can_redo(),
    })
}

#[derive(Message)]
pub(in crate::ui) struct RequestDocumentCommand {
    action: EditorAction,
    key: SourceKey,
    revision: u64,
}

/// 全局控件只读当前作者会话，未安装文档插件的场景仍使用原场景命令。
#[derive(SystemParam)]
pub(crate) struct DocumentCommands<'w> {
    documents: Option<Res<'w, DocumentState>>,
    studio: Option<Res<'w, Studio>>,
    layouts: Option<Res<'w, UiLayouts>>,
    workspace: Option<Res<'w, VegetationPresetEditorState>>,
    text_guard: Option<Res<'w, crate::resources::EditorTextInputGuard>>,
}

impl DocumentCommands<'_> {
    pub(in crate::ui) fn status(&self) -> Option<super::types::UiDocumentCommandStatus> {
        if self.workspace.as_ref().is_some_and(|workspace| workspace.active_tab != PresetWorkspaceTab::Document) {
            return None;
        }
        let documents = self.documents.as_deref()?;
        let mut status = status(documents, self.studio.as_deref())
            .or_else(|| documents.ui_layout_command_status(self.layouts.as_deref()))?;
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
        // 原生界面已经通过绑定了文件身份的原输入端接收命令，不能再次排队执行。
        let doc = current(self.documents.as_deref()?)?;
        Some(RequestDocumentCommand { action, key: doc.source_key(), revision: doc.revision })
    }
}

fn receive(
    mut requests: MessageReader<RequestDocumentCommand>,
    mut documents: ResMut<DocumentState>,
    studio: Option<Res<Studio>>,
    editor: Res<SceneEditorState>,
) {
    for request in requests.read() {
        if !editor.open || editor.close_requested
            || status(&documents, studio.as_deref()).is_none_or(|status| status.reason(request.action).is_some())
            || current(&documents).is_none_or(|doc| doc.source_key() != request.key || doc.revision != request.revision)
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
