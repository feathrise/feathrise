//! 蒙皮权重工作区。绑定原模型资产身份，复用中央视口和动作容器。

mod commands;
mod fields;
pub(crate) mod panel;
#[cfg(test)]
mod render_pose_probe;
#[cfg(test)]
mod render_morph_probe;
#[cfg(feature = "validation")]
mod problem_validation;
pub(crate) mod project_close;
#[cfg(feature = "validation")]
mod validation;

pub(crate) use fields::parameter_toolbar;
pub(in crate::ui) use commands::{RequestWeightCommand, WeightCommands};
pub(crate) use feathrise_editor_weights_model::{WeightEditor, TreePick};
use feathrise_editor_weights_model::host::{WeightHost, WeightStage};
#[cfg(feature = "validation")]
use feathrise_editor_weights_model::session as resources;
#[cfg(feature = "validation")]
use feathrise_editor_weights::validation::{skeleton, preview};
#[cfg(feature = "validation")]
mod systems {
    pub(super) use feathrise_editor_weights_model::host::{matches_key, source_conflict};
    #[cfg(test)]
    pub(super) use feathrise_editor_weights::test_support::queue;
}
#[cfg(test)]
use feathrise_editor_weights::test_support as morph;
#[cfg(feature = "validation")]
pub(super) use validation::install as install_validation;
#[cfg(feature = "validation")]
pub(crate) use validation::{PoseTarget, WeightObservation, validation_weights};
#[cfg(feature = "validation")]
pub(crate) use preview::{draw_diagnostic, heat_covers_skin};

use crate::SceneEditorSystemSet;
use bevy::prelude::*;

/// 场景只提供本帧的编辑许可与来源选区，权重插件自行复核模型版本、姿态和写锁。
fn sample(
    editor: Res<crate::resources::SceneEditorState>,
    media: Res<super::AssetPreviewWorkspace>,
    workspace: Res<feathrise_editor_core::PresetWorkspaceState>,
    documents: Res<super::DocumentState>,
    preview: Res<super::AssetPreviewState>,
    reveal: Option<Res<crate::ui::gltf_browser::TreeReveal>>,
    mut host: ResMut<WeightHost>,
) {
    let source_pick = reveal.as_ref().and_then(|r| r.ready_tool.as_ref()).and_then(|(file, tool)| match tool {
        crate::ui::gltf_browser::SourceTool::RigOrWeights(pick)
            if file.matches(documents.asset_root(), &media, workspace.active_tab, &preview) => Some(*pick),
        _ => None,
    });
    host.set_if_neq(WeightHost {
        open: editor.open,
        can_edit: editor.open && !editor.close_requested && !editor.new_scene_dialog_open
            && !editor.unsaved_changes_confirmation_open() && editor.pending_scene_transition.is_none(),
        target_selected: media.model_tool_target(workspace.active_tab)
            .is_some_and(|(_, path)| editor.selected_asset.as_deref() == Some(path)),
        source_pick,
    });
}

/// 按钮和快捷键之间可能收到关闭、切场景或弹窗请求。仅在收到命令时重读当前许可，
/// 接收器仍然消费本帧消息，取消关闭后不会重放刚被拒绝的命令。
fn install_command_gate(app: &mut App) {
    app.add_systems(Update, sample
        .after(WeightStage::Input)
        .after(crate::ui::actions::handle_editor_action_buttons)
        .after(crate::ui::actions::handle_editor_shortcuts)
        .before(WeightStage::Commands)
        .run_if(on_message::<RequestWeightCommand>)
        .in_set(SceneEditorSystemSet::Input));
}

pub(super) fn install(app: &mut App) {
    #[cfg(test)]
    if !app.is_plugin_added::<feathrise_editor_weights::WeightEditorPlugin>() {
        app.add_plugins(feathrise_editor_weights::WeightEditorPlugin);
    }
    install_command_gate(app);
    app.add_systems(Update, sample
            .after(super::workspace::actions)
            .after(super::interaction::handle_asset_preview_actions)
            .after(crate::ui::file_manager::FileManagerInput)
            .after(super::gltf_tree::weight_row_input)
            .before(WeightStage::Input).before(WeightStage::Fields)
            .in_set(SceneEditorSystemSet::Input))
        .configure_sets(Update, WeightStage::Input
            .before(super::animation::AnimationInputHost)
            .before(super::opening::open)
            .before(super::navigation::control_asset_preview)
            .before(crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard))
        .add_systems(Update, sample.after(feathrise_editor_scene_model::preview::PreviewStage::Poll)
            .before(WeightStage::Skeleton).in_set(SceneEditorSystemSet::Tasks))
        .configure_sets(Update, WeightStage::Sidebar.before(crate::ui::sidebars::sync_editor_sidebar_presentation))
        .add_systems(Update, sample.before(WeightStage::Present).in_set(SceneEditorSystemSet::Presentation))
        .add_systems(PostUpdate, sample.before(WeightStage::Poll));
}
