//! 资产收藏与最近访问：固定行池、项目相对身份、单槽后台个人记录；不修改作者数据。

use crate::SceneEditorSystemSet;
use bevy::prelude::*;

#[cfg(test)]
mod gpu_tests;
use feathrise_editor_file_manager_model::shortcuts::{components, helpers, messages, resources, types};
#[cfg(test)]
use feathrise_editor_file_manager_model::shortcuts::constants;
mod scene;
mod systems;
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use gpu_tests::assert_gpu;

#[cfg(test)]
pub(crate) fn install_for_tests(app: &mut App, root: std::path::PathBuf) {
    if !app.is_plugin_added::<feathrise_editor_file_manager::FileManagerPlugin>() {
        feathrise_editor_file_manager::shortcuts::install(app);
    }
    install(app);
    app.world_mut().resource_mut::<AssetShortcuts>().root = root;
}

pub(crate) use components::{ShortcutAction, ShortcutList, ShortcutRoot};
pub(crate) use messages::{AssetVisited, SetAssetFavorite};
pub(crate) use resources::AssetShortcuts;
pub(crate) use scene::{panel, toolbar_buttons};

pub(crate) fn register(app: &mut App) {
    app.init_resource::<AssetShortcuts>();
    if !app
        .world()
        .contains_resource::<Messages<SetAssetFavorite>>()
    {
        app.add_message::<SetAssetFavorite>();
    }
    if !app.world().contains_resource::<Messages<AssetVisited>>() {
        app.add_message::<AssetVisited>();
    }
}

pub(crate) fn install(app: &mut App) {
    register(app);
    app.add_systems(
        Update,
        systems::control
            .after(crate::asset_catalog::handle_asset_row_clicks)
            .after(super::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard)
            .in_set(SceneEditorSystemSet::Input),
    )
    .add_systems(Update, publish_open
        .before(feathrise_editor_file_manager_model::shortcuts::ShortcutDrive)
        .in_set(SceneEditorSystemSet::Tasks));
}

fn publish_open(editor: Res<crate::resources::SceneEditorState>, mut state: ResMut<AssetShortcuts>) {
    let open = editor.open && !editor.close_requested;
    if open != state.open {
        state.open = open;
        if open && state.loaded { state.check_requested = true; }
    }
}
