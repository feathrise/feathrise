//! 空间笔刷的应用方式、完整请求身份和冻结手柄；不持有地形密度副本。
use super::super::placement_move::{MoveCamera, MoveHandle};
use crate::{authoring::EditorAuthoringSession, resources::SceneEditorState};
use bevy::prelude::*;
use feathrise_scene_content::SceneTerrainKind;

#[derive(Default, Reflect, GizmoConfigGroup)]
pub(crate) struct SpatialBrushGizmos; // 固定笔刷可移入地下，独立前置轮廓不改变普通地表刷圈；允许嵌入视口只读投影。

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ApplyMode {
    #[default]
    Point,
    Line,
    Path,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Mouse,
    Spatial,
    Point,
    Line,
    Path,
    Place,
    Start,
    End,
    Execute,
    Clear,
}

pub(crate) use feathrise_editor_scene_model::volume_sculpt::{
    SpatialBrushIdentity as Identity, SpatialBrushRequest,
};

pub(crate) fn capture_identity(editor: &SceneEditorState, session: &EditorAuthoringSession) -> Option<Identity> {
    let draft = session.draft.as_ref()?;
    (editor.open
        && !editor.close_requested
        && editor.tool.is_volume_sculpt()
        && editor.selected_scene_id.as_ref() == Some(&draft.scene_id)
        && draft.terrain_manifest().terrain.kind == SceneTerrainKind::SparseClipmap
        && super::super::super::authoring::terrain_documents::canvas_writable(session, editor))
        .then(|| Identity {
            scene_id: draft.scene_id.clone(),
            folder: draft.terrain_folder().to_owned(),
            revision: session.revision,
            terrain: session.terrain_revision,
            structure: session.placement_structure_revision,
            tool: editor.tool,
        })
}

pub(crate) fn request_matches(
    request: &SpatialBrushRequest,
    editor: &SceneEditorState,
    session: &EditorAuthoringSession,
) -> bool {
    capture_identity(editor, session).as_ref() == Some(&request.identity)
}

pub(super) struct SpatialDrag {
    pub identity: Identity,
    pub origin: Vec3,
    pub grabbed: Vec3,
    pub handle: MoveHandle,
    pub camera: MoveCamera,
    pub ui_size: Vec2,
    pub grid: f32,
}
