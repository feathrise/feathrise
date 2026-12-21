//! 剧情演出的轨道与表单、机位和试播。底部面板使用公共时间轴，确认编辑交给文档会话。
mod binding;
mod controls;
mod drag;
mod model;
mod policy;
mod preview;
mod resources;
mod scene_animation;
mod session;
mod thumbnails;
#[cfg(test)]
mod tests;
#[cfg(feature = "validation")]
mod validation;
mod view;

use bevy::{
    prelude::*,
    tasks::{AsyncComputeTaskPool, Task, futures::check_ready},
};
use feathrise_editor_core::{PresetWorkspaceState, SceneEditorSystemSet};
use feathrise_editor_documents_model::session::{
    DocumentContext, DocumentStage, DocumentState,
    cinematic::{CinematicStage, FORM_NOTICE, Identity, SceneInputs, active, in_scene, is_path},
};
use feathrise_editor_file_manager_model::messages::PickCinematicClip;
use feathrise_editor_scene_model::sidebars::SceneEditorSidebarState;
use feathrise_editor_ui::animation_timeline::TimelineViewInputSet;
use model::{Edit, Form, Item, Kind, Lane, Prepared, Timeline};
use resources::{FormDraft, Job, Studio};
use session::{active_in_scene, current_scene, start, sync};
use std::sync::Arc;

pub struct CinematicPlugin;

impl Plugin for CinematicPlugin {
    fn build(&self, app: &mut App) {
        #[cfg(feature = "validation")]
        app.insert_resource(feathrise_editor_documents_model::session::cinematic::validation::ReadStudio(validation::read));
        app.init_resource::<Studio>()
            .init_resource::<SceneInputs>()
            .init_resource::<feathrise_editor_core::animation_timeline::DockLayout>()
            .add_message::<PickCinematicClip>()
            .add_message::<feathrise_editor_documents_model::cinematic_export::OpenCinematicExport>()
            .add_systems(Update, controls::capture_input
                .after(bevy::text::apply_text_edits)
                .before(SceneEditorSystemSet::Input))
            .add_systems(Update, drag::prepare
                .in_set(TimelineViewInputSet::Prepare)
                .after(DocumentStage::Entry)
                .in_set(SceneEditorSystemSet::Input))
            .add_systems(
                Update,
                (
                    drag::apply.in_set(TimelineViewInputSet::Apply),
                    controls::input,
                    controls::picker,
                    scene_animation::picker,
                )
                    .chain()
                    .before(DocumentStage::Actions)
                    .in_set(SceneEditorSystemSet::Input),
            )
            .add_systems(
                Update,
                sync.after(DocumentStage::Drive)
                    .in_set(SceneEditorSystemSet::Tasks),
            )
            .add_systems(
                Update,
                (view::mount, view::display, view::form, policy::display)
                    .chain()
                    .after(DocumentStage::Present)
                    .in_set(SceneEditorSystemSet::Presentation),
            )
            .add_systems(PostUpdate, view::dock_target.after(bevy::ui::UiSystems::PostLayout));
        preview::install(app);
        thumbnails::install(app);
        binding::install(app);
    }
}
