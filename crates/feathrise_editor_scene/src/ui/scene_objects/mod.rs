//! 场景对象管理的UI、轻量作者事务及仅在F12生效的显示覆盖。

mod components;
mod resources;
mod scene;
mod metadata;
mod participation_previews;
mod systems;
mod scene_menu;
mod visibility;

pub(crate) use resources::SceneObjectState;
pub(crate) use scene_menu::{
    PlacementBatchAction, PlacementVisibilityAction, create_folder, move_folder, remove_empty_folder,
    queue_group_drop, queue_placement_batch, queue_scene_placement_visibility,
};
pub(crate) use metadata::{effective_metadata, effective_participation};
pub(crate) use scene::properties_panel;
pub(super) use scene::name_row;
pub(crate) use visibility::{ObjectVisibilityState, placement_base_visibility, restore_placement_base_visibility};

#[cfg(feature = "validation")]
pub(crate) fn name_input_for_validation(world: &mut bevy::prelude::World) -> Option<bevy::prelude::Entity> {
    use bevy::{prelude::*, ui::InteractionDisabled};
    world.query_filtered::<Entity, (With<components::ObjectInput>, Without<InteractionDisabled>)>()
        .single(world).ok()
}

pub(crate) fn install(app: &mut bevy::prelude::App) {
    use bevy::prelude::*;
    install_visibility_observers(app);
    app.init_resource::<SceneObjectState>()
        .add_systems(Update, scene_menu::input
            .after(crate::ui::scene_context_menu::SceneMenuDispatch)
            .after(systems::handle_objects).in_set(crate::SceneEditorSystemSet::Input))
        .add_systems(Update, systems::handle_objects
            .after(crate::authoring::placement_batch::handle_placement_batch)
            .before(crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard)
            .in_set(crate::SceneEditorSystemSet::Input))
        .add_systems(Update, systems::style_buttons.in_set(crate::SceneEditorSystemSet::Presentation))
        .add_systems(Update, visibility::sync_visibility
            .after(feathrise_editor_animation_model::assembly::AnimationSystems::Preview)
            .before(crate::ui::close::finish_scene_editor_close)
            .in_set(crate::SceneEditorSystemSet::Presentation));
}

fn install_visibility_observers(app: &mut bevy::prelude::App) {
    app.init_resource::<visibility::ObjectVisibilityState>()
        .add_observer(visibility::register_root)
        .add_observer(visibility::remove_root)
        .add_observer(visibility::register_deletion_suppression)
        .add_observer(visibility::remove_deletion_suppression)
        .add_observer(visibility::remember_external_visibility);
}

#[cfg(test)]
pub(crate) fn install_visibility_observers_for_tests(app: &mut bevy::prelude::App) {
    install_visibility_observers(app); // 夹具复用实际生产观察器，不伪造外部显隐票据。
}

#[cfg(test)]
pub(crate) fn sync_visibility_for_test(world: &mut bevy::prelude::World) {
    use bevy::ecs::system::RunSystemOnce;
    world.run_system_once(visibility::sync_visibility).unwrap();
}

pub(crate) fn visibility_restored(state: Option<&visibility::ObjectVisibilityState>) -> bool {
    state.is_none_or(|state| state.restored())
}

#[cfg(test)]
mod layout_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod builtin_visibility_tests;
#[cfg(test)]
mod preview_visibility_tests;
