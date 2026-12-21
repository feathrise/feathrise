//! 编辑器桌面内的文件管理；固定文件栏与多窗口共享真实后台操作及剪贴板。

pub(crate) mod browser;
mod components;
mod context_menu;
mod file_identity;
pub(crate) use file_identity::scene_handles_match;
mod reference_sessions;
mod input;
mod messages;
mod operations;
mod presentation;
mod resources;
mod scan;
mod scene;
mod types;
#[cfg(test)]
mod tests;

#[cfg(feature = "validation")]
pub(crate) use components::{FileContextLabel, FileContextPanel, FileList, FileManagerButton, FileNameInput, FileResizeHandle, FileRow, FileTaskButton, FileTitleBar};
pub(crate) use components::FileWindowStrip;
pub(crate) use file_identity::{BLENDER_FILE_BLOCKER, ExternalFileAuthors, FileWriteReservations, SceneSaveReservation, extend_blender, receipt_relative_path, reserve_blender, reserve_blender_for_handoff, scene_save_may_write};
#[cfg(test)]
pub(crate) use file_identity::apply_receipt_for_tests;
pub(crate) use messages::{CancelFileTask, ExtraRequest, FileManagerCommand, FileManagerContextRequest, FileManagerExternalDrag, OpenAnimationPicker, OpenFileWindow, OpenManagedFile, PickedSceneGlb, PickedSkybox};
pub use messages::PickedProjectPath;
pub(crate) use messages::PickedMeshTexture;
pub use resources::ProjectPathPicker;
pub(crate) use resources::{FileManagerState, FixedFileSelection};
pub(crate) use types::{ExtraAction, FileAction, ProjectMotionTarget, SkyboxTarget, TextureTarget};

use bevy::prelude::*;

#[derive(SystemSet, Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(crate) struct FileManagerInput;

pub(crate) fn install(app: &mut App) {
    install_windows(app);
    browser::install_author_tools(app);
    app.init_resource::<FileWriteReservations>().init_resource::<reference_sessions::Pending>()
        .add_systems(Update, (operations::control, file_identity::settle, reference_sessions::adopt, operations::cancel).chain()
            .after(input::control).in_set(FileManagerInput).in_set(crate::SceneEditorSystemSet::Input))
        .add_systems(Update, operations::poll.after(scan::poll).before(scan::start).in_set(crate::SceneEditorSystemSet::Tasks));
    super::project_browser::install_file_manager_bridge(app);
}

/// 空工作台与完整作者工作台共用文件窗；整理与资产作者服务只由完整编辑器装配。
pub(crate) fn install_windows(app: &mut App) {
    browser::install_windows(app);
    app.init_resource::<FileManagerState>().init_resource::<FixedFileSelection>()
        .add_message::<OpenFileWindow>().add_message::<OpenManagedFile>().add_message::<OpenAnimationPicker>().add_message::<PickedSceneGlb>()
        .add_message::<PickedProjectPath>().add_message::<PickedSkybox>().add_message::<PickedMeshTexture>()
        .add_message::<FileManagerCommand>().add_message::<FileManagerExternalDrag>().add_message::<CancelFileTask>()
        .add_message::<FileManagerContextRequest>()
        .add_message::<ExtraRequest>()
        .add_systems(PreUpdate, input::track_pointer.after(bevy::ui::ui_focus_system))
        .add_systems(Update, input::control
            .after(bevy::text::apply_text_edits)
            .before(super::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard)
            .in_set(FileManagerInput).in_set(crate::SceneEditorSystemSet::Input))
        .add_systems(Update, (scan::poll, scan::start).chain().in_set(crate::SceneEditorSystemSet::Tasks))
        .add_systems(Update, (scene::mount, presentation::sync).chain().in_set(crate::SceneEditorSystemSet::Presentation))
        .add_systems(PostUpdate, context_menu::place
            .after(bevy::ui::widget::measure_text_system).before(bevy::ui::UiSystems::Layout));
}
