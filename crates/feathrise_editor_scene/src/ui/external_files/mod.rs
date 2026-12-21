//! 资产菜单和搜索使用统一请求，场景只提供编辑器开关并采用后台回执。

use crate::resources::SceneEditorState;
use bevy::prelude::*;
use feathrise_editor_scene_model::external_files::{ExternalFilesDrive, ExternalFilesHost};

mod components;
mod constants;
mod helpers;
mod resources;
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::{ExternalRequestProbe, install_probe};

pub(crate) use components::ExternalFileTab;
pub(crate) use constants::EXTERNAL_MENU_ITEMS;
pub(crate) use feathrise_editor_project_browser_model::file_operations::platform_path;
pub(crate) use feathrise_editor_scene_model::external_files::{
    ExternalEditor, ExternalFileAction, OpenExternalFile, OpenExternalProjectFile, checked_project,
    is_project_source, read_project_source,
};
pub(crate) use resources::ExternalEditors;

pub(crate) fn install(app: &mut App) {
    register_requests(app);
    app.init_resource::<ExternalFilesHost>().add_systems(
        Update,
        (
            publish_open.before(ExternalFilesDrive),
            apply_reply.after(ExternalFilesDrive),
        )
            .in_set(crate::SceneEditorSystemSet::Tasks),
    );
}

fn publish_open(editor: Res<SceneEditorState>, mut host: ResMut<ExternalFilesHost>) {
    if host.open != editor.open {
        host.open = editor.open;
    }
}

fn apply_reply(
    mut host: ResMut<ExternalFilesHost>,
    mut editor: ResMut<SceneEditorState>,
    mut available: ResMut<ExternalEditors>,
) {
    if let Some(installed) = host.installed.take() {
        available.set_if_neq(ExternalEditors(installed));
    }
    if let Some(status) = host.status.take() {
        editor.status = status;
    }
}

/// 菜单和文档的独立测试夹具也注册同一消息，实际启动只由正式插件安装一次。
pub(crate) fn register_requests(app: &mut App) {
    app.add_message::<OpenExternalFile>()
        .add_message::<OpenExternalProjectFile>()
        .init_resource::<ExternalEditors>();
}
