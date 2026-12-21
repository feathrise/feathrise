//! JSON 输入、诊断与回显共用文档任务槽和选区。
use bevy::prelude::*;
use feathrise_editor_documents_model::{json::components, session::json::types};
pub(super) use feathrise_editor_documents_model::session::json::{save_busy, supported_for_save, validate_for_save};

pub mod control;
mod scene;
mod systems;
pub use systems::drive;

pub fn install(app: &mut App) {
    app.add_systems(
        Update,
        control::input
            .after(super::NavigationSystemSet::Input)
            .in_set(super::DocumentStage::Tools)
            .in_set(crate::SceneEditorSystemSet::Input),
    )
    .add_systems(
        Update,
        (control::apply, scene::sync)
            .chain()
            .after(super::DocumentStage::ReadDisplay)
            .after(super::NavigationSystemSet::Navigate)
            .in_set(crate::SceneEditorSystemSet::Presentation),
    )
    .add_systems(
        PostUpdate,
        control::reveal
            .after(super::NavigationSystemSet::Reveal)
            .before(bevy::ui_widgets::ImeSystems::UpdatePosition)
            .in_set(bevy::ui::UiSystems::PostLayout),
    );
}
