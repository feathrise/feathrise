//! 交互侧栏的常驻目录和只读反馈；场景工具使用原作者事务。

mod components;
mod directory;
mod motion_triggers;
pub(crate) mod project_rules;
mod resources;
mod scene;
mod systems;
mod types;

use crate::SceneEditorSystemSet;
use bevy::prelude::*;

pub(crate) use resources::GameplaySidebarState;
pub(crate) use scene::gameplay_tools_panel;
pub(crate) use types::GameplaySidebarPage;

pub(crate) fn install(app: &mut App) {
    project_rules::install(app);
    motion_triggers::install(app);
    app.init_resource::<GameplaySidebarState>()
        .add_systems(
            Update,
            systems::handle_tabs
                .after(SceneEditorSystemSet::Input)
                .before(crate::viewport::modes::sync_mode)
                .before(SceneEditorSystemSet::Tasks),
        )
        .add_systems(
            Update,
            (
                systems::sync_pages,
                systems::sync_feedback,
            )
                .chain()
                .before(feathrise_editor_scene_model::portals::PortalListsPrepared)
                .in_set(SceneEditorSystemSet::Presentation),
        );
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) fn install_snapshot_presentation(app: &mut App) {
    app.init_resource::<resources::GameplaySidebarState>()
        .add_systems(Update, systems::sync_pages);
}
