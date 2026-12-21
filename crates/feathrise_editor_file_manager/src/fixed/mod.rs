//! 固定文件栏根据真实工作树切换目录。实际布局只遍历有限的可见行池。
pub mod presentation;
pub mod scan;
mod window;

use bevy::prelude::*;
use feathrise_editor_core::SceneEditorSystemSet;
use feathrise_editor_file_manager_model::{
    fixed::{ProjectBrowserTaskSet, ProjectRows, ProjectSourceBound},
    project_files::EditorProjectFileCatalog,
};

pub(super) fn install(app: &mut App) {
    app.add_systems(Update, (scan::start_project_file_scan, scan::poll_project_file_scan)
            .chain().run_if(resource_exists::<EditorProjectFileCatalog>)
            .after(ProjectSourceBound).in_set(ProjectBrowserTaskSet).in_set(SceneEditorSystemSet::Tasks))
        .add_systems(Update, (window::prepare, presentation::mount_rows, presentation::views,
                presentation::files, presentation::action_feedback)
            .chain().run_if(resource_exists::<EditorProjectFileCatalog>)
            .in_set(ProjectRows).in_set(SceneEditorSystemSet::Presentation));
}
