//! 角色专项沿用真实可见控件，先在辅助骨中间插入关节，再溶解、改名和滚转后保存。
use super::*;
use bevy::{input::keyboard::{Key, KeyboardInput}, input_focus::InputFocus, text::EditableText};
use feathrise_editor_glb_model::rigging::{manual::Tool, types::{ManualField, ManualText}};
use crate::standalone::validation_fixture::{key_state, type_numeric};
use feathrise_editor_animation_model::data::AnimationDocument;
use std::sync::Arc;

#[derive(Clone, Copy, Debug)]
pub(super) enum Step {
    Extrude, Structure, Insert, Inspect, Dissolve, Last, Suffix, Type(Entity), Rename(Entity),
    Angle, Degrees(Entity), Roll, Verify,
}

pub(super) fn manual_document(world: &World) -> Option<(Arc<AnimationDocument>, &Tool)> {
    let path = world.resource::<DocumentState>().asset_root().join(OUTPUT);
    // 结构历史先于可见根换代。下一次点击必须等树、显示和表单指向同一个新版本。
    let animation = world.resource::<super::super::AnimationEditorState>();
    let model = animation.sessions.get(&path)?;
    let preview = world.resource::<AssetPreviewState>();
    let shown = preview.displayed_model_document(&model.document)?;
    let tool = world.resource::<RiggingState>().manual.as_ref()?;
    if animation.busy() || model.source_changed || animation.author_path() != Some(path.as_path())
        || !animation.model_generation.as_ref().is_some_and(|(file, generation)| file == &path && *generation == shown.generation)
        || gltf_tree::validation_file_index(world, &path).is_none()
        || !std::ptr::eq(tool.source.as_ptr(), Arc::as_ptr(&model.document)) { return None; }
    Some((model.document.clone(), tool))
}

pub(super) fn advance(world: &mut World, run: &mut Run, window: Entity, step: Step)
    -> Result<Option<Phase>, String> {
    use Step::*;
    capture_waiting(world, run, "joint-structure-wait.png");
    let Some((doc, tool)) = manual_document(world) else { return Ok(None); };
    let joints = doc.skin_preview_topology();
    let slot = tool.slot;
    let angle = tool.values[8];
    let named = joints.get(65).is_some_and(|j| doc.nodes[j.node].name.ends_with("tool"));
    let action = |world: &mut World, run: &mut Run, command| click(world, run, window, RigAction::Manual(command));
    let focus = |world: &mut World, run: &mut Run, entity| {
        let Some(layout) = world.get::<UiGlobalTransform>(entity) else { return false; };
        crate::ui::file_manager_validation::pointer_click(world, &mut run.pointer, window, layout.translation.as_dvec2(), MouseButton::Left)
    };
    let next = match step {
        Extrude if joints.len() == 65 && action(world, run, ManualAction::Extrude) => Structure,
        Structure if joints.len() == 66 && slot == 65 && action(world, run, ManualAction::Structure) => Insert,
        Insert if action(world, run, ManualAction::Insert) => Inspect,
        Inspect if joints.len() == 67 && slot == 66 => {
            if joints[65].parent != Some(66) || joints[66].parent != Some(0)
                || [65, 66].iter().any(|&i| doc.nodes[joints[i].node].translation != [0., 0.1, 0.]) {
                return Err("中间插骨没有等分原来的骨段".into());
            }
            if !capture(world, run, "joint-structure.png", None)? { return Ok(None); }
            Dissolve
        }
        Dissolve if action(world, run, ManualAction::Dissolve) => Last,
        Last if joints.len() == 66 && slot == 0 && action(world, run, ManualAction::Previous) => Suffix,
        Suffix if slot == 65 && joints[65].parent == Some(0) => {
            let Some(id) = visible_button::<ManualText, ()>(world, |field| *field == ManualText::Suffix) else { return Ok(None); };
            if !focus(world, run, id) { return Ok(None); }
            Type(id)
        }
        Type(id) if world.resource::<InputFocus>().get() == Some(id) => {
            let key = Key::Character("tool".into());
            window_event(world, KeyboardInput { window, key_code: KeyCode::KeyT, logical_key: key.clone(),
                state: ButtonState::Pressed, repeat: false, text: Some("tool".into()) });
            key_state(world, window, KeyCode::KeyT, key, ButtonState::Released);
            Rename(id)
        }
        Rename(id) if world.get::<EditableText>(id).is_some_and(|f| f.value().to_string() == "tool")
            && action(world, run, ManualAction::RenameBranch) => Angle,
        Angle if named => {
            let Some(id) = visible_button::<ManualField, ()>(world, |field| field.0 == 8) else { return Ok(None); };
            if !focus(world, run, id) { return Ok(None); }
            Degrees(id)
        }
        Degrees(id) if type_numeric(world, Some(id), "15")? => Roll,
        Roll if angle == 15. && action(world, run, ManualAction::Roll) => Verify,
        Verify if joints.len() == 66 && named && angle == 0. => {
            let delta = doc.nodes[joints[65].node].rest_transform().rotation;
            if !delta.abs_diff_eq(Quat::from_rotation_y(15.0_f32.to_radians()), 1e-5) {
                return Err("辅助骨骼滚转与输入角度不一致".into());
            }
            return Ok(Some(Phase::SaveJoint));
        }
        _ => return Ok(None),
    };
    Ok(Some(Phase::Structure(next)))
}
