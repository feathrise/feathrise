//! 每份文档独立的有界撤销/重做；共享业务草稿快照，仍使用唯一原生输入与排版。

use bevy::prelude::*;

mod components;
mod control;
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(super) use tests::{gpu_assert_history, gpu_chord, gpu_click_history};

#[cfg(test)]
use feathrise_editor_document_session::testing::history as resources;
#[cfg(any(test, feature = "validation"))]
pub(super) use feathrise_editor_documents_model::session::history::validation_lengths;
pub(super) use feathrise_editor_documents_model::session::history::{HistorySystemSet, Selection};
#[cfg(any(test, feature = "validation"))]
pub(super) use feathrise_editor_documents_model::session::history::EditContext;

pub(super) fn install(app: &mut App) {
    app.add_systems(
        Update,
        control::input
            .in_set(HistorySystemSet::Input)
            .after(super::interaction::actions)
            .before(crate::ui::actions::handle_editor_shortcuts)
            .in_set(crate::SceneEditorSystemSet::Input),
    );
}
