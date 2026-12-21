//! 编辑器所有外部打开入口共用安装检测、后台启动和系统文件浏览器。

use bevy::prelude::*;
use feathrise_editor_core::SceneEditorSystemSet;
use feathrise_editor_scene_model::external_files::{
    ExternalFilesDrive, ExternalFilesHost, OpenExternalFile, OpenExternalProjectFile,
};

mod discovery;
mod launcher;
mod resources;
pub mod system_file_browser;
mod systems;
#[cfg(test)]
mod tests;
mod types;

pub struct ExternalFilesPlugin;

impl Plugin for ExternalFilesPlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<OpenExternalFile>()
            .add_message::<OpenExternalProjectFile>()
            .init_resource::<ExternalFilesHost>()
            .init_resource::<resources::ExternalFileState>()
            .add_systems(
                Update,
                systems::drive
                    .in_set(ExternalFilesDrive)
                    .in_set(SceneEditorSystemSet::Tasks),
            );
    }
}
