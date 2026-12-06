//! 稀疏地形点击绑定到放置中的墙 ID，迟到地面结果不能用于后来选中的对象。
use crate::authoring::{BoundaryEditState, EditorAuthoringSession};
use crate::viewport::vegetation_ground::GroundCursorTarget;

pub(super) fn placement_target(path_id: &str) -> GroundCursorTarget {
    GroundCursorTarget::BoundaryPoint { path_id: path_id.to_owned() }
}

pub(crate) fn clipmap_cursor_target(
    session: &EditorAuthoringSession,
    edit: Option<&BoundaryEditState>,
) -> Option<GroundCursorTarget> {
    let sketch = edit?.sketch.as_ref()?;
    let (scene, path) = session.selected_boundary_path.as_ref()?;
    (sketch.scene == *scene
        && sketch.revision == session.boundary_revision
        && sketch.path.id == *path
        && session.draft.as_ref()?.scene_id == *scene)
        .then(|| placement_target(path))
}
