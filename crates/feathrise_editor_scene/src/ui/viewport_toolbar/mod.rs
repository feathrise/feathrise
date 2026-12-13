//! 场景视口的同排视图切换与上下文参数；原动作和数值输入桥仍是唯一业务入口。

mod components;
mod scene;
mod wrapping;
mod presentation;
mod input;
mod selection_color;

use bevy::prelude::*;

pub(super) use components::{ViewportBrushParameters, ViewportToolbarScroll};
#[cfg(feature = "validation")]
pub(super) use components::ViewportToolbarExpandButton;
#[cfg(test)]
pub(super) use scene::viewport_toolbar;
pub(crate) use scene::{control_group, control_surface, control_text, viewport_toolbar_for};
#[cfg(any(test, feature = "validation"))]
pub(crate) use components::ViewportToolbarShell;
pub(crate) fn install(app: &mut bevy::prelude::App) {
    wrapping::install(app);
    selection_color::install(app);
    app.add_systems(Update, input::handle.in_set(crate::SceneEditorSystemSet::Input)
        .after(feathrise_editor_ui::update_editor_button_clicks)
        .after(crate::ui::asset_preview::AssetPreviewInputSet)
        .after(crate::authoring::mesh_edit::MeshEditInput)
        .before(crate::viewport::placement_move::handle_placement_move)
        .before(crate::viewport::control_editor_viewport));
    app.add_systems(bevy::prelude::Update, presentation::sync.in_set(crate::SceneEditorSystemSet::Presentation));
}

#[cfg(test)]
mod tests;
