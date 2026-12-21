//! 把场景私有的画布、动画选择和草稿身份借给同一工作台的预览系统。
use bevy::prelude::*;
use feathrise_editor_scene_model::embedded::overlays::{PreviewScene, OverlaySources, SurfaceTrailRead};
use crate::{
    SceneEditorState, authoring::EditorAuthoringSession, ui::sidebars::SceneEditorSidebarState,
    viewport::SurfaceStrokeTrail,
};

pub(crate) fn install(app: &mut App) {
    app.insert_resource(OverlaySources {
        scene: |world| {
            let session = world.get_resource::<EditorAuthoringSession>()?;
            Some(PreviewScene {
                id: session.draft.as_ref().map(|draft| draft.scene_id.as_str()),
                revision: session.revision,
                surface_revision: session.surface_revision,
            })
        },
        surface: |world| world.get_resource::<SurfaceStrokeTrail>().map(|trail| trail as &dyn SurfaceTrailRead),
        tree_visible: |world| {
            world.get_resource::<SceneEditorState>().is_some_and(|editor| editor.open)
                && world.get_resource::<SceneEditorSidebarState>().is_some_and(SceneEditorSidebarState::scene_tree_visible)
        },
        animation_selection: crate::ui::placement_transform::animation_controller::selected_controller_placement,
    });
}
