//! 通过实际工具栏将细分平面沿 Y 平移一米。原点移到选区后必须保留世界几何，撤销两次恢复 UV 夹具。
use super::*;
use crate::authoring::source_glbs::surface::SurfaceSession;
use crate::ui::file_manager_validation::{pointer_click, visible};
use feathrise_editor_mesh_model::{precision::{Action, Mode, Pivot}, toolbar::PrecisionAxis};

pub(super) fn advance(world: &mut World, state: &mut PlaneFixture, record: &ScenePlacementRecord) -> Result<(), String> {
    use MeshEditAction::Precision;
    let window = world.query_filtered::<Entity, With<bevy::window::PrimaryWindow>>().single(world).map_err(|e| e.to_string())?;
    if matches!(state.phase, 97 | 98) {
        let field = visible(world, |axis: &PrecisionAxis| axis.0 == 1)
            .filter(|&e| world.get::<feathrise_editor_ui::NumericInputDisabled>(e).is_none());
        if state.phase == 97 {
            if let Some(cursor) = state.brush.map(|(p, _)| p).or_else(|| hovered_center(world, window, field?))
                && pointer_click(world, &mut state.brush, window, cursor, MouseButton::Left) {
                state.phase += 1;
            }
        } else if crate::standalone::validation_fixture::type_numeric(world, field, "1")? { state.phase += 1; }
        return Ok(());
    }
    if state.phase == 105 {
        let Some(mut capture) = world.get_resource_mut::<Capture>() else { return Ok(()); };
        let Some(result) = check_ready(&mut capture.0) else { return Ok(()); };
        result?;
        world.remove_resource::<Capture>();
        state.phase += 1;
        return Ok(());
    }
    let edit = world.resource::<MeshEditState>();
    if edit.releasing_mouse() || world.resource::<crate::resources::SceneEditorNumericScrubMouseGuard>().blocked() {
        return Ok(());
    }
    if !edit.active() { enter(world, record); return Ok(()); }
    let session = world.resource::<EditorAuthoringSession>();
    // 纯几何撤销不改变摆放记录。须等视口工作网格认领历史版本，不能读取上一帧仍可见的网格。
    if !edit.input_ready() || !edit.scene_document.as_ref().is_some_and(|s| s.input.current(session)) {
        return Ok(());
    }
    let revision = session.revision;
    let base = state.precision_before.as_ref().ok_or("精确建模缺少平面基线")?;
    let origin = Vec3::from_array(state.after.as_ref().ok_or("缺少平面摆放")?.translation);
    let lifted = origin + Vec3::Y;
    let verify = |delta: Vec3, expected_origin: Vec3| -> Result<(), String> {
        let mesh = edit.validation_mesh().ok_or("精确建模缺少可见网格")?;
        if mesh.counts() != base.counts() || !base.vertices().iter().all(|&point|
            mesh.vertices().iter().any(|v| v.abs_diff_eq(point + delta, 0.0001))) {
            return Err(format!("精确建模阶段 {} 世界顶点异常 {:?}", state.phase, mesh.vertices()));
        }
        if !Vec3::from_array(record.translation).abs_diff_eq(expected_origin, 0.0001)
            || !edit.object_origin().is_some_and(|p| p.abs_diff_eq(expected_origin, 0.0001)) {
            return Err(format!("精确建模阶段 {} 摆放与世界原点不匹配 {:?}", state.phase, record.translation));
        }
        Ok(())
    };
    let command = match state.phase {
        94 => MeshEditAction::Kind(MeshElementKind::Face),
        95 if edit.kind == MeshElementKind::Face => MeshEditAction::SelectAll,
        96 if edit.selected_count() == 4 => Precision(Action::Toggle),
        99 if edit.precision.values() == Vec3::Y => Precision(Action::Apply),
        100 if revision == state.uv_revision + 1 => {
            verify(Vec3::Y, origin)?;
            if edit.selected_count() != 4 {
                action(world, MeshEditAction::SelectAll);
                return Ok(());
            }
            Precision(Action::OriginSelection)
        }
        101 if revision == state.uv_revision + 2 => {
            verify(Vec3::Y, lifted)?;
            Precision(Action::Mode(Mode::Coordinates))
        }
        102 if edit.precision.mode == Mode::Coordinates => Precision(Action::ReadObject),
        103 if edit.precision.coordinates.abs_diff_eq(lifted, 0.0001) => Precision(Action::Pivot(Pivot::Object)),
        104 if edit.precision.pivot == Pivot::Object => {
            state.ticks += 1;
            if state.ticks < 5 { return Ok(()); }
            capture(world, "plane-precision.png")?;
            state.phase += 1;
            return Ok(());
        }
        106 => Precision(Action::Toggle),
        107 | 108 if !edit.precision.open && revision == state.uv_revision + u64::from(state.phase - 105) => {
            verify(Vec3::Y, if state.phase == 107 { lifted } else { origin })?;
            state.pulse = Some(world.spawn((SceneEditorActionButton(EditorAction::Undo),
                feathrise_editor_ui::EditorButtonClick::triggered())).id());
            state.phase += 1;
            return Ok(());
        }
        109 if revision == state.uv_revision + 4 && state.after.as_ref() == Some(record) => {
            verify(Vec3::ZERO, origin)?;
            state.modeling.as_mut().ok_or("缺少建模验收记录")?["precision"] = serde_json::json!({
                "world_delta":[0,1,0], "origin":lifted.to_array(), "preserved_vertices":base.vertices().len(),
                "undo_restored":true, "screenshot":"plane-precision.png"
            });
            state.started = std::time::Instant::now();
            state.phase = 11;
            return Ok(());
        }
        _ => return Ok(()),
    };
    mesh_click(world, state, window, Some(command))
}
