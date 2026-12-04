//! 用原场景变换、属性和历史流程编辑风区，验收采用后的实际场景组件与风场。

use super::*;
use crate::{
    authoring::wind_zones,
    standalone::scene_format_validation::action_button,
    types::EditorAction,
    ui::placement_transform::{PlacementTransformField as Field, WindZoneField, wind_zone_input_button_for_validation},
    viewport::components::ViewportHost,
};
use feathrise_editor_ui::ActiveNumericInput;
use feathrise_environment::vegetation::blade::{GpuBladeRenderStats, GpuBladeView};
use feathrise_scene::ScenePlacementInstance;
use feathrise_scene_content::ScenePlacementRecord;

#[path = "wind_zone_render.rs"]
pub(super) mod render;

const SCREENSHOT: &str = "scene-tree-wind-zone.png";
const WIDTH: f32 = 7.5;
const HEIGHT: f32 = 8.0;
const DEPTH: f32 = 9.5;
const YAW: f32 = 15.0;
const POSE: &[(Field, f32)] = &[
    (Field::TranslationX, 0.0), (Field::TranslationY, 1.75), (Field::RotationY, YAW),
    (Field::ScaleX, WIDTH), (Field::ScaleY, HEIGHT), (Field::ScaleZ, DEPTH),
];
const STRENGTH: f32 = 0.75;
const EDGE_FADE: f32 = 1.75;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum Step {
    Input(usize), ClickParameter(Entity, u8, usize), TypeParameter(Entity, usize), CommitParameter(usize),
    Applied(usize), Undo, Redo, Focus(u8, u32), WaitFocus(u32), WaitRenderer(u32), Screenshot, CompareRender,
}

fn record(world: &World) -> Option<&ScenePlacementRecord> {
    world.resource::<EditorAuthoringSession>().draft.as_ref()?.placements.placements.iter()
        .find(|record| wind_zones::parameters(&record.asset_target).is_some())
}

fn press(world: &mut World, action: EditorAction, pulse: &mut Option<Entity>) -> Result<(), String> {
    let entity = action_button(world, action).ok_or("风区验收找不到场景历史按钮")?;
    world.entity_mut(entity).insert(EditorButtonClick::triggered());
    *pulse = Some(entity);
    Ok(())
}

pub(super) fn advance(world: &mut World, step: &mut Step, cube: &str, revision: &mut u64, pulse: &mut Option<Entity>) -> Result<bool, String> {
    *step = match *step {
        Step::Input(index) => {
            let selected = world.resource::<EditorGltfBrowserState>().selected_placement_id.as_deref();
            if record(world).is_none_or(|record| Some(record.id.as_str()) != selected) {
                return Err("从场景树创建风区后应自动选中该摆放".into());
            }
            if index == 0 && record(world).is_some_and(|record| record.translation[0] == 0.0) {
                *step = Step::Input(1);
                return Ok(false);
            }
            let (entity, value) = if let Some(&(field, value)) = POSE.get(index) {
                let entity = world.query::<(Entity, &Field, &ComputedNode)>().iter(world)
                    .find_map(|(entity, candidate, layout)| (*candidate == field && !layout.is_empty()).then_some(entity));
                (entity, value)
            } else if index == POSE.len() {
                (wind_zone_input_button_for_validation(world, WindZoneField::Strength), STRENGTH)
            } else {
                (wind_zone_input_button_for_validation(world, WindZoneField::EdgeFade), EDGE_FADE)
            };
            let Some(entity) = entity else { return Ok(false); };
            if !ui_visible(world, entity) {
                crate::standalone::validation_fixture::reveal_property_control(world, entity)?;
                return Ok(false);
            }
            if index >= POSE.len() {
                Step::ClickParameter(entity, 0, index)
            } else {
                world.write_message(NumericInputCommitted { entity, value: NumericValue::F32(value),
                    outcome: NumericInputCommitOutcome::Accepted, source: NumericInputCommitSource::Text, changed: true, edited: true });
                Step::Applied(index)
            }
        }
        Step::ClickParameter(entity, frame, index) => click_control(world, entity, frame)?
            .map_or(Step::TypeParameter(entity, index), |next| Step::ClickParameter(entity, next, index)),
        Step::TypeParameter(entity, index) => {
            if world.resource::<ActiveNumericInput>().entity != Some(entity) {
                return Err("局部风区数值框没有取得文本焦点".into());
            }
            let text = if index == POSE.len() { STRENGTH } else { EDGE_FADE }.to_string();
            key(world, KeyCode::Digit0, Key::Character(text.clone().into()), Some(text))?;
            Step::CommitParameter(index)
        }
        Step::CommitParameter(index) => {
            key(world, KeyCode::Enter, Key::Enter, None)?;
            Step::Applied(index)
        }
        Step::Applied(_) | Step::Undo | Step::Redo => {
            let current = world.resource::<EditorAuthoringSession>().revision;
            if current == *revision { return Ok(false); }
            if current != revision.wrapping_add(1) { return Err("风区属性操作未形成单笔历史".into()); }
            *revision = current;
            if let Step::Applied(index) = *step && index <= POSE.len() {
                *step = Step::Input(index + 1);
                return Ok(false);
            }
            let zone = record(world).ok_or("风区草稿消失")?;
            let fade = if *step == Step::Undo { 1.0 } else { EDGE_FADE };
            if wind_zones::parameters(&zone.asset_target) != Some((STRENGTH, fade))
                || zone.translation[0] != 0.0 || zone.translation[1] != 1.75
                || zone.scale != [WIDTH, HEIGHT, DEPTH] || (zone.yaw_degrees - YAW).abs() > 0.001
            {
                return Err("风区的变换、风力或过渡宽度未随编辑与撤销更新".into());
            }
            match *step {
                Step::Applied(_) => { press(world, EditorAction::Undo, pulse)?; Step::Undo }
                Step::Undo => { press(world, EditorAction::Redo, pulse)?; Step::Redo }
                _ => Step::Focus(0, world.resource::<SceneEditorViewportState>().extent.to_bits()),
            }
        }
        Step::Focus(frame, previous_extent) => {
            let Some(button) = action_button(world, EditorAction::FocusSelected).filter(|&entity| {
                world.get::<ViewportHost>(entity) == Some(&ViewportHost::Scene) && ui_visible(world, entity)
            }) else { return Ok(false); };
            click_control(world, button, frame)?.map_or(Step::WaitFocus(previous_extent),
                |next| Step::Focus(next, previous_extent))
        }
        Step::WaitFocus(previous_extent) => {
            let viewport = world.resource::<SceneEditorViewportState>();
            let center = Vec3::from_array(record(world).ok_or("取景时风区草稿消失")?.translation);
            let orthographic = world.resource::<SceneEditorState>().orthographic;
            let (_, pose) = crate::viewport::editor_camera_pose(orthographic, viewport);
            // 同时等正式取景状态和相机的世界姿态，避免以按钮点击回执代替镜头实际靠近。
            if !viewport.center.abs_diff_eq(center, 0.001) || viewport.extent >= f32::from_bits(previous_extent)
                || !world.get::<Camera>(viewport.camera).is_some_and(|camera| camera.is_active)
                || world.get::<GpuBladeView>(viewport.camera).is_none()
                || !world.get::<GlobalTransform>(viewport.camera)
                    .is_some_and(|transform| transform.translation().abs_diff_eq(pose.translation, 0.001))
            {
                return Ok(false);
            }
            let stats = world.get_resource_ref::<GpuBladeRenderStats>().ok_or("缺少正式草叶绘制统计")?;
            Step::WaitRenderer(stats.last_changed().get())
        }
        Step::WaitRenderer(previous_stats) => {
            if adopted(world).is_none() { return Ok(false); }
            let stats = world.get_resource_ref::<GpuBladeRenderStats>().ok_or("缺少正式草叶绘制统计")?;
            // 读取聚焦后的完整帧，草叶 Draw 计数只在实际发出主通道间接绘制命令时增加。
            if stats.last_changed().get() == previous_stats { return Ok(false); }
            if stats.specialization_errors != 0 || stats.pipeline_error_draws != 0 || stats.compute_pipeline_error_stages != 0 {
                return Err(format!("风区特写中的草叶管线失败 {stats:?}"));
            }
            if stats.drawn_draws == 0 { return Ok(false); }
            eprintln!("风区特写主通道已提交 {} 次草叶绘制，LOD 位图为 {:#b}", stats.drawn_draws, stats.drawn_lod_mask);
            request_screenshot(world, SCREENSHOT)?;
            Step::Screenshot
        }
        Step::Screenshot => {
            let Some(result) = world.get_resource_mut::<StartupScreenshot>().and_then(|mut capture| check_ready(&mut capture.0)) else {
                return Ok(false);
            };
            result?;
            world.remove_resource::<StartupScreenshot>();
            if !render::enabled() { return Ok(true); }
            render::begin(world, cube)?;
            Step::CompareRender
        }
        Step::CompareRender => {
            return render::advance(world);
        }
    };
    Ok(false)
}

// 旧公开 SDK 可以编译完整验收入口，新 SDK 才能证明实际风区已发布到植被风场。
#[allow(dead_code)]
trait LegacyWindZoneValidation {
    fn has_adopted_wind_zone(&self, _: &World, _: Entity) -> bool { false }
}

impl LegacyWindZoneValidation for ScenePlacementInstance {}

pub(super) fn adopted(world: &mut World) -> Option<Value> {
    let record = record(world)?;
    let id = record.id.clone();
    let (strength, edge_fade) = wind_zones::parameters(&record.asset_target)?;
    let (translation, rotation, scale) = (record.translation, record.rotation(), record.scale);
    // 等待真实场景的摆放根和已原子采用的植被风区索引。索引修订是各世界自己的时序。
    world.query::<(Entity, &ScenePlacementInstance, &GlobalTransform)>().iter(world)
        .find(|(entity, instance, transform)| {
            let (size, orientation, position) = transform.to_scale_rotation_translation();
            instance.id() == id && instance.has_adopted_wind_zone(world, *entity)
                && position.abs_diff_eq(Vec3::from_array(translation), 0.0001)
                && orientation.dot(rotation).abs() > 0.99999 && size.abs_diff_eq(Vec3::from_array(scale), 0.0001)
        })?;
    Some(json!({"id":id, "translation":translation, "rotation":rotation.to_array(),
        "scale":scale, "strength":strength, "edge_fade":edge_fade}))
}
