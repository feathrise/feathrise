//! 场景资源只负责取得实际相机，手柄与投影使用公共实现。

use super::super::systems::editor_camera_pose;
use crate::resources::{SceneEditorState, SceneEditorViewportState};
use feathrise_editor_animation_model::gizmo::GizmoCamera;
pub(crate) use feathrise_editor_animation_model::gizmo::handles::{
    MoveCamera, MoveSample, handle_point, handle_translation, handle_translation_mode,
};
#[cfg(test)]
pub(super) use feathrise_editor_animation_model::gizmo::{handles::plane_corners, transform::move_plane_corners};

pub(crate) fn scene_move_camera(
    editor: &SceneEditorState,
    viewport: &SceneEditorViewportState,
    inverse_scale: f32,
) -> Option<MoveCamera> {
    let size = viewport.render_size.as_vec2();
    if !size.is_finite()
        || size.min_element() < 1.0
        || !inverse_scale.is_finite()
        || inverse_scale <= 0.0
    {
        return None;
    }
    let (projection, transform) = editor_camera_pose(editor.orthographic, viewport);
    GizmoCamera::from_view(projection, transform.to_matrix(), size, inverse_scale).map(MoveCamera)
}

#[cfg(test)]
pub(crate) use feathrise_editor_animation_model::gizmo::axis_scalar;
