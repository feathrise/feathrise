//! 状态机复用全局保存和历史命令；按当前文档身份分派，沿用原文档事务。

use super::{animation_controller::Studio, types::SourceKey, DocumentState};
use crate::{resources::SceneEditorState, types::EditorAction};
use bevy::{ecs::system::SystemParam, prelude::*};

#[derive(Clone, Copy)]
pub(in crate::ui) struct DocumentCommandStatus {
    busy: bool,
    dirty: bool,
    undo: bool,
    redo: bool,
}

impl DocumentCommandStatus {
    pub(in crate::ui) fn dirty(self) -> bool { self.dirty }

    pub(in crate::ui) fn reason(self, action: EditorAction) -> Option<&'static str> {
        if self.busy { return Some("当前状态机文档操作尚未完成"); }
        match action {
            EditorAction::Save if !self.dirty => Some("当前状态机没有未保存变更"),
            EditorAction::Undo if !self.undo => Some("当前状态机没有可撤销操作"),
            EditorAction::Redo if !self.redo => Some("当前状态机没有可重做操作"),
            _ => None,
        }
    }
}

fn current(documents: &DocumentState) -> Option<&super::types::Document> {
    documents.current().filter(|doc| documents.in_center()
        && super::animation_controller::owns_document(&doc.path, doc.mode))
}

fn status(documents: &DocumentState, studio: Option<&Studio>) -> Option<DocumentCommandStatus> {
    let doc = current(documents)?;
    Some(DocumentCommandStatus {
        busy: documents.io.is_some() || documents.pending_load.is_some()
            || documents.json.exit_pending() || documents.file_change_pending(&doc.path)
            || studio.is_some_and(|studio| studio.command_busy() || studio.modal_open()),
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
}

impl DocumentCommands<'_> {
    pub(in crate::ui) fn status(&self) -> Option<DocumentCommandStatus> {
        status(self.documents.as_deref()?, self.studio.as_deref())
    }

    pub(in crate::ui) fn modal_open(&self) -> bool {
        self.studio.as_ref().is_some_and(|studio| studio.modal_open())
    }

    pub(in crate::ui) fn request(&self, action: EditorAction) -> Option<RequestDocumentCommand> {
        if !matches!(action, EditorAction::Save | EditorAction::Undo | EditorAction::Redo)
            || self.status()?.reason(action).is_some() { return None; }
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
