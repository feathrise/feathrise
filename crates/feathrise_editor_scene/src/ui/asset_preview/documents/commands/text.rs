//! 原生正文与界面画布保留输入焦点和选区，保存及历史操作只修改身份仍匹配的文档。

use super::super::{
    components::{DocumentSource, TextTarget},
    history::Selection,
    resources::DocumentState,
    types::ViewMode,
    ui_layout::{self, UiLayouts},
};
use crate::types::EditorAction;
use bevy::{
    ecs::system::SystemParam,
    input::keyboard::KeyboardInput,
    input_focus::{FocusCause, InputFocus},
    prelude::*,
    text::{EditableText, FontCx, LayoutCx},
};
use feathrise_editor_core::{EditorKeyBindings, EditorSettings, EditorShortcutAction};

/// 原生编辑区先认领自己的按键边沿，避免同帧再次投递给公共工具栏。
#[derive(SystemParam)]
pub(crate) struct DocumentShortcuts<'w> {
    keys: ResMut<'w, ButtonInput<KeyCode>>,
    settings: Option<Res<'w, EditorSettings>>,
    events: Option<Res<'w, Messages<KeyboardInput>>>,
}

impl DocumentShortcuts<'_> {
    pub(in super::super) fn take(&mut self, action: EditorShortcutAction, typing: bool) -> bool {
        let defaults = EditorKeyBindings::default();
        let bindings = self.settings.as_ref().map_or(&defaults, |settings| &settings.editor_keybindings);
        // 用户可把命令改成单键，正文输入期间仍需保留普通字符。
        if typing && bindings.get(action).is_some_and(|binding| !binding.control && !binding.alt) {
            return false;
        }
        let Some(key) = bindings.pressed_key(action, &self.keys, self.events.as_deref()) else { return false; };
        self.keys.clear_just_pressed(key);
        true
    }
}

impl TextTarget {
    pub(in super::super) fn matches(&self, documents: &DocumentState) -> bool {
        documents.active_tab_id() == self.tab && documents.current().is_some_and(|doc| {
            self.key.path == doc.path && self.key.generation == doc.generation
                && self.revision == doc.revision && self.mode == doc.mode
        })
    }

    pub(in super::super) fn apply(
        &self, documents: &mut ResMut<DocumentState>, action: EditorAction, layouts: Option<&UiLayouts>,
    ) -> Option<Selection> {
        if !self.matches(documents)
            || super::ui_layout_command_status(documents, layouts).is_some_and(|status| status.reason(action).is_some())
        {
            return None;
        }
        match action {
            EditorAction::Save => {
                documents.request_save();
                None
            }
            EditorAction::Undo if documents.current()?.history.can_undo() => documents.current_mut()?.travel(false),
            EditorAction::Redo if documents.current()?.history.can_redo() => documents.current_mut()?.travel(true),
            _ => None,
        }
    }
}

/// 共享按钮和正文工具条只走这一处原生输入保护与选区恢复，画布不抢文本焦点。
#[derive(SystemParam)]
pub(crate) struct NativeText<'w, 's> {
    focus: Option<ResMut<'w, InputFocus>>,
    sources: Query<'w, 's, (Entity, &'static DocumentSource, &'static mut EditableText)>,
    fields: Query<'w, 's, &'static EditableText, (With<ui_layout::Field>, Without<DocumentSource>)>,
    layouts: Option<Res<'w, UiLayouts>>,
    font: Option<ResMut<'w, FontCx>>,
    layout: Option<ResMut<'w, LayoutCx>>,
}

impl NativeText<'_, '_> {
    pub(in super::super) fn focus(&self) -> Option<Entity> {
        self.focus.as_ref().and_then(|focus| focus.get())
    }

    pub(in super::super) fn source(&self, documents: &DocumentState) -> Option<Entity> {
        let doc = documents.current().filter(|_| documents.editing())?;
        self.sources.iter().find_map(|(entity, binding, _)| {
            binding.key.as_ref().is_some_and(|key| key.path == doc.path && key.generation == doc.generation)
                .then_some(entity)
        })
    }

    pub(in super::super) fn apply(
        &mut self, documents: &mut ResMut<DocumentState>, target: &TextTarget, action: EditorAction,
    ) {
        if self.sources.iter().any(|(_, _, text)| ui_layout::input_pending(text))
            || self.fields.iter().any(ui_layout::input_pending)
        {
            return;
        }
        let source = self.source(documents);
        if action != EditorAction::Save && target.mode == ViewMode::Edit && source.is_none() {
            return;
        }
        let Some(selection) = target.apply(documents, action, self.layouts.as_deref()) else { return; };
        let Some(entity) = source else { return; };
        let (Some(font), Some(layout), Some(focus)) = (&mut self.font, &mut self.layout, &mut self.focus) else { return; };
        let Ok((_, _, mut text)) = self.sources.get_mut(entity) else { return; };
        text.editor.set_text(documents.current().unwrap().source_text());
        text.editor.driver(&mut font.context, &mut layout.0)
            .select_byte_range(selection.anchor, selection.focus);
        focus.set(entity, FocusCause::Navigated);
    }
}
