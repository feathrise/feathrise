//! 编辑器桌面内的文件管理；固定文件栏与多窗口共享真实后台操作及剪贴板。

pub(crate) mod browser;
mod components;
mod context_menu;
mod file_identity;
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
pub(crate) use file_identity::{ExternalFileAuthors, FileWriteReservations, receipt_relative_path};
#[cfg(test)]
pub(crate) use file_identity::apply_receipt_for_tests;
pub(crate) use messages::{CancelFileTask, ExtraRequest, FileManagerCommand, FileManagerContextRequest, FileManagerExternalDrag, OpenAnimationPicker, OpenFileWindow, OpenManagedFile, PickedSceneGlb};
pub(crate) use resources::{FileManagerState, FixedFileSelection};
pub(crate) use types::{ExtraAction, FileAction, ProjectMotionTarget};

use bevy::prelude::*;

#[derive(SystemSet, Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(crate) struct FileManagerInput;

pub(crate) fn install(app: &mut App) {
    browser::install(app);
    app.init_resource::<FileManagerState>().init_resource::<FixedFileSelection>()
        .init_resource::<FileWriteReservations>().init_resource::<reference_sessions::Pending>()
        .add_message::<OpenFileWindow>().add_message::<OpenManagedFile>().add_message::<OpenAnimationPicker>().add_message::<PickedSceneGlb>()
        .add_message::<FileManagerCommand>().add_message::<FileManagerExternalDrag>().add_message::<CancelFileTask>()
        .add_message::<FileManagerContextRequest>()
        .add_message::<ExtraRequest>()
        .add_systems(PreUpdate, input::track_pointer.after(bevy::ui::ui_focus_system))
        .add_systems(Update, (input::control, operations::control, file_identity::settle, reference_sessions::adopt, operations::cancel).chain()
            .after(bevy::text::apply_text_edits)
            .before(super::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard)
            .in_set(FileManagerInput).in_set(crate::SceneEditorSystemSet::Input))
        .add_systems(Update, (scan::poll, operations::poll, scan::start).chain().in_set(crate::SceneEditorSystemSet::Tasks))
        .add_systems(Update, (scene::mount, presentation::sync).chain().in_set(crate::SceneEditorSystemSet::Presentation))
        .add_systems(PostUpdate, context_menu::place
            .after(bevy::ui::widget::measure_text_system).before(bevy::ui::UiSystems::Layout));
    super::project_browser::install_file_manager_bridge(app);
}
