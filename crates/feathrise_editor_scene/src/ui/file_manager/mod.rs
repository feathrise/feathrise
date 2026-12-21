//! 编辑器桌面内的文件管理；固定文件栏与多窗口共享真实后台操作及剪贴板。

pub(crate) mod browser;
mod file_identity;
pub(crate) use file_identity::scene_handles_match;
mod reference_sessions;
mod input;
mod operations;
use feathrise_editor_file_manager_model::{components, messages, resources, types, WindowPoll, WindowStart};
#[cfg(test)]
use feathrise_editor_file_manager_model::context_menu;
#[cfg(test)]
use feathrise_editor_file_manager::scan;
#[cfg(test)]
mod tests;

#[cfg(feature = "validation")]
pub(crate) use components::{FileContextLabel, FileContextPanel, FileList, FileManagerButton, FileNameInput, FileResizeHandle, FileRow, FileTaskButton, FileTitleBar, FileWindowStrip};
#[cfg(feature = "validation")]
pub(crate) use messages::OpenFileWindow;
pub(crate) use file_identity::{BLENDER_FILE_BLOCKER, ExternalFileAuthors, FileWriteReservations, SceneSaveReservation, extend_blender, receipt_relative_path, reserve_blender, reserve_blender_for_handoff, scene_save_may_write};
#[cfg(test)]
pub(crate) use file_identity::apply_receipt_for_tests;
pub(crate) use messages::{CancelFileTask, ExtraRequest, FileManagerCommand, FileManagerContextRequest, FileManagerExternalDrag, OpenAnimationPicker, OpenManagedFile, PickedSceneGlb, PickedSkybox};
pub use messages::PickedProjectPath;
pub(crate) use messages::PickedMeshTexture;
pub use resources::ProjectPathPicker;
pub(crate) use resources::{FileManagerState, FixedFileSelection};
pub(crate) use types::{ExtraAction, FileAction, ProjectMotionTarget, SkyboxTarget, TextureTarget};

use bevy::prelude::*;

pub(crate) use feathrise_editor_file_manager_model::FileManagerInput;

pub(crate) fn install(app: &mut App) {
    install_windows(app);
    browser::install_author_tools(app);
    app.init_resource::<FileWriteReservations>().init_resource::<reference_sessions::Pending>()
        .add_systems(Update, (operations::control, file_identity::settle, reference_sessions::adopt, operations::cancel).chain()
            .after(input::route_activation).in_set(FileManagerInput).in_set(crate::SceneEditorSystemSet::Input))
        .add_systems(Update, operations::poll.after(WindowPoll).before(WindowStart).in_set(crate::SceneEditorSystemSet::Tasks));
    super::project_browser::install_file_manager_bridge(app);
}

/// 空工作台与完整作者工作台共用文件窗；整理与资产作者服务只由完整编辑器装配。
pub(crate) fn install_windows(app: &mut App) {
    browser::install_windows(app);
    #[cfg(test)]
    if !app.is_plugin_added::<feathrise_editor_file_manager::FileManagerPlugin>() {
        app.add_plugins(feathrise_editor_file_manager::FileManagerPlugin);
    }
    input::install(app);
}
