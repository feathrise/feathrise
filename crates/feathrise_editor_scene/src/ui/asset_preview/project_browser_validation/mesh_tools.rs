//! 在原生 GLB 的线性细分和表面操作之间，通过实际菜单、视口与历史回读曲面、法线、雕刻和重拓扑。
use super::*;
use crate::authoring::mesh_edit::{SculptAction, SculptTip, ShapeEdit};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum Step {
    Open, Enable, Enlarge, Linear, Close, Pick, Move, Drag, Falloff, Restore,
    SculptMore, Brush, Raise, Sculpted, Region,
    More(ShapeEdit), Start(ShapeEdit), Preview(ShapeEdit), Applied(ShapeEdit), Release(usize), Undo(usize),
}

fn button(world: &mut World, run: &mut Run, window: Entity, action: Option<MeshEditAction>) -> bool {
    let entity = validation_mesh_button(world, action);
    click_entity(world, run, window, entity)
}

fn smooth_visible(world: &World) -> Option<bool> {
    let handle = world.get::<Mesh3d>(visible_mesh(world)?)?;
    let mesh = world.resource::<Assets<Mesh>>().get(&handle.0)?;
    let bevy::mesh::VertexAttributeValues::Float32x3(normals) = mesh.attribute(Mesh::ATTRIBUTE_NORMAL)? else { return None; };
    // 静态夹具躯干与手臂绕序相反。原法线统一 +Z，重建后应分别朝 -Z 与 +Z。
    Some(normals.first()?[2] < -0.99 && normals.get(6)?[2] > 0.99)
}

pub(super) fn advance(world: &mut World, run: &mut Run, window: Entity, step: Step) -> Result<Option<Stage>, String> {
    use ShapeEdit::{Retopologize, ShadeSmooth, SubdivisionSurface};
    use Step::*;
    let edit = world.resource::<MeshEditState>();
    let next = match step {
        Open => {
            if !surface::ready(world, run, 0) || !button(world, run, window, None) { return Ok(None); }
            Enable
        }
        Enable => {
            if !button(world, run, window, Some(MeshEditAction::ToggleProportional)) { return Ok(None); }
            Enlarge
        }
        Enlarge => {
            if !edit.proportional.enabled || !button(world, run, window, Some(MeshEditAction::ProportionalRadius(true))) {
                return Ok(None);
            }
            Linear
        }
        Linear => {
            if edit.proportional.radius != 2.0 || !button(world, run, window, Some(MeshEditAction::ToggleLinearFalloff)) {
                return Ok(None);
            }
            Close
        }
        Close => {
            if !edit.proportional.linear { return Ok(None); }
            key(world, window, KeyCode::Escape, Key::Escape, None);
            Pick
        }
        Pick => {
            if edit.releasing_mouse() || validation_mesh_button(world, Some(MeshEditAction::ToggleProportional)).is_some() {
                return Ok(None);
            }
            let Some((_, node)) = fixture_model(world, Fixture::Static) else { return Ok(None); };
            let [a,b,c] = &run.author.mesh_topology[..3] else { return Err("验收夹具缺少躯干三角".into()); };
            let center = (Vec3::from(*a) + Vec3::from(*b) + Vec3::from(*c)) / 3.0;
            let point = world.get::<GlobalTransform>(node).ok_or("缺少模型姿态")?.transform_point(center);
            let Some(cursor) = project_point(world, point) else { return Ok(None); };
            if !pointer_click(world, &mut run.author.pointer, window, cursor, MouseButton::Left) { return Ok(None); }
            run.author.morph_cursor = cursor;
            Move
        }
        Move => {
            if !edit.input_ready() || edit.selected_count() != 1 || edit.releasing_mouse() { return Ok(None); }
            if !cursor_ready(world, window, run.author.morph_cursor) { return Ok(None); }
            key(world, window, KeyCode::KeyG, Key::Character("g".into()), None);
            Drag
        }
        Drag => {
            if !edit.validation_move_anchored() { return Ok(None); }
            if !cursor_ready(world, window, run.author.morph_cursor + DVec2::new(30.0, 12.0)) { return Ok(None); }
            Falloff
        }
        Falloff => {
            let Some(points) = reopened_positions(world) else { return Ok(None); };
            let deltas = points.iter().zip(&run.author.mesh_topology).map(|(&a,&b)| Vec3::from(a).distance(Vec3::from(b)))
                .collect::<Vec<_>>();
            let maximum = deltas.iter().copied().fold(0.0_f32, f32::max);
            if maximum <= 1e-5 { return Ok(None); }
            let partial = deltas.iter().filter(|&&d| d > 1e-6 && d < maximum * 0.99).count();
            if partial == 0 || deltas[6..12].iter().any(|&d| d > 1e-6) {
                return Err("比例移动没有衰减，或影响了不相连的手臂".into());
            }
            run.steps.insert("standalone_glb_proportional".into(), json!({
                "radius_m": edit.proportional.radius, "linear":edit.proportional.linear,
                "partial_corners":partial, "max_delta":maximum, "separate_arm_unchanged":true,
            }));
            key(world, window, KeyCode::Escape, Key::Escape, None);
            Restore
        }
        Restore => {
            if !surface::ready(world, run, 0) || edit.releasing_mouse()
                || reopened_positions(world).as_ref() != Some(&run.author.mesh_topology) { return Ok(None); }
            key(world, window, KeyCode::KeyO, Key::Character("o".into()), None);
            More(SubdivisionSurface)
        }
        SculptMore => {
            if edit.releasing_mouse() || !button(world, run, window, None) { return Ok(None); }
            Brush
        }
        Brush => {
            if !button(world, run, window, Some(MeshEditAction::Sculpt(SculptAction::Toggle))) { return Ok(None); }
            Raise
        }
        Raise => {
            if edit.sculpt.active != Some(SculptTip::Raise) || edit.releasing_mouse() && run.author.pointer.is_none() {
                return Ok(None);
            }
            if !pointer_click(world, &mut run.author.pointer, window, run.author.morph_cursor, MouseButton::Left) {
                return Ok(None);
            }
            Sculpted
        }
        Sculpted => {
            if !surface::ready(world, run, 1) || edit.releasing_mouse() { return Ok(None); }
            let Some(points) = reopened_positions(world) else { return Ok(None); };
            let before = &run.author.mesh_topology;
            let moved = points.iter().zip(before).filter(|(a,b)| a != b).count();
            if points.len() != before.len() || moved == 0 || points[6..12] != before[6..12] {
                return Err("雕刻没有改变可见躯干，或误动了分离的手臂".into());
            }
            if !capture(world, run, "standalone-glb-sculpt.png")? { return Ok(None); }
            run.steps.insert("standalone_glb_sculpt".into(), json!({
                "moved_corners": moved, "separate_arm_unchanged":true, "history_delta":1,
            }));
            key(world, window, KeyCode::Escape, Key::Escape, None);
            Region
        }
        Region => {
            if edit.sculpt.active.is_some() || !edit.input_ready() || edit.releasing_mouse() { return Ok(None); }
            key(world, window, KeyCode::KeyA, Key::Character("a".into()), None);
            More(Retopologize)
        }
        More(action) => {
            if action == Retopologize && edit.selected_count() != 16 { return Ok(None); }
            if edit.proportional.enabled || !edit.input_ready() || edit.releasing_mouse()
                || !button(world, run, window, None) { return Ok(None); }
            Start(action)
        }
        Start(action) => {
            if !button(world, run, window, Some(MeshEditAction::Shape(action))) { return Ok(None); }
            Preview(action)
        }
        Preview(action) => {
            if !edit.moving() { return Ok(None); }
            let Some(positions) = reopened_positions(world) else { return Ok(None); };
            if positions.len() <= run.author.mesh_topology.len() { return Ok(None); }
            if action == SubdivisionSurface {
                if positions[0] == run.author.mesh_topology[0] { return Err("细分曲面没有平滑原始边界顶点".into()); }
                run.steps.insert("standalone_glb_subdivision_surface".into(), json!({
                    "before":run.author.mesh_topology.len(), "after":positions.len(),
                    "corner_before":run.author.mesh_topology[0], "corner_after":positions[0],
                }));
            } else if action == Retopologize {
                if positions.len() != run.author.mesh_topology.len() + 16 { return Err("每个选面应新增一个重心顶点".into()); }
            } else if smooth_visible(world) != Some(true) { return Ok(None); }
            key(world, window, KeyCode::Enter, Key::Enter, None);
            Applied(action)
        }
        Applied(action) => {
            let offset = if action == SubdivisionSurface { 1 } else { 2 };
            if !surface::ready(world, run, offset) { return Ok(None); }
            if action == Retopologize {
                let Some(points) = reopened_positions(world) else { return Ok(None); };
                let Some(handle) = visible_mesh(world).and_then(|e| world.get::<Mesh3d>(e)) else { return Ok(None); };
                let triangles = world.resource::<Assets<Mesh>>().get(&handle.0)
                    .and_then(Mesh::indices).map(|indices| indices.len() / 3);
                if triangles != Some(48) || points.len() != run.author.mesh_topology.len() + 16 { return Ok(None); }
                if !capture(world, run, "standalone-glb-retopology.png")? { return Ok(None); }
                run.steps.insert("standalone_glb_retopology".into(), json!({
                    "vertices":points.len(), "triangles":triangles, "history_delta":2,
                }));
                Undo(2)
            } else if action == SubdivisionSurface { More(ShadeSmooth) } else {
                if smooth_visible(world) != Some(true) || !capture(world, run, "standalone-glb-shade-smooth.png")? {
                    return Ok(None);
                }
                Undo(2)
            }
        }
        Undo(offset) => {
            if !surface::ready(world, run, offset) { return Ok(None); }
            if offset == 0 {
                if reopened_positions(world).as_ref() != Some(&run.author.mesh_topology) || smooth_visible(world) != Some(false) {
                    return Ok(None);
                }
                if let Some(info) = run.steps.get_mut("standalone_glb_retopology") {
                    info["both_undone"] = json!(true);
                    return Ok(Some(Stage::Surface(surface::Step::Open)));
                }
                run.steps.insert("standalone_glb_shade_smooth".into(), json!({
                    "visible_normals_match_winding":true,"curve_and_normals_undone":true,
                }));
                return Ok(Some(Stage::MeshTools(SculptMore)));
            }
            key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Pressed);
            key_state(world, window, KeyCode::KeyZ, Key::Character("z".into()), ButtonState::Pressed);
            Release(offset-1)
        }
        Release(offset) => {
            key_state(world, window, KeyCode::KeyZ, Key::Character("z".into()), ButtonState::Released);
            key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Released);
            Undo(offset)
        }
    };
    Ok(Some(Stage::MeshTools(next)))
}
