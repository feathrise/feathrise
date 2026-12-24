//! 平面专项可选扩展。真实选面后分离，切换编辑对象标记 B，合并后分别撤销两次。
//! 完成原有 UV、绘制操作后追加修改器，保存前切回基础以同时检查材质和配方。
use super::*;
use crate::authoring::mesh_edit::ModifierAction;
use feathrise_editor_mesh_model::tools::ObjectAction;

pub(super) fn advance(world: &mut World, state: &mut PlaneFixture, record: &ScenePlacementRecord) -> Result<(), String> {
    use MeshEditAction::{Kind, Modifier, Object, Toggle};
    use ModifierAction::*;
    use ObjectAction::*;
    let edit = world.resource::<MeshEditState>();
    let draft = world.resource::<EditorAuthoringSession>().draft.as_ref().ok_or("验收场景已关闭")?;
    let records = &draft.placements.placements;
    let count = records.len();
    let available = !edit.releasing_mouse()
        && !world.resource::<crate::resources::SceneEditorNumericScrubMouseGuard>().blocked();
    let ready = available && edit.input_ready();
    let faces = edit.mesh_counts().map(|m| m[2]).unwrap_or_default();
    let modifiers = edit.modifiers().unwrap_or_default();
    let previous = state.modeling.as_ref().and_then(|p| p["placements"].as_u64()).unwrap_or_default() as usize;
    let command = match state.phase {
        84 if ready => Kind(MeshElementKind::Face),
        85 if state.brush.is_some() || ready && edit.kind == MeshElementKind::Face => {
            let point = Vec3::from_array(record.translation) + Vec3::new(-1.8, 0., 0.9);
            let (window, cursor) = super::super::scene_tree::viewport_point(world, point)?;
            if crate::ui::file_manager_validation::pointer_click(world, &mut state.brush, window, cursor, MouseButton::Left) {
                state.phase += 1;
            }
            return Ok(());
        }
        86 if ready && edit.selected_count() == 1 && edit.object_action_available(Separate) => {
            state.modeling = Some(serde_json::json!({"placements":count}));
            Object(Separate)
        }
        87 if ready && faces == 3 && count == previous + 1 => Toggle,
        88 if ready && edit.mesh_counts() == Some([4, 4, 1]) && edit.object_action_available(MarkOperand) => Object(MarkOperand),
        89 if ready && edit.object_action_available(ClearOperand) => Toggle,
        90 if ready && faces == 3 && edit.object_action_available(Join) => Object(Join),
        88 | 90 | 110 if available && !edit.active() => {
            let target = if state.phase == 88 { records.iter().position(|r| r.id == record.id)
                .and_then(|i| records.get(i + 1)).ok_or("缺少分离后的摆放")?.clone() } else { record.clone() };
            enter(world, &target);
            return Ok(());
        }
        91 | 92 if ready && ((state.phase == 91 && count == previous && faces == 4)
            || (state.phase == 92 && count == previous + 1 && faces == 3)) => {
            state.pulse = Some(world.spawn((SceneEditorActionButton(EditorAction::Undo), feathrise_editor_ui::EditorButtonClick::triggered())).id());
            state.phase += 1;
            return Ok(());
        }
        93 if ready && count == previous && state.after.as_ref() == Some(record) && edit.mesh_counts() == Some([9, 12, 4]) => {
            state.started = std::time::Instant::now();
            state.precision_before = edit.validation_mesh();
            state.uv_revision = world.resource::<EditorAuthoringSession>().revision;
            state.phase = 94;
            return Ok(());
        }
        110 if ready && !edit.paint_open() && edit.modifier_available(Solidify(10)) => {
            state.started = std::time::Instant::now();
            Modifier(Solidify(10))
        }
        111 if ready && modifiers.solidify_mm == 10 && faces == 16 => Modifier(Bevel(1)),
        112 if ready && modifiers.bevel_mm == 1 && modifiers.bevel_segments == 3 && faces > 16 => Modifier(Segments(1)),
        113 if ready && modifiers.bevel_segments == 4 && faces > 16 => {
            state.modeling.as_mut().ok_or("缺少网格组合证据")?["single_faces"] = faces.into();
            Modifier(Array(1))
        }
        114 if ready && modifiers.array_count == 2 => {
            if state.modeling.as_ref().is_none_or(|proof| proof["single_faces"] != faces / 2) || faces % 2 != 0 {
                return Err("阵列未保留两个完整副本".into());
            }
            Modifier(Axis)
        }
        115 if ready && modifiers.array_axis == 1 => {
            capture(world, "plane-stack.png")?;
            state.phase += 1;
            return Ok(());
        }
        116 => {
            let Some(mut capture) = world.get_resource_mut::<Capture>() else { return Ok(()); };
            let Some(result) = check_ready(&mut capture.0) else { return Ok(()); };
            result?;
            world.remove_resource::<Capture>();
            // 截图回执只消费一次。按钮悬停、按下与松开由下一阶段跨帧驱动。
            state.phase += 1;
            return Ok(());
        }
        117 if ready => Modifier(ToggleBase),
        118 if ready && modifiers.show_base && edit.mesh_counts() == Some([9, 12, 4]) => {
            state.modeling.as_mut().ok_or("缺少修改器证据")?["screenshot"] = "plane-stack.png".into();
            action(world, Toggle);
            state.phase = 31;
            return Ok(());
        }
        _ => return Ok(()),
    };
    if matches!(command, Object(_) | Modifier(_)) {
        // 使用实际可见控件。展开“更多”后保留当前步骤，后续参数必须能在一次展开中连续调节。
        let window = world.query_filtered::<Entity, With<bevy::window::PrimaryWindow>>().single(world).map_err(|e| e.to_string())?;
        if matches!(state.phase, 86 | 88 | 90 | 110)
            && crate::viewport::modes::validation_mesh_button(world, Some(command)).is_none() {
            let phase = state.phase;
            mesh_click(world, state, window, None)?;
            state.phase = phase;
            return Ok(());
        }
        return mesh_click(world, state, window, Some(command));
    }
    action(world, command);
    state.phase += 1;
    Ok(())
}
