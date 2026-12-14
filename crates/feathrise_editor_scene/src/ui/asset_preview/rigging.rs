//! 独立 GLB 的人形绑骨工作流，复用资源预览画布、当前工程资产根和动画时间轴。

use crate::SceneEditorSystemSet;
use super::{PickProjectAnimationClip, ProjectAnimationPickSet};
use bevy::prelude::*;

#[path = "rigging_context.rs"]
mod context;
#[path = "rigging_landmarks.rs"]
mod landmarks;
#[path = "rigging_manual.rs"]
mod manual;
#[path = "rigging_resources.rs"]
mod resources;
#[path = "rigging_scene.rs"]
pub(crate) mod scene;
#[path = "rigging_systems.rs"]
mod systems;
#[path = "rigging_types.rs"]
mod types;

pub(crate) use {context::{RigReferenceInput, RigReferenceRows}, resources::RiggingState};
#[cfg(feature = "validation")]
pub(crate) use types::{ManualAction, RigAction, RigLandmarkDot};
#[cfg(feature = "validation")]
pub(super) use types::RigLandmarkCaption;

pub(super) fn install(app: &mut App) {
    app.init_resource::<RiggingState>()
        .add_message::<PickProjectAnimationClip>()
        .add_systems(
            Update,
            (systems::actions, landmarks::input, manual::input)
                .chain()
                .after(feathrise_editor_ui::EditorUiSystemSet::NumericInput)
                // 原资产行打开位于共用鼠标门之后，侧栏发出的打开意图由它随后消费。
                .after(super::workspace::actions)
                .after(super::interaction::handle_asset_preview_actions)
                .after(crate::scene_browser::handle_scene_browser_input)
                .before(super::opening::open)
                .before(crate::ui::file_manager::FileManagerInput)
                .before(super::animation::receive_rig_animation)
                .before(super::navigation::control_asset_preview)
                .before(crate::authoring::mesh_edit::MeshEditInput)
                .before(crate::ui::actions::handle_editor_shortcuts)
                .before(crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard)
                .in_set(SceneEditorSystemSet::Input),
        )
        .add_systems(
            Update,
            systems::pick_project_animation
                .after(super::opening::open)
                .after(crate::ui::file_manager::browser::BrowserInput)
                .in_set(ProjectAnimationPickSet)
                .in_set(SceneEditorSystemSet::Input),
        )
        .add_systems(
            Update,
            systems::retire_animation_picker
                .after(super::loading::poll_asset_preview_loading)
                .in_set(SceneEditorSystemSet::Tasks),
        )
        .add_systems(
            Update,
            systems::poll
                .after(super::loading::poll_asset_preview_loading)
                .in_set(SceneEditorSystemSet::Tasks),
        )
        .add_systems(
            Update,
            systems::sync_sidebar
                .before(crate::ui::sidebars::sync_editor_sidebar_presentation)
                .before(systems::present)
                .in_set(SceneEditorSystemSet::Presentation),
        )
        .add_systems(
            Update,
            (systems::present, landmarks::present, manual::mount)
                .after(super::presentation::sync_asset_preview_controls)
                .in_set(SceneEditorSystemSet::Presentation),
        );
}
