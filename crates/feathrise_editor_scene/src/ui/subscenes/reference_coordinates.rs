//! 文档之间切换和关闭时丢弃不再匹配的引用坐标。
use crate::resources::SceneEditorState;
use bevy::prelude::*;
use super::SceneReferenceCoordinates;

pub(super) fn clear_inactive(mut editor: ResMut<SceneEditorState>, mut coordinates: ResMut<SceneReferenceCoordinates>) {
    let reset = editor.reset_reference_coordinates;
    if reset { editor.reset_reference_coordinates = false; }
    if coordinates.current.as_ref().is_some_and(|frame| {
        reset || !editor.open || editor.selected_scene_id.as_ref() != Some(&frame.scene)
    }) {
        coordinates.current = None;
    }
    if editor.pending_reference_coordinates.as_ref().is_some_and(|frame| {
        editor.pending_scene_transition.as_ref() != Some(&frame.scene)
    }) {
        editor.pending_reference_coordinates = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use feathrise_editor_scene_model::subscenes::ReferenceCoordinates;
    use feathrise_scene_content::{SceneId, SceneInstanceId, SceneInstancePath};

    #[test]
    fn reference_coordinates_cancel_and_independent_entry_clear_stale_frames() {
        let mut app = App::new();
        app.init_resource::<SceneReferenceCoordinates>();
        let a = SceneId::parse("SCENE-ref-parent").unwrap();
        let b = SceneId::parse("SCENE-ref-source").unwrap();
        let frame = ReferenceCoordinates {
            scene: b.clone(),
            path: SceneInstancePath::root(a.clone()).child(SceneInstanceId::parse("copy").unwrap()),
            world_from_scene: Mat4::from_translation(Vec3::X * 4.),
        };
        let mut editor = SceneEditorState { open: true, selected_scene_id: Some(a), ..default() };
        editor.queue_scene_transition(b.clone(), "按引用进入");
        editor.pending_reference_coordinates = Some(frame.clone());
        editor.cancel_pending_scene_transition();
        assert!(editor.pending_reference_coordinates.is_none());
        editor.queue_scene_transition(b.clone(), "按引用进入");
        editor.pending_reference_coordinates = Some(frame.clone());
        editor.queue_scene_transition(b.clone(), "独立进入");
        assert!(editor.pending_reference_coordinates.is_none());

        let mut coordinates = app.world_mut().resource_mut::<SceneReferenceCoordinates>();
        coordinates.adopt(&b, Some(frame.clone()));
        assert_eq!(coordinates.world_from_scene(&b), frame.world_from_scene);
        coordinates.adopt(&b, None);
        assert_eq!(coordinates.world_from_scene(&b), Mat4::IDENTITY);
    }
}
