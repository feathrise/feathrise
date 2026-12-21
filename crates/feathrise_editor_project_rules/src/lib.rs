//! 工程交互、场景属性和中央源码共用同一份规则文档会话。
mod controls;
mod location_draw;
mod open;
mod persistence;
mod resources;
mod scope;
mod session;
#[cfg(test)]
mod tests;
mod types;
mod values;
mod view;
mod worker;
use bevy::{
    input_focus::{FocusCause, InputFocus},
    prelude::*,
    tasks::{AsyncComputeTaskPool, Task, futures::check_ready},
};
use feathrise_editor_documents_model::{
    components::DocumentSource,
    session::{
        DocumentNotice, DocumentStage, DocumentState, cinematic,
        rules::{
            AuthorButton, RuleOpenRequest, RulesStage, ShowBoundRule, SidebarPage, StageBoundRule,
            select_loaded_sidebar_project_rules_section,
        },
        types::{Document, DocumentVersion as Identity, SourceKey, ViewMode},
    },
};
use feathrise_scene_content::SceneId;
use std::{collections::HashMap, path::PathBuf, sync::Arc};
const RULES_SHEET_PADDING: f32 = 9.0;
use resources::{Job, Studio};
use session::*;
use types::*;
use worker::*;

pub struct ProjectRulesPlugin;

impl Plugin for ProjectRulesPlugin {
    fn build(&self, app: &mut App) {
        use feathrise_editor_core::SceneEditorSystemSet as Sets;
        app.init_resource::<Studio>()
            .init_resource::<RuleOpenRequest>()
            .add_message::<StageBoundRule>()
            .add_message::<ShowBoundRule>()
            .add_systems(
                Update,
                (controls::input, protect_form_input)
                    .chain()
                    .after(DocumentStage::Entry)
                    .after(bevy::text::apply_text_edits)
                    .before(feathrise_editor_file_manager_model::FileManagerInput)
                    .before(DocumentStage::Actions)
                    .in_set(Sets::Input),
            )
            .add_systems(
                Update,
                open::drive.after(RulesStage::Sidebar).before(Sets::Tasks),
            )
            .add_systems(
                Update,
                bind.in_set(RulesStage::Bind)
                    .after(cinematic::CinematicStage::Bind)
                    .in_set(Sets::Tasks),
            )
            .add_systems(
                Update,
                sync.after(RulesStage::Bind)
                    .after(DocumentStage::Drive)
                    .in_set(Sets::Tasks),
            );
        view::install(app);
        location_draw::install(app);
    }
}
