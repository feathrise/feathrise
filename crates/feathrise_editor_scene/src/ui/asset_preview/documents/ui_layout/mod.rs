//! 只有独立宿主启用设计画布。场景只转交当前开关状态，正文身份与后台采用由文档会话核验。
#[cfg(feature = "validation")]
pub(crate) mod validation;
#[cfg(test)]
mod tests;

#[cfg(any(test, feature = "validation"))]
use super::DocumentState;
#[cfg(test)]
use super::types::ViewMode;
#[cfg(test)]
use feathrise_ui_bsn::UiLayout;
use crate::{SceneEditorSystemSet, resources::SceneEditorState};
use bevy::prelude::*;
pub(crate) use feathrise_editor_documents_model::session::ui_layout::{is_candidate_path, is_document};
pub(crate) use feathrise_editor_documents_model::ui_layout::UiLayouts;
pub(super) use feathrise_editor_documents_model::ui_layout::{Field, input_pending};
use feathrise_editor_documents_model::ui_layout::{LayoutEditor, LayoutInput, LayoutSystems};

pub(crate) fn install(app: &mut App) {
    let install_layout = app.world().resource::<LayoutEditor>().install;
    install_layout(app);
    #[cfg(test)]
    if !app.is_plugin_added::<feathrise_editor_document_session::DocumentSessionPlugin>() {
        feathrise_editor_document_session::testing::install_layout(app);
    }
    app.configure_sets(Update, (
        LayoutSystems::Input.in_set(SceneEditorSystemSet::Input),
        LayoutSystems::Dispatch.before(super::interaction::actions),
        LayoutSystems::Display.in_set(SceneEditorSystemSet::Presentation),
    ))
    .add_systems(Update, (
        publish.before(LayoutSystems::Capture),
        publish.after(LayoutSystems::Input).before(LayoutSystems::Dispatch),
    ).in_set(SceneEditorSystemSet::Input))
    .add_systems(Update, publish.after(super::DocumentStage::Drive)
        .before(LayoutSystems::Adopt).in_set(SceneEditorSystemSet::Tasks));
}

/// 控件输入可能与关闭同帧发生，提交前与后台回执采用前均读取实时状态。
fn publish(editor: Res<SceneEditorState>, mut input: ResMut<LayoutInput>) {
    if (input.open, input.close_requested) != (editor.open, editor.close_requested) {
        input.open = editor.open;
        input.close_requested = editor.close_requested;
    }
}
