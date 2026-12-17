//! 放置空气墙只消费实际地面点击，保持异步射线的按下位置及墙身份。
use super::helpers::placing;
use crate::authoring::{BoundaryEditState, EditorAuthoringSession, terrain_ground::TerrainGroundCursor};
use crate::components::SceneEditorViewport;
use crate::resources::{SceneCursorHit, SceneEditorState};
use crate::viewport::vegetation_ground::VegetationGroundCursor;
use bevy::{input_focus::InputFocus, prelude::*, ui::RelativeCursorPosition};
use feathrise_editor_ui::ActiveNumericInput;
use feathrise_scene::{ClipmapGroundHit, DynamicClipmapGroundSurface};

pub(crate) struct BoundaryTerrainClick {
    ticket: u64,
    wall: String,
}

pub(crate) fn edit_boundary_from_viewport(
    mouse: Res<ButtonInput<MouseButton>>,
    focus: Option<Res<InputFocus>>,
    numeric: Option<Res<ActiveNumericInput>>,
    text_inputs: Query<(), With<bevy::text::EditableText>>,
    viewport_node: Query<&RelativeCursorPosition, With<SceneEditorViewport>>,
    mut editor: ResMut<SceneEditorState>,
    mut cursor_hit: ResMut<SceneCursorHit>,
    session: Res<EditorAuthoringSession>,
    mut edit: ResMut<BoundaryEditState>,
    surface: Option<Res<DynamicClipmapGroundSurface>>,
    mut ground: Option<ResMut<VegetationGroundCursor>>,
    mode: Option<Res<crate::viewport::modes::ViewportModeState>>,
    terrain_cursor: Option<Res<TerrainGroundCursor>>,
    mut terrain_click: Local<Option<BoundaryTerrainClick>>,
    guards: (
        Option<Res<crate::resources::SceneEditorNumericScrubMouseGuard>>,
        Option<Res<crate::resources::SceneBrowserState>>,
        Option<Res<crate::resources::SceneBrowserDragState>>,
        Option<Res<crate::authoring::TerrainExternalChangeState>>,
    ),
) {
    let (Some(sketch), Some(draft)) = (edit.sketch.as_mut(), session.draft.as_ref()) else {
        *terrain_click = None;
        if let Some(ground) = ground.as_deref_mut() {
            ground.cancel_boundary_click();
        }
        return;
    };
    if !placing(&editor, mode.as_deref())
        || editor.new_scene_dialog_open
        || editor.close_requested
        || editor.save_requested
        || session.saving
        || editor.selected_scene_id.as_ref() != Some(&draft.scene_id)
        || sketch.scene != draft.scene_id
        || sketch.revision != session.boundary_revision
        || !session.selected_boundary_path.as_ref().is_some_and(|(scene,id)| *scene == sketch.scene && *id == sketch.path.id)
    {
        *terrain_click = None;
        if let Some(ground) = ground.as_deref_mut() {
            ground.cancel_boundary_click();
        }
        return;
    }
    let hovered = viewport_node
        .single()
        .is_ok_and(|cursor| cursor.cursor_over());
    let text_focused = focus
        .as_ref()
        .and_then(|focus| focus.get())
        .is_some_and(|entity| text_inputs.contains(entity))
        || numeric.as_ref().is_some_and(|input| input.entity.is_some());
    let blocked = editor.suppress_world_pick_this_frame
        || mode.as_ref().is_some_and(|mode| mode.pointer_over_controls)
        || guards.0.as_ref().is_some_and(|guard| guard.blocked())
        || guards
            .1
            .as_ref()
            .is_some_and(|browser| browser.dialog.is_some())
        || guards
            .2
            .as_ref()
            .is_some_and(|drag| drag.blocks_other_mouse())
        || guards
            .3
            .as_ref()
            .is_some_and(|terrain| terrain.modal_open());
    if !hovered || text_focused || blocked {
        *terrain_click = None;
        if let Some(ground) = ground.as_deref_mut() {
            ground.cancel_boundary_click();
        }
        return; // 阻塞帧仍运行取消逻辑，不能在解锁后消费旧点击。
    }

    let world = if draft.manifest.terrain.kind == feathrise_scene_content::SceneTerrainKind::SparseClipmap {
        let (Some(snapshot), Some(ground)) = (surface.as_ref().and_then(|s| s.snapshot.as_ref()), ground.as_deref_mut()) else {
            return;
        };
        let target = super::cursor::placement_target(&sketch.path.id);
        match ground.take_author_click_result(snapshot, &draft.scene_id, target, session.revision) {
            Some(ClipmapGroundHit::Hit(point)) => Some(point),
            Some(ClipmapGroundHit::Miss) => {
                editor.status = "本次空气墙点击未命中地形".into();
                None
            }
            Some(ClipmapGroundHit::Failed) => {
                editor.status = "空气墙地形查询失败，本次点击未落点".into();
                None
            }
            _ => None,
        }
    } else if draft.manifest.terrains.is_some() {
        let ticket = terrain_cursor.as_deref().and_then(TerrainGroundCursor::input_authority);
        if mouse.just_pressed(MouseButton::Left) {
            *terrain_click = ticket.map(|ticket| BoundaryTerrainClick { ticket, wall: sketch.path.id.clone() });
        }
        if !terrain_click.as_ref().is_some_and(|click| Some(click.ticket) == ticket && click.wall == sketch.path.id) {
            *terrain_click = None;
            return;
        }
        // 射线可以在松键后完成。消费冻结点击一次，悬停显示点不充当落点。
        let Some(point) = cursor_hit.ground_click_world.take() else { return; };
        *terrain_click = None;
        Some(point)
    } else if mouse.just_pressed(MouseButton::Left) {
        cursor_hit.cursor_world
    } else {
        None
    };
    let Some(world) = world.filter(|point| point.is_finite()) else { return; };
    // 独立地形可超出空场景的初始范围，落点以本次真实命中为准。
    editor.status = match sketch.push_point(world) {
        Ok(()) => format!("已落 {} 点 · {} · Esc 取消", sketch.path.points.len(), sketch.hint()),
        Err(error) => format!("{error} · {}", sketch.hint()),
    };
}

#[cfg(test)]
#[path = "edit/clipmap_tests.rs"]
mod clipmap_tests;
