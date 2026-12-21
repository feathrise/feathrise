//! 原生编辑应用前冻结选区与输入分组，保留输入法候选开始时的选择。
mod resources;
mod scene;
use super::{components::DocumentSource, resources::DocumentState};
use feathrise_editor_documents_model::{history::components, session::history::types};
pub(super) use types::{EditContext, Selection};
pub use resources::HistoryCapture;
pub(super) use scene::sync;
use bevy::{
    input_focus::InputFocus,
    prelude::*,
    text::{EditableText, TextEdit},
};
use std::time::Instant;

pub fn prepare(
    mut documents: ResMut<DocumentState>,
    mut capture: ResMut<HistoryCapture>,
    focus: Option<Res<InputFocus>>,
    sources: Query<(Entity, &DocumentSource, &EditableText)>,
) {
    let Ok((entity, binding, text)) = sources.single() else {
        return;
    };
    let Some(key) = binding.key.as_ref().filter(|key| {
        documents
            .current()
            .is_some_and(|doc| documents.editing() && doc.source_key() == **key)
    }) else {
        *capture = HistoryCapture::default();
        return;
    };
    let changed_file = capture.key.as_ref() != Some(key);
    if changed_file {
        *capture = HistoryCapture {
            key: Some(key.clone()),
            ..default()
        };
    }
    let selection = Selection::read(text);
    let ime_action = text.pending_edits.iter().any(|edit| {
        matches!(
            edit,
            TextEdit::ImeSetCompose { .. } | TextEdit::ImeCommit { .. }
        )
    });
    if !text.is_composing() && ime_action && capture.ime_before.is_none() {
        capture.ime_before = Some(selection); // 候选替换选区前冻结；预编辑文字不产生历史步骤。
    } else if !text.is_composing() && !ime_action {
        capture.ime_before = None;
    }
    let typing = !text.is_composing()
        && text.pending_paste.is_none()
        && selection.anchor == selection.focus
        && !text.pending_edits.is_empty()
        && text.pending_edits.len() <= 32
        && text.pending_edits.iter().all(|edit| {
            matches!(edit, TextEdit::Insert(value)
            if value.chars().next().is_some_and(|ch| !ch.is_control()) && value.chars().nth(1).is_none())
        });
    capture.before = capture.ime_before.unwrap_or(selection);
    capture.typing = typing;
    capture.at = Some(Instant::now());
    if changed_file
        || focus
            .as_ref()
            .is_none_or(|focus| focus.get() != Some(entity))
        || (!typing
            && (!text.pending_edits.is_empty()
                || text.is_composing()
                || text.pending_paste.is_some()))
    {
        if documents
            .current()
            .is_some_and(|doc| doc.history.typing_in_progress())
        {
            documents.current_mut().unwrap().history.break_group(); // 光标移动、粘贴、删除、保存和切文件都划分输入步骤。
        }
    }
}
