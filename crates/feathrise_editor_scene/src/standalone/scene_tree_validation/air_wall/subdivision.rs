//! 新建立方体，两次细分分别保存，在同一窗口再次进编辑，再对照独立重开。
use super::{EditorAuthoringSession, MeshEditState, SceneEditorState, captured, grid_body, request_screenshot};
use crate::standalone::scene_format_validation::cube_save;
use crate::authoring::{WaterFileHandoff, mesh_edit::{MeshEditAction, ShapeEdit}};
use bevy::{input::{ButtonState, keyboard::Key}, mesh::VertexAttributeValues, prelude::*};
use serde_json::{Value, json};

pub(in crate::standalone::validation_fixture) fn enabled() -> bool {
    std::env::var("FEATHRISE_SCENE_TREE_STARTUP_VALIDATION").as_deref() == Ok("mesh-subdivision")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::standalone::validation_fixture) enum Step {
    Ready(usize),
    Preview(usize),
    Left(usize),
    Toggle(u8, Option<(Entity, bool)>),
    Select(u8),
    Save(usize),
    SaveKey(usize, Entity, u64),
    Saved(u64),
    Return,
}

pub(in crate::standalone::validation_fixture) fn visible<'a>(world: &'a World, cube: &str) -> Option<&'a [[f32; 3]]> {
    let (_, entity) = grid_body::visible_body(world, cube, None).ok()?;
    let mesh = world.resource::<Assets<Mesh>>().get(&world.get::<Mesh3d>(entity)?.0)?;
    let VertexAttributeValues::Float32x3(points) = mesh.try_attribute(Mesh::ATTRIBUTE_POSITION).ok()? else { return None; };
    Some(points)
}

pub(in crate::standalone::validation_fixture::scene_tree) fn buttons_ready(world: &mut World, cube: &str) -> bool {
    super::super::visible_scene_row(world, cube, false)
        .is_some_and(|row| cube_save::row_controls(world, row).iter().all(Option::is_some))
}

#[derive(Resource)]
struct VisibleCube {
    target: (Entity, Entity, AssetId<Mesh>),
    since: std::time::Instant,
}

fn enter(world: &mut World, cube: &str) -> Result<Option<usize>, String> {
    let session = world.resource::<EditorAuthoringSession>();
    let map = &session.draft.as_ref().ok_or("立方体所在场景已关闭")?.scene_id;
    let handoff = world.resource::<WaterFileHandoff>();
    if let Some(reason) = handoff.unresolved_reason_for(map) { return Err(reason.to_string()); }
    if handoff.placement_handoff_in_flight_for(map) { return Ok(None); }
    // 文件监听可能在保存回执后再次替换实例。模拟用户停顿，固定同一可见目标后只按一次 Tab。
    // 不用顶点数作为等待条件，否则漏刷的旧图元反而不会触发重入。
    let Ok((root, body)) = grid_body::visible_body(world, cube, None) else { return Ok(None); };
    let mesh = &world.get::<Mesh3d>(body).ok_or("立方体没有图元")?.0;
    let target = (root, body, mesh.id());
    let Some(view) = world.get_resource::<VisibleCube>().filter(|view| view.target == target) else {
        world.insert_resource(VisibleCube { target, since: std::time::Instant::now() });
        return Ok(None);
    };
    if view.since.elapsed().as_secs() == 0 { return Ok(None); }
    let count = world.resource::<Assets<Mesh>>().get(mesh).ok_or("立方体没有显示网格")?.count_vertices();
    world.remove_resource::<VisibleCube>();
    super::super::key(world, KeyCode::Tab, Key::Tab, None)?;
    Ok(Some(count))
}

fn check_status(world: &World) -> Result<(), String> {
    let status = &world.resource::<SceneEditorState>().status;
    if status.contains("无法进入网格编辑") || status.contains("已取消进入网格编辑") {
        return Err(format!("立方体保存后重入失败，{status}"));
    }
    Ok(())
}

pub(super) fn advance(world: &mut World, step: &mut Step, cube: &str, revision: &mut u64) -> Result<Option<Value>, String> {
    let edit = world.resource::<MeshEditState>();
    let session = world.resource::<EditorAuthoringSession>();
    *step = match *step {
        Step::Ready(i) => {
            if !edit.input_ready() || edit.releasing_mouse() || session.revision != *revision + u64::from(i > 0) {
                return Ok(None);
            }
            let [vertices, _, faces] = edit.mesh_counts().ok_or("缺少立方体工作网格")?;
            let points = edit.local_positions().ok_or("缺少立方体原始图元")?;
            if (vertices, faces, points.len()) != [(8, 6, 36), (26, 24, 54), (98, 96, 150), (98, 96, 150)][i] {
                return Err(format!("细分阶段 {i} 拓扑不符，{vertices} 点 {faces} 面 {} 个属性角", points.len()));
            }
            *revision = session.revision;
            if i == 1 || i == 3 {
                super::super::key(world, KeyCode::Tab, Key::Tab, None)?;
                Step::Left(i)
            } else {
                let shape = if i == 2 { ShapeEdit::ShadeSmooth } else { ShapeEdit::SubdivisionSurface };
                world.resource_mut::<MeshEditState>().request = Some(MeshEditAction::Shape(shape));
                Step::Preview(i)
            }
        }
        Step::Preview(i) => {
            if !edit.movement.as_ref().is_some_and(|m| m.gesture.valid) { return Ok(None); }
            world.resource_mut::<MeshEditState>().request = Some(MeshEditAction::Confirm);
            Step::Ready(i + 1)
        }
        Step::Left(i) => {
            if edit.active() || !buttons_ready(world, cube) { return Ok(None); }
            if i == 1 { Step::Save(i) } else { Step::Toggle(0, None) }
        }
        Step::Toggle(n, mut press) => {
            // 在已保存过一次的立方体上再次编辑。每次都按同一摆放 ID 找行，等真实动作采用后再点下一次。
            let record = session.draft.as_ref().and_then(|draft|
                draft.placements.placements.iter().find(|record| record.id == cube)).ok_or("行开关操作丢失立方体")?;
            let mut expected = [true, true, false];
            let index = usize::from(n / 2);
            if n % 2 != 0 { expected[index] = !expected[index]; }
            if cube_save::placement_flags(record) != expected { return Ok(None); }
            let Some(row) = super::super::visible_scene_row(world, cube, false) else { return Ok(None); };
            if n == 6 { Step::Select(0) } else {
                let button = cube_save::row_controls(world, row)[index];
                let (window, ..) = super::canvas(world)?;
                if super::click(world, &mut press, window, button) {
                    eprintln!("立方体 {cube} 已核三键 {expected:?}，释放第 {} 个开关", index + 1);
                    Step::Toggle(n + 1, None)
                } else { Step::Toggle(n, press) }
            }
        }
        Step::Select(frame) => {
            // 取消参与会清除视口选择。通过原树行选回此立方体，后续 Tab 不能借用旧选择。
            let Some(name) = super::super::visible_scene_row(world, cube, false)
                .and_then(|row| super::super::row_name(world, row)) else { return Ok(None); };
            super::click_control(world, name, frame)?.map_or(Step::Save(3), Step::Select)
        }
        Step::Save(i) => {
            let sequence = session.successful_save_sequence;
            *revision = session.revision;
            let window = world.query_filtered::<Entity, With<bevy::window::PrimaryWindow>>().single(world)
                .map_err(|_| "缺少原编辑窗口")?;
            let (_, position, _) = super::canvas(world)?;
            super::move_cursor(world, window, position);
            super::super::native_mesh::chord(world, window, KeyCode::KeyS, "s", ButtonState::Pressed);
            Step::SaveKey(i, window, sequence)
        }
        Step::SaveKey(i, window, sequence) => {
            super::super::native_mesh::chord(world, window, KeyCode::KeyS, "s", ButtonState::Released);
            if i == 3 {
                let points = visible(world, cube).ok_or("缺少保存前的立方体")?;
                return Ok(Some(json!({"vertex_preview":points,"before":sequence,"row_controls":cube})));
            }
            Step::Saved(sequence)
        }
        Step::Saved(sequence) => {
            if session.successful_save_sequence != sequence + 1 || session.saving { return Ok(None); }
            if !buttons_ready(world, cube) { return Ok(None); }
            let Some(count) = enter(world, cube)? else { return Ok(None); };
            if count != 54 { return Err("首次保存后立方体没有显示第一次细分结果".into()); }
            Step::Return
        }
        Step::Return => {
            check_status(world)?;
            if !edit.input_ready() || edit.releasing_mouse() { return Ok(None); }
            *revision = session.revision;
            world.resource_mut::<MeshEditState>().request = Some(MeshEditAction::Shape(ShapeEdit::SubdivisionSurface));
            Step::Preview(1)
        }
    };
    Ok(None)
}

pub(in crate::standalone::validation_fixture) fn after_save(world: &mut World, cube: &str, proof: &mut Value) -> Result<bool, String> {
    if proof["reentered"] == true { return captured(world); }
    if proof["after_save"].is_null() {
        if let Some(count) = enter(world, cube)? { proof["after_save"] = json!(count); }
        return Ok(false);
    }
    check_status(world)?;
    let edit = world.resource::<MeshEditState>();
    if !edit.input_ready() { return Ok(false); }
    let points = visible(world, cube).ok_or("重入后原立方体没有显示")?;
    if edit.mesh_counts() != Some([98, 192, 96]) || edit.local_positions().as_deref() != Some(points)
        || json!(points) != proof["vertex_preview"] {
        return Err("重入网格与保存前显示的立方体不符".into());
    }
    proof["reentered"] = json!(true);
    request_screenshot(world, "mesh-subdivision-reentered.png")?;
    Ok(false)
}
