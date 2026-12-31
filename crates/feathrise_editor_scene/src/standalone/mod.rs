//! 独立编辑器的已保存试玩合同；只改变F12/启动入口，不复制原作者工具或隐式保存。

#[cfg(any(test, feature = "validation"))]
pub(crate) mod author_workflow_validation;
mod cursor; // 独立作者拥有系统光标写侧，不再依赖原游戏GameModePlugin。
#[cfg(test)]
mod embedded_presentation_tests;
pub mod embedded_sources;
pub mod viewport_projection; // 仅公开窗口几何与原输入门结论，不公开作者内部资源。
pub use crate::ui::asset_preview::documents::cinematic::{CinematicPreview,CinematicPreviewFrame};
mod exit;
mod messages;
mod navigation;
#[cfg(feature = "validation")]
mod pose_group_validation;
#[cfg(feature = "validation")]
pub(crate) mod glb_tree_validation;
#[cfg(feature = "validation")]
pub use glb_tree_validation::install as install_glb_tree_validation;
pub(crate) mod project_close;
pub use crate::ui::status_bar::save_files::save_file_page;
pub use feathrise_editor_workbench::status_bar::file_receipts::ITEMS_PER_PAGE as SAVE_FILES_PER_PAGE;
mod resources;
mod saved_play;
#[cfg(feature = "validation")]
pub mod save_list_documents;
#[cfg(feature = "validation")]
pub mod save_list_scene;
#[cfg(feature = "validation")]
pub mod scene_format_validation;
#[cfg(feature = "validation")]
pub mod save_batch_validation;
mod systems;
#[cfg(test)]
pub(crate) use systems::publish_saved_play;
#[cfg(test)]
mod tests;
#[cfg(any(test, feature = "validation"))]
pub mod validation_fixture;
#[cfg(feature = "validation")]
pub mod save_receipts;
#[cfg(any(test, feature = "validation"))]
pub mod embedded_validation;
#[cfg(feature = "validation")]
pub use crate::ui::asset_preview::rigging_validation::install as install_rigging_validation;
#[cfg(feature = "validation")]
pub use crate::ui::asset_preview::project_browser_validation::install as install_project_browser_validation;
#[cfg(feature = "validation")]
pub use crate::ui::water_preset_editor::validation::{install as install_water_preset_validation, WATER_PRESET_VALIDATION};
#[cfg(feature = "validation")]
pub use crate::ui::vegetation_preset_editor::validation::{COPY_PRESET_VALIDATION, install as install_grass_preset_validation};
#[cfg(feature = "validation")]
pub use crate::ui::vegetation_layers::validation::{LAYER_PRESET_CHANGE_VALIDATION, install as install_vegetation_layer_change_validation};
#[cfg(feature = "validation")]
pub use crate::ui::vegetation_layers::validation::EMPTY_SCENE as VEGETATION_USAGE_EMPTY_SCENE;
#[cfg(feature = "validation")]
pub use validation_fixture::install_surface_layer_fill_validation;
#[cfg(feature = "validation")]
pub use crate::ui::file_manager_validation::{PROJECT_RULES_VALIDATION_PHASES, install as install_file_manager_validation};
#[cfg(feature = "validation")]
pub use crate::ui::asset_preview::documents::cinematic::validation::seed_cinematic_animation;

pub use exit::exit_blocker;
pub use messages::OpenProjectSourceLocation;
pub use feathrise_editor_scene_model::standalone::{
    EmbeddedAuthorInput, RunSavedProject, SavedPlayDispatch, SavedPlayFeedback, StandaloneEditorMode,
};
pub use navigation::{author_status, preview_ready_for, request_open_scene};
#[cfg(feature = "validation")]
pub use pose_group_validation::install as install_pose_group_validation;
#[cfg(feature = "validation")]
pub(crate) use pose_group_validation::{advance_drag as advance_pose_drag, hip_targets as joint_move_targets, pose_canvas};
#[cfg(feature = "validation")]
pub use crate::ui::scene_motion::validation as scene_motion_validation;
#[cfg(feature = "validation")]
pub use scene_motion_validation::install as install_scene_motion_validation;
#[cfg(feature = "validation")]
pub use crate::ui::asset_preview::documents::source_location_validation::{
    SourceLocationAction, source_location_action_entity, source_location_input_entity, source_location_navigation_probe, source_location_probe,
};
pub use project_close::{
    ProjectAuthorAdapter, ProjectAuthorAdapters, ProjectAuthorDocument, ProjectAuthorSnapshot,
    ProjectCloseSaveAdapters, ProjectCloseSnapshot, ProjectUnsavedDocuments,
    SOURCES as PROJECT_SAVE_SOURCES, install as install_project_save_sources,
    cancel_project_close_exports, embedded_play_blocker, prepare_project_close_exports, project_close_snapshot, project_document_snapshot,
    take_scene_source_close_failure,
};
pub use resources::StandalonePlayRequest;
pub use saved_play::{current_saved_play_request, mesh_failure_revision, saved_play_blocker};

use bevy::prelude::*;

/// 仅独立编辑App安装；原一体入口不安装时仍使用原F12安全关闭与同World玩法。
pub struct StandaloneEditorPlugin;

impl Plugin for StandaloneEditorPlugin {
    fn build(&self, app: &mut App) {
        cursor::install(app);
        viewport_projection::install(app);
        crate::ui::asset_preview::documents::ui_layout::install(app);
        app.add_systems(
            Update,
            (systems::publish_saved_play, systems::receive_feedback)
                .chain()
                .in_set(SavedPlayDispatch)
                .after(feathrise_editor_core::SceneEditorSystemSet::Tasks),
        );
    }
}
