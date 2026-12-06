//! 空气墙的独立对象属性、视口引导和创作操作。
mod components;
mod scene;
mod systems;

use bevy::prelude::*;

pub(crate) use scene::{creation_controls, properties};

#[derive(Resource, Default)]
pub(super) struct PanelState {
    // 名称显式提交，失焦或换选时不能写到另一堵墙。
    name_target: Option<(feathrise_scene_content::SceneId, String)>,
}

pub(crate) fn install(app: &mut App) {
    app.init_resource::<PanelState>()
        .add_systems(
            Update,
            systems::actions.in_set(crate::SceneEditorSystemSet::Input),
        )
        .add_systems(
            Update,
            (scene::setup, systems::sync, scene::setup_hint, scene::sync_hint).chain()
                .after(crate::ui::scene_inspector::sync_selected_tool_properties)
                .in_set(crate::SceneEditorSystemSet::Presentation),
        );
}

#[cfg(test)]
pub(crate) fn install_snapshot_presentation(app: &mut App) {
    app.init_resource::<PanelState>()
        .init_resource::<bevy::input_focus::InputFocus>()
        .add_systems(Update, (scene::setup, systems::sync).chain()
            .after(crate::ui::scene_inspector::sync_selected_tool_properties)
            .in_set(crate::SceneEditorSystemSet::Presentation));
}
