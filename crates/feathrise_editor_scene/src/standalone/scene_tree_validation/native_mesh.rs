//! 场景中的源 GLB 走公共网格工作台；验收实际表面、历史和同源实例。

use super::{
    ASSET_PATH, MAIN_ASSET_PATH, MAIN_MODEL, MODEL, StartupScreenshot, check_ready, key, main_mesh_only, move_cursor, pointer_click, request_screenshot,
};
use crate::{
    authoring::{
        EditorAuthoringSession, EditorCommand,
        mesh_edit::{MeshEditState, MeshElementKind},
    },
    components::SceneEditorViewport,
    resources::{SceneEditorState, SceneEditorViewportState},
    standalone::validation_fixture::key_state,
    viewport::placement_move::MoveCamera,
};
use bevy::{
    input::{ButtonState, keyboard::Key},
    math::DVec2,
    prelude::*,
    ui::{RelativeCursorPosition, UiGlobalTransform},
    window::PrimaryWindow,
};
use feathrise_editor_animation_model::types::EmbeddedNodeIndex;
use feathrise_scene::ScenePlacementInstance;
use serde_json::{Value, json};
use std::fs;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::standalone::validation_fixture) enum Step {
    Enter,
    Base,
    Pick(u8),
    Selected,
    ElementsCapture,
    Start,
    Move,
    Preview,
    PreviewCapture,
    Cancel,
    Committed,
    ReleaseUndo,
    Undone,
    ReleaseRedo,
    Redone,
    Switch,
    Finished,
}

#[derive(Resource, Default)]
struct Witness {
    cursor: DVec2,
    pick: DVec2,
    undo_len: usize,
    counts: [usize; 3],
    kind: usize,
    element: usize,
    affected: Vec<usize>,
    cancelled: bool,
    original: Vec<u8>,
    before: Vec<[f32; 3]>,
    stage_before: Vec<[f32; 3]>,
    after: Vec<[f32; 3]>,
    operations: Vec<Value>,
}

pub(super) fn begin() -> Step {
    Step::Enter
}

fn target() -> (&'static str, &'static str) {
    if main_mesh_only() { (MAIN_MODEL, MAIN_ASSET_PATH) } else { (MODEL, ASSET_PATH) }
}

fn element_kind(index: usize) -> MeshElementKind {
    [MeshElementKind::Vertex, MeshElementKind::Edge, MeshElementKind::Face][index]
}

pub(super) fn advance(world: &mut World, step: &mut Step) -> Result<Option<Value>, String> {
    if !world.contains_resource::<Witness>() {
        world.init_resource::<Witness>();
    }
    world
        .resource_scope(|world, mut witness: Mut<Witness>| advance_inner(world, step, &mut witness))
}

fn advance_inner(
    world: &mut World,
    step: &mut Step,
    witness: &mut Witness,
) -> Result<Option<Value>, String> {
    let window = world
        .query_filtered::<Entity, With<PrimaryWindow>>()
        .single(world)
        .map_err(|_| "场景源网格验收缺少窗口")?;
    *step = match *step {
        Step::Enter => {
            let Some((cursor, over)) = canvas(world) else {
                return Ok(None);
            };
            if !over {
                move_cursor(world, window, cursor);
                return Ok(None);
            }
            let Some(before) = instance_positions(world, target().0) else {
                return Ok(None);
            };
            let path = feathrise_editor_core::editor_project_paths()
                .ok_or("缺少夹具资产根")?
                .asset_root()
                .join(target().1);
            witness.original = fs::read(path).map_err(|error| error.to_string())?;
            witness.before = before;
            witness.cursor = cursor;
            witness.undo_len = world.resource::<EditorAuthoringSession>().undo.len();
            key(world, KeyCode::Tab, Key::Tab, None)?;
            Step::Base
        }
        Step::Base => {
            let state = world.resource::<MeshEditState>();
            // 目标认领早于异步工作网格就绪，拾取须等待公共输入条件成立。
            if !state.input_ready() || state.native_node().is_none() || state.moving() {
                return Ok(None);
            }
            Step::Pick(0)
        }
        Step::Pick(frame) => {
            if frame == 0 {
                let state = world.resource::<MeshEditState>();
                if !state.input_ready() || state.kind != element_kind(witness.kind) {
                    return Ok(None);
                }
                let Some((element, cursor, affected)) = pick_target(world) else { return Ok(None); };
                witness.element = element;
                witness.pick = cursor;
                witness.affected = affected;
            }
            let mut pending = Some((witness.pick, frame));
            pointer_click(world, &mut pending, window, witness.pick, MouseButton::Left);
            pending.map_or(Step::Selected, |(_, next)| Step::Pick(next))
        }
        Step::Selected => {
            let state = world.resource::<MeshEditState>();
            if !state.selected_only(element_kind(witness.kind), witness.element) {
                return Err(format!("场景源网格未通过窗口选中单个{:?} {}，当前数量 {}",
                    element_kind(witness.kind), witness.element, state.selected_count()));
            }
            witness.counts[witness.kind] = state.selected_count();
            let Some(before) = instance_positions(world, target().0) else { return Ok(None); };
            witness.stage_before = before;
            if witness.kind == 2 {
                request_screenshot(world, "scene-glb-mesh-elements.png")?;
                Step::ElementsCapture
            } else {
                move_cursor(world, window, witness.cursor);
                Step::Start
            }
        }
        Step::ElementsCapture => {
            if !screenshot_done(world)? {
                return Ok(None);
            }
            move_cursor(world, window, witness.cursor);
            Step::Start
        }
        Step::Start => {
            key(world, KeyCode::KeyG, Key::Character("g".into()), None)?;
            Step::Move
        }
        Step::Move => {
            if !world.resource::<MeshEditState>().moving() {
                return Ok(None);
            }
            move_cursor(world, window, witness.cursor + DVec2::new(35.0, 15.0));
            Step::Preview
        }
        Step::Preview => {
            if !world.resource::<MeshEditState>().moving() {
                return Err("场景源网格的移动意外退出".into());
            }
            if instance_positions(world, target().0).is_none_or(|positions| positions == witness.stage_before)
            {
                return Ok(None);
            }
            if !witness.cancelled {
                request_screenshot(world, "scene-glb-mesh-drag.png")?;
                Step::PreviewCapture
            } else {
                key(world, KeyCode::Enter, Key::Enter, None)?;
                Step::Committed
            }
        }
        Step::PreviewCapture => {
            if !screenshot_done(world)? {
                return Ok(None);
            }
            key(world, KeyCode::Escape, Key::Escape, None)?;
            Step::Cancel
        }
        Step::Cancel => {
            if world.resource::<MeshEditState>().moving()
                || instance_positions(world, target().0)
                    .is_none_or(|positions| positions != witness.stage_before)
            {
                return Ok(None);
            }
            if world.resource::<EditorAuthoringSession>().undo.len() != witness.undo_len + witness.kind {
                return Err("取消场景源网格预览不应增加历史".into());
            }
            witness.cancelled = true;
            move_cursor(world, window, witness.cursor);
            Step::Start
        }
        Step::Committed => {
            let session = world.resource::<EditorAuthoringSession>();
            if session.source_glb_busy
                || session.undo.len() != witness.undo_len + witness.kind + 1
                || !matches!(
                    session.undo.last(),
                    Some(EditorCommand::SourceGlbsChanged { .. })
                )
            {
                return Ok(None);
            }
            let Some(positions) = instance_positions(world, target().0) else {
                return Ok(None);
            };
            if positions == witness.stage_before {
                return Ok(None);
            }
            let changed: Vec<_> = witness.stage_before.iter().zip(&positions).enumerate()
                .filter_map(|(index, (before, after))| (before != after).then_some(index)).collect();
            if positions.len() != witness.stage_before.len() || changed != witness.affected {
                return Err(format!("{:?}移动的源顶点与真实选区不符：预期 {:?}，实际 {:?}",
                    element_kind(witness.kind), witness.affected, changed));
            }
            witness.after = positions;
            let path = feathrise_editor_core::editor_project_paths()
                .ok_or("缺少夹具资产根")?
                .asset_root()
                .join(target().1);
            if fs::read(path).map_err(|error| error.to_string())? != witness.original {
                return Err("场景源网格保存前不应提前写入源文件".into());
            }
            chord(world, window, KeyCode::KeyZ, "z", ButtonState::Pressed);
            Step::ReleaseUndo
        }
        Step::ReleaseUndo => {
            chord(world, window, KeyCode::KeyZ, "z", ButtonState::Released);
            Step::Undone
        }
        Step::Undone => {
            if world.resource::<EditorAuthoringSession>().undo.len() != witness.undo_len + witness.kind
                || instance_positions(world, target().0)
                    .is_none_or(|positions| positions != witness.stage_before)
            {
                return Ok(None);
            }
            chord(world, window, KeyCode::KeyY, "y", ButtonState::Pressed);
            Step::ReleaseRedo
        }
        Step::ReleaseRedo => {
            chord(world, window, KeyCode::KeyY, "y", ButtonState::Released);
            Step::Redone
        }
        Step::Redone => {
            if world.resource::<EditorAuthoringSession>().undo.len() != witness.undo_len + witness.kind + 1
                || instance_positions(world, target().0)
                    .is_none_or(|positions| positions != witness.after)
            {
                return Ok(None);
            }
            witness.operations.push(json!({
                "kind":(["vertex", "edge", "face"][witness.kind]), "element":witness.element,
                "affected_source_vertices":witness.affected, "before":witness.stage_before,
                "after":witness.after, "undo_restored":true, "redo_restored":true,
            }));
            if witness.kind < 2 {
                witness.kind += 1;
                Step::Switch
            } else {
                Step::Finished
            }
        }
        Step::Finished => {
            let Some(instances) = all_instances(world) else {
                return Ok(None);
            };
            // 草稿只投影到选中实例，其他同源实例在保存后才由正式加载链统一换代。
            if instances.iter().any(|(id, positions)| {
                positions != if id == target().0 { &witness.after } else { &witness.before }
            }) {
                return Ok(None);
            }
            return Ok(Some(json!({"startup":{"native_mesh":{
                "path":target().1,"selection_counts":witness.counts,"before":witness.before,
                "after":witness.after,"cancel_restored":true,"undo_redo_restored":true,
                "source_untouched_before_save":true,"rendered_instances":instances.len(),"operations":witness.operations,
            }}})));
        }
        Step::Switch => {
            let state = world.resource::<MeshEditState>();
            if !state.input_ready() { return Ok(None); }
            if state.kind == element_kind(witness.kind) {
                Step::Pick(0)
            } else {
                let (code, character) = if witness.kind == 1 { (KeyCode::Digit2, "2") } else { (KeyCode::Digit3, "3") };
                key(world, code, Key::Character(character.into()), None)?;
                Step::Switch // 草稿重建后才接受按键；未完成切换时继续通过同一输入入口重试。
            }
        }
    };
    Ok(None)
}

fn pick_target(world: &mut World) -> Option<(usize, DVec2, Vec<usize>)> {
    let (layout, node) = world.query_filtered::<(&UiGlobalTransform, &ComputedNode), With<SceneEditorViewport>>()
        .single(world).ok()?;
    let (center, size, inverse_scale) = (layout.translation, node.size(), node.inverse_scale_factor());
    let camera = MoveCamera::new(world.resource::<SceneEditorState>(),
        world.resource::<SceneEditorViewportState>(), inverse_scale)?;
    let (index, screen, affected) = world.resource::<MeshEditState>().validation_pick_target(camera)?;
    Some((index, (center + screen * size).as_dvec2(), affected))
}

fn chord(world: &mut World, window: Entity, code: KeyCode, character: &str, state: ButtonState) {
    if state == ButtonState::Pressed {
        key_state(world, window, KeyCode::ControlLeft, Key::Control, state);
    }
    key_state(world, window, code, Key::Character(character.into()), state);
    if state == ButtonState::Released {
        key_state(world, window, KeyCode::ControlLeft, Key::Control, state);
    }
}

fn screenshot_done(world: &mut World) -> Result<bool, String> {
    let Some(result) = world
        .get_resource_mut::<StartupScreenshot>()
        .and_then(|mut capture| check_ready(&mut capture.0))
    else {
        return Ok(false);
    };
    result?;
    world.remove_resource::<StartupScreenshot>();
    Ok(true)
}

fn canvas(world: &mut World) -> Option<(DVec2, bool)> {
    let (layout, cursor) = world
        .query_filtered::<(&UiGlobalTransform, &RelativeCursorPosition), With<SceneEditorViewport>>(
        )
        .single(world)
        .ok()?;
    Some((layout.translation.as_dvec2(), cursor.cursor_over()))
}

fn instance_positions(world: &mut World, id: &str) -> Option<Vec<[f32; 3]>> {
    let root = world
        .query::<(Entity, &ScenePlacementInstance)>()
        .iter(world)
        .find_map(|(root, instance)| {
            (instance.scene_id().as_str() == "M1-SAMPLE"
                && instance.id() == id
                && instance.asset_path() == target().1
                && instance.is_active())
            .then_some(root)
        })?;
    let node = if main_mesh_only() {
        root // 主场景原生节点由直接图元的活动摆放根承载。
    } else {
        world.query::<&Children>().query(world).iter_descendants(root)
            .find(|&entity| world.get::<EmbeddedNodeIndex>(entity).is_some_and(|node| node.0 == 0))?
    };
    let mut pending = vec![node];
    let mut result = None;
    while let Some(entity) = pending.pop() {
        if let Some(children) = world.get::<Children>(entity) {
            pending.extend(children.iter());
        }
        if !world
            .get::<InheritedVisibility>(entity)
            .is_some_and(|visible| visible.get())
        {
            continue;
        }
        let Some(mesh) = world
            .get::<Mesh3d>(entity)
            .and_then(|handle| world.resource::<Assets<Mesh>>().get(&handle.0))
        else {
            continue;
        };
        let bevy::mesh::VertexAttributeValues::Float32x3(positions) =
            mesh.attribute(Mesh::ATTRIBUTE_POSITION)?
        else {
            return None;
        };
        if result.replace(positions.clone()).is_some() {
            return None;
        } // 该夹具只有一个图元。
    }
    result
}

fn all_instances(world: &mut World) -> Option<Vec<(String, Vec<[f32; 3]>)>> {
    let ids: &[&str] = if main_mesh_only() { &[MAIN_MODEL] } else { &[MODEL, "scene-tree-group-0", "scene-tree-group-1"] };
    ids.iter().copied()
        .map(|id| Some((id.to_owned(), instance_positions(world, id)?)))
        .collect()
}

pub(super) fn reopened(world: &mut World) -> Option<Value> {
    let instances = all_instances(world)?;
    let positions = &instances.first()?.1;
    instances.iter().all(|(_, value)| value == positions).then(
        || json!({"path":target().1,"positions":positions,"rendered_instances":instances.len()}),
    )
}
