//! 场景树共用固定行池显示水域、植被、地表作者层、空气墙及角色内容。

mod components;
mod catalog;
mod eyes;
mod focus;
mod inventory;
mod resources;
mod reveal;
mod rows;
mod runtime_eyes;
mod scene;
mod selection;
mod systems;
mod types;

pub(crate) use resources::{LayerCategoryVisibility, SceneLayerSelection, LayerEyes, LayerEyes as WaterLayerEyes};
pub(crate) use eyes::{SceneLayerEyeTarget, SceneLayerEyesRequest};
pub(in crate::ui) use runtime_eyes::DrawRoots;
pub(in crate::ui) use resources::LayerTreeFolds;
pub(crate) use types::AuthorLayerCategory;
pub(crate) use reveal::tree_key;
pub(in crate::ui) use components::VegetationRowToggle;
#[cfg(feature = "validation")]
pub(crate) use components::{StillWaterRowToggle, SurfaceRowToggle};
pub(crate) use catalog::VegetationCatalogAssets;
pub(in crate::ui) use {inventory::LayerInventory, rows::object as tree_object, types::LayerList};
pub(in crate::ui) use inventory::{surface_source, vegetation_source};
pub(crate) use scene::panel;
pub(crate) use selection::{LayerSelectionContext, select};
pub(in crate::ui) use selection::request_cold_layer;
pub(in crate::ui) use systems::input as read_tree_selection;

pub(crate) fn install(app: &mut bevy::prelude::App) {
    use bevy::prelude::*;
    runtime_eyes::install(app);
    app.init_resource::<SceneLayerSelection>()
        .init_resource::<resources::LayerFocusState>()
        .init_resource::<resources::LayerTreeFolds>()
        .init_resource::<LayerInventory>()
        .init_resource::<LayerCategoryVisibility>()
        .init_resource::<SceneLayerEyesRequest>()
        .add_systems(Update, eyes::apply.before(crate::viewport::poll_layer_candidates)
            .in_set(crate::SceneEditorSystemSet::Tasks))
        .add_systems(Update, focus::update.after(crate::ui::scene_context_menu::SceneMenuDispatch)
            .in_set(crate::SceneEditorSystemSet::Input))
        .add_systems(Update, (crate::ui::water_layers::handle_scene_menu, crate::ui::vegetation_layers::handle_scene_menu)
            .after(crate::ui::scene_context_menu::SceneMenuDispatch)
            .in_set(crate::SceneEditorSystemSet::Input))
        .add_systems(Update, systems::input
            .after(crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard)
            .before(crate::ui::scene_context_menu::SceneMenuDispatch)
            .in_set(crate::SceneEditorSystemSet::Input))
        .add_systems(Update, (systems::fold_sections, systems::toggle_categories, systems::toggle_layer_members)
            .after(crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard)
            .in_set(crate::SceneEditorSystemSet::Input))
        .add_systems(Update, systems::refresh_selection
            .after(crate::game_authoring::scene_interaction::SceneInteractionAdoption)
            .before(crate::viewport::poll_layer_candidates).in_set(crate::SceneEditorSystemSet::Tasks))
        .add_systems(Update, (systems::sync, systems::sync_vegetation_toggles, systems::sync_section_arrows, systems::sync_category_toggles,
            crate::authoring::layer_categories::sync_layer_category_preview,
            crate::authoring::layer_categories::sync_source_layer_preview).chain()
            .in_set(crate::SceneEditorSystemSet::Presentation));
}

#[cfg(test)]
pub(crate) mod tests;
#[cfg(test)]
mod cold_vegetation_tests;
#[cfg(test)]
mod surface_catalog_tests;
