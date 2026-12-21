//! 固定基础形状幽灵与空场景工作平面；真实场景继续消费现有后台光标的完整命中。

use bevy::{prelude::*, ui::RelativeCursorPosition};
use feathrise_editor_core::EditorSettings;

use super::{CUBOID_SELECTION, resources::BasicShapeState};
use crate::{
    authoring::EditorAuthoringSession,
    components::SceneEditorViewport,
    resources::{SceneEditorNumericScrubMouseGuard, SceneCursorHit, SceneEditorState, SceneEditorViewportState},
    types::EditorTool,
    viewport::placement_move::scene_move_camera,
};

pub(crate) fn is_cuboid_selection(editor: &SceneEditorState) -> bool {
    editor.tool == EditorTool::PlaceAsset
        && editor.selected_asset.as_deref() == Some(CUBOID_SELECTION)
}

/// 仅明确的零地形对象集合提供Y=0工作平面；加载在途、有隐藏地形或真实未命中均不回退。
pub(crate) fn work_plane_is_available(session: &EditorAuthoringSession) -> bool {
    session.draft.as_ref().is_some_and(|draft| {
        draft
            .manifest
            .terrains
            .as_ref()
            .is_some_and(|terrains| terrains.is_empty())
    })
}

pub(crate) fn plane_hit(ray: Ray3d) -> Option<Vec3> {
    if ray.direction.y.abs() < 0.0001 {
        return None;
    }
    let distance = -ray.origin.y / ray.direction.y;
    if !distance.is_finite() || !(0.0..=1_000_000.0).contains(&distance) {
        return None;
    }
    let point = ray.get_point(distance).with_y(0.0);
    point.is_finite().then_some(point)
}

pub(super) fn update_preview(
    mut state: ResMut<BasicShapeState>,
    (editor, cursor_hit): (Res<SceneEditorState>, Res<SceneCursorHit>),
    session: Res<EditorAuthoringSession>,
    viewport: Option<Res<SceneEditorViewportState>>,
    guard: Res<SceneEditorNumericScrubMouseGuard>,
    settings: Res<EditorSettings>,
    keyboard: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    nodes: Query<(&RelativeCursorPosition, &ComputedNode), With<SceneEditorViewport>>,
    snap: Option<Res<crate::viewport::snapping::MeshSnapCursor>>,
    mode: Option<Res<crate::viewport::modes::ViewportModeState>>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    workspace: Option<Res<feathrise_editor_core::PresetWorkspaceState>>,
    transform_input: Option<Res<crate::ui::placement_transform::PlacementTransformInputState>>,
    mut preview: ResMut<feathrise_editor_scene_model::placement::BasicShapePreview>,
) {
    state.work_plane = None; // 工作平面必须每帧重新证明当前相机、视口和场景身份。
    let adding = is_cuboid_selection(&editor);
    let target = state.placement_target(&session);
    // 复制后重定位和“吸附地面”可复用同一空图平面，但必须核对冻结的完整记录身份。
    let relocation_origin = transform_input.as_deref().and_then(|input| {
        let (map, index, id, structure, revision) = input.relocation_ground_identity()?;
        let draft = session.draft.as_ref()?;
        (map == &draft.scene_id
            && structure == session.placement_structure_revision
            && revision == session.revision
            && work_plane_is_available(&session))
        .then_some(())?;
        draft
            .placements
            .placements
            .get(index)
            .filter(|record| record.id == id && record.asset_target.is_builtin())
            .map(|record| record.translation)
    });
    let point = (|| {
        if !editor.open
            || ((!adding || target.is_none()) && relocation_origin.is_none())
            || state.owns_mouse()
            || guard.blocked()
            || editor.close_requested
            || editor.scene_transition_in_progress
            || editor.new_scene_dialog_open
            || editor.suppress_world_pick_this_frame
            || session.saving
            || windows.single().is_ok_and(|window| !window.focused)
            || workspace.as_ref().is_some_and(|workspace| {
                workspace.active_tab != feathrise_editor_core::PresetWorkspaceTab::Scene
            })
            || mouse.any_pressed([MouseButton::Right, MouseButton::Middle])
            || mode.as_ref().is_some_and(|mode| mode.pointer_over_controls)
        {
            return None;
        }
        let draft = session.draft.as_ref()?;
        if editor.selected_scene_id.as_ref() != Some(&draft.scene_id) {
            return None;
        }
        let viewport = viewport.as_deref()?;
        if viewport.framed_scene_id.as_ref() != Some(&draft.scene_id) {
            return None;
        }
        let (cursor, node) = nodes.single().ok()?;
        if !cursor.cursor_over() {
            return None;
        }
        if work_plane_is_available(&session) {
            let ray = scene_move_camera(&editor, viewport, node.inverse_scale_factor())?
                .ray(cursor.normalized?)?;
            let point = plane_hit(ray)?;
            let snap = settings.editor_snapping.translation_snap(
                keyboard.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]),
                relocation_origin.unwrap_or([0.0; 3]),
            );
            let point = Vec3::from_array(snap.horizontal(point.to_array())?);
            state.work_plane = Some((draft.scene_id.clone(), session.revision, point));
            return Some(point);
        }
        if let Some(snap) = snap.as_deref().filter(|snap| snap.requires_query()) {
            snap.preview
        } else {
            cursor_hit.cursor_world
        }
    })();
    preview.target = target;
    preview.point = point.filter(|_| adding);
}
