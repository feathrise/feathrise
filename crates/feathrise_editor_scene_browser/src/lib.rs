//! 场景目录与场景资料事务。独立作者和 RPG 都先采纳目录，再由宿主决定是否切换场景。
mod delete_scene;
mod folders;
mod new_scene;
mod scene;
mod index;
mod preview;
mod rename;
mod tree;
mod writes;

#[cfg(test)]
mod helpers_tests;
#[cfg(feature = "test-support")]
pub use {preview::position_scene_browser_drag_preview, rename::edit_on_disk, tree::build_browser_tree,
    writes::{prepare_batch, start as start_writes}};

use bevy::prelude::*;
use feathrise_editor_core::SceneEditorSystemSet;
use feathrise_editor_scene_model::browser::{
    BrowserScenes, DirectoryFiles, DirectoryIndex, DirectoryLoadFailure, resources::*, types::SceneFolderAsset,
};

#[cfg(feature = "test-support")]
pub use {delete_scene::delete_scene_dialog, new_scene::new_scene_dialog,
    scene::{scene_browser_drag_preview, scene_folder_dialog}};

pub fn scenes() -> BrowserScenes {
    BrowserScenes {
        create: || Box::new(new_scene::new_scene_dialog()),
        delete: || Box::new(delete_scene::delete_scene_dialog()),
        folder: || Box::new(scene::scene_folder_dialog()),
        drag: || Box::new(scene::scene_browser_drag_preview()),
    }
}

/// 空工作台复用同一套弹框和拖动浮层。仅有布局时无需注册作者目录读取和写入。
pub struct SceneBrowserLayoutPlugin;

impl Plugin for SceneBrowserLayoutPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(scenes())
            .add_systems(PostUpdate, preview::position_scene_browser_drag_preview.after(bevy::ui::UiSystems::PostLayout));
    }
}

pub struct SceneBrowserPlugin;

impl Plugin for SceneBrowserPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(SceneBrowserLayoutPlugin)
            .init_asset::<SceneFolderAsset>()
            .init_asset_loader::<folders::SceneFolderAssetLoader>()
            .init_resource::<SceneBrowserState>()
            .init_resource::<SceneFolderPersistence>()
            .init_resource::<SceneBrowserIndexState>()
            .init_resource::<SceneBrowserDragState>()
            .add_message::<DirectoryLoadFailure>()
            .add_systems(Startup, folders::load_scene_folder_asset)
            .add_systems(Update, (folders::apply_scene_folder_asset_events, writes::start, rename::start).chain()
                .in_set(DirectoryFiles).in_set(SceneEditorSystemSet::Tasks))
            // 目录重命名与结构事务的结果先由宿主写入实际目录资产，再冻结本次树索引。
            .add_systems(Update, index::advance_scene_browser_index
                .in_set(DirectoryIndex).after(DirectoryFiles).in_set(SceneEditorSystemSet::Tasks));
    }
}
