//! 完整子场景作者入口；保存引用、整体位置与朝向，内部作者值始终留在源场景。

use feathrise_editor_scene_model::subscenes::{components, SubscenePanelPrepared};
mod resources;
mod scene;
mod systems;
mod numeric;
mod reference_coordinates;
mod scene_menu;
pub(crate) use systems::apply;
pub(crate) use resources::SubsceneEditorState;
pub(crate) use feathrise_editor_scene_model::subscenes::{ReferenceCoordinates, SceneReferenceCoordinates};
pub(crate) use scene::{panel, properties_panel, creation_button};
pub(crate) fn install(app: &mut bevy::prelude::App) {
    use bevy::prelude::*;
    app.init_resource::<SubsceneEditorState>()
        .add_systems(Update, reference_coordinates::clear_inactive.after(crate::SceneDocumentTransitionSet)
            .before(crate::SceneEditorSystemSet::Presentation))
        .add_systems(Update, (systems::input, numeric::input, scene_menu::rename).chain()
            .after(crate::ui::scene_context_menu::SceneMenuDispatch).in_set(crate::SceneEditorSystemSet::Input))
        .add_systems(Update, scene_menu::poll.in_set(crate::SceneEditorSystemSet::Tasks))
        .add_systems(Update, (systems::poll, systems::publish).chain().in_set(crate::SceneEditorSystemSet::Tasks))
        .add_systems(Update, systems::sync_creation.in_set(crate::SceneEditorSystemSet::Presentation))
        .add_systems(Update, systems::prepare_panel.in_set(SubscenePanelPrepared).in_set(crate::SceneEditorSystemSet::Presentation));
}
