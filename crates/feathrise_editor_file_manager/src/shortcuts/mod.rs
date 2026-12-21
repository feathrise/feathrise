//! 收藏和最近访问只写入个人导航记录，不占用文件操作或场景保存的事务槽。
use bevy::prelude::*;
use feathrise_editor_core::SceneEditorSystemSet;
use feathrise_editor_file_manager_model::shortcuts::{ShortcutDrive, resources::AssetShortcuts};

pub mod presentation;
pub mod tasks;
pub mod worker;

pub fn install(app: &mut App) {
    app.add_systems(Update, (tasks::drive, presentation::setup_rows)
            .run_if(resource_exists::<AssetShortcuts>)
            .in_set(ShortcutDrive).in_set(SceneEditorSystemSet::Tasks))
        .add_systems(Update, presentation::sync
            .run_if(resource_exists::<AssetShortcuts>).in_set(SceneEditorSystemSet::Presentation));
}
