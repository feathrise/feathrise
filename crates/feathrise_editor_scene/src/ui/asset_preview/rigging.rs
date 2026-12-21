//! 绑骨工作台的场景输入、文件和创作会话适配。插件在同帧接收请求并核实资产。
use crate::SceneEditorSystemSet;
use super::{PickProjectAnimationClip, ProjectAnimationPickSet};
use bevy::prelude::*;
use feathrise_editor_glb_model::rigging::{resources, types};
use feathrise_editor_scene_model::rigging::RigStage;
pub(crate) use feathrise_editor_scene_model::rigging::{RigReferenceInput, RigReferenceRows};

#[path = "rigging_context.rs"]
mod context;
#[path = "rigging_manual.rs"]
mod manual;
#[path = "rigging_scene.rs"]
pub(crate) mod scene;
#[path = "rigging_systems.rs"]
mod systems;

pub(crate) use resources::RiggingState;
#[cfg(feature = "validation")]
pub(crate) use types::{ManualAction, RigAction, RigLandmarkDot};
#[cfg(feature = "validation")]
pub(super) use types::RigLandmarkCaption;

pub(super) fn install(app: &mut App) {
    #[cfg(test)]
    if !app.is_plugin_added::<feathrise_editor_rigging::RiggingPlugin>() {
        app.add_plugins(feathrise_editor_rigging::RiggingPlugin);
    }
    app.add_message::<PickProjectAnimationClip>()
        .add_systems(Update, context::sample
            .after(feathrise_editor_ui::EditorUiSystemSet::NumericInput)
            // 原资产行打开位于共用鼠标门之后，侧栏发出的打开意图由它随后消费。
            .after(super::workspace::actions)
            .after(super::interaction::handle_asset_preview_actions)
            .after(crate::scene_browser::handle_scene_browser_input)
            .before(RigStage::Actions)
            .in_set(SceneEditorSystemSet::Input))
        .add_systems(Update, systems::apply.after(RigStage::Actions).before(RigStage::Landmarks)
            .in_set(SceneEditorSystemSet::Input))
        .add_systems(Update, manual::submit.after(RigStage::Manual)
            .before(super::opening::open)
            .before(crate::ui::file_manager::FileManagerInput)
            .before(super::animation::receive_rig_animation)
            .before(super::navigation::control_asset_preview)
            .before(crate::authoring::mesh_edit::MeshEditInput)
            .before(crate::ui::actions::handle_editor_shortcuts)
            .before(crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard)
            .in_set(SceneEditorSystemSet::Input))
        .add_systems(
            Update,
            systems::pick_project_animation
                .after(super::opening::open)
                .after(crate::ui::file_manager::browser::BrowserInput)
                .in_set(ProjectAnimationPickSet)
                .in_set(SceneEditorSystemSet::Input),
        )
        .add_systems(Update, context::sample.after(feathrise_editor_scene_model::preview::PreviewStage::Poll)
            .before(RigStage::Poll).before(systems::retire_animation_picker).in_set(SceneEditorSystemSet::Tasks))
        .add_systems(Update, (systems::retire_animation_picker, systems::published.after(RigStage::Poll))
            .in_set(SceneEditorSystemSet::Tasks))
        .add_systems(Update, context::sample.before(RigStage::Sidebar).before(RigStage::Present)
            .in_set(SceneEditorSystemSet::Presentation))
        .configure_sets(Update, RigStage::Sidebar.before(crate::ui::sidebars::sync_editor_sidebar_presentation))
        .configure_sets(Update, RigStage::Present.after(super::presentation::sync_asset_preview_controls));
}
