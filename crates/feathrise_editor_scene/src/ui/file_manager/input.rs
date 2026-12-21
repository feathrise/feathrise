//! 作者宿主只仲裁模态与绑骨选引用。拖放、鼠标捕获和键盘操作由统一文件窗口插件完成。
use super::{FileManagerInput, FileManagerState, OpenManagedFile};
use crate::{resources::SceneEditorState, ui::{asset_preview::rigging::RigReferenceInput, input_ownership::EditorModals}};
use bevy::prelude::*;
use feathrise_editor_file_manager_model::{WindowControls, messages::FileActivated};

pub(super) fn install(app: &mut App) {
    app.add_systems(Update, (
        publish_modals.after(bevy::text::apply_text_edits).before(WindowControls),
        route_activation.after(WindowControls),
    ).in_set(FileManagerInput).in_set(crate::SceneEditorSystemSet::Input));
}

fn publish_modals(editor: Res<SceneEditorState>, modals: EditorModals, mut files: ResMut<FileManagerState>) {
    let blocked = modals.blocks_background(&editor);
    if files.scene_blocked != blocked { files.scene_blocked = blocked; }
}

/// 绑骨正在选取引用时吞掉原打开意图，避免普通双击中断当前会话。
pub(super) fn route_activation(
    mut selected: ResMut<Messages<FileActivated>>,
    mut reference: RigReferenceInput,
    mut open: MessageWriter<OpenManagedFile>,
) {
    for entry in selected.drain() {
        if !entry.asset_path.as_deref().is_some_and(|path| reference.select(path)) {
            open.write(OpenManagedFile { path: entry.path });
        }
    }
}
