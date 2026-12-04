//! 局部风区真实视口对照。保持相机、植被与背景天气，分别取证渲染和整帧间隔。

use super::*;
use crate::{standalone::validation_fixture::frame_timing::FrameSamples, viewport::tool_preview::foreground::Foreground};
use bevy::window::PresentMode;
use feathrise_atmosphere::weather::{WeatherCommand, WeatherKind, WeatherOutput};
use feathrise_editor_core::EditorSettings;
use feathrise_editor_ui::NumericInputChanged;
use feathrise_environment::vegetation::wind::{LocalWindField, LocalWindWeather, VegetationWindPreview};
use feathrise_scene_content::LocalWindZone;
use std::time::Duration;

const FRAMES_PER_CASE: usize = 6;
const CAPTURE_INTERVAL: f64 = 0.15;
const STEADY_FRAMES: usize = 120;
const EDIT_FRAMES: usize = 90;
const OPPOSING_BOX_X: f32 = 1.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Case { Background, Shelter, Side, Overlap }

impl Case {
    fn name(self) -> &'static str {
        match self {
            Self::Background => "background", Self::Shelter => "shelter",
            Self::Side => "side", Self::Overlap => "overlap",
        }
    }
}

enum Phase {
    TogglePreview { playing: bool, click: Option<u8> },
    ReadPreviewUi,
    Measure, Capture, Readback, Edit,
    ConfirmStopped { wind_time: f64, until: f64 },
}

#[derive(Resource)]
struct Run {
    original: Entity,
    original_visibility: Visibility,
    opposite: Option<Entity>,
    fixture_cube: (Entity, Visibility),
    window: (Entity, PresentMode),
    show_grid: bool,
    virtual_time: Duration,
    camera: Entity,
    camera_pose: GlobalTransform,
    view_size: UVec2,
    case: Case,
    phase: Phase,
    timing: FrameSamples,
    capture_index: usize,
    next_capture: f64,
    edit_count: usize,
    edit_value: f32,
    wind_revision_before_edit: u64,
    report: Value,
}

#[derive(Resource)]
struct RenderReport(Value);

pub(in super::super) fn enabled() -> bool {
    std::env::var_os("FEATHRISE_WIND_ZONE_FIXTURE_ASSETS").is_some()
}

pub(in super::super) fn take_report(world: &mut World) -> Option<Value> {
    world.remove_resource::<RenderReport>().map(|report| report.0)
}

pub(super) fn begin(world: &mut World, cube: &str) -> Result<(), String> {
    let id = record(world).ok_or("局部风区没有作者记录")?.id.clone();
    let (original, original_visibility) = world.query::<(Entity, &ScenePlacementInstance, &Visibility)>()
        .iter(world).find_map(|(entity, instance, visibility)|
            (instance.id() == id && instance.has_adopted_wind_zone(world, entity)).then_some((entity, *visibility)))
        .ok_or("局部风区没有已采用的作者根")?;
    let fixture_cube = world.query::<(Entity, &ScenePlacementInstance, &Visibility)>().iter(world)
        .find_map(|(entity, instance, visibility)|
            (instance.id() == cube && instance.is_active()).then_some((entity, *visibility)))
        .ok_or("局部风区对照缺少夹具立方体")?;
    let window = world.query_filtered::<(Entity, &Window), With<PrimaryWindow>>().single(world)
        .map(|(entity, window)| (entity, window.present_mode))
        .map_err(|_| "局部风区对照缺少独占窗口")?;
    let show_grid = world.resource::<EditorSettings>().editor_snapping.show_grid;
    let virtual_clock = world.resource::<Time<Virtual>>();
    if !virtual_clock.is_paused() { return Err("风摆预览须在普通编辑暂停状态中验收".into()); }
    let virtual_time = virtual_clock.elapsed();
    // 原界面已单独留图。隐藏夹具立方体和网格，避免它们覆盖比较用的植被像素。
    world.entity_mut(fixture_cube.0).insert(Visibility::Hidden);
    world.resource_mut::<EditorSettings>().editor_snapping.show_grid = false;
    world.get_mut::<Window>(window.0).unwrap().present_mode = PresentMode::AutoNoVsync;
    world.write_message(WeatherCommand::ApplyImmediate { kind: WeatherKind::Clear });

    world.resource_mut::<SceneEditorState>().orthographic = false;
    let (camera, view_size) = {
        let mut viewport = world.resource_mut::<SceneEditorViewportState>();
        // 草在前排、灌木在后排。取景覆盖两排的盒外端，也保留足够近的草叶像素。
        viewport.center = Vec3::new(0.0, 0.8, 0.0);
        viewport.extent = 12.4;
        viewport.yaw = 0.0;
        viewport.pitch = 0.365;
        (viewport.camera, viewport.render_size)
    };
    let (_, transform) = crate::viewport::editor_camera_pose(false, world.resource::<SceneEditorViewportState>());
    if world.get::<VegetationWindPreview>(camera).is_none_or(|preview| preview.playing) {
        return Err("正式场景相机的风摆预览应默认为关闭".into());
    }
    world.entity_mut(original).insert(Visibility::Hidden);
    world.insert_resource(Run {
        original, original_visibility, opposite: None, fixture_cube, window, show_grid, virtual_time,
        camera, camera_pose: transform.into(), view_size,
        case: Case::Background, phase: Phase::TogglePreview { playing: true, click: Some(0) },
        timing: FrameSamples::new(30, STEADY_FRAMES),
        capture_index: 0, next_capture: 0.0, edit_count: 0, edit_value: STRENGTH, wind_revision_before_edit: 0,
        report: json!({"position":transform.translation.to_array(), "rotation":transform.rotation.to_array(),
            "viewport_px":view_size.to_array(), "cases":{}, "capture_interval_seconds":CAPTURE_INTERVAL}),
    });
    Ok(())
}

pub(super) fn advance(world: &mut World) -> Result<bool, String> {
    let outcome = world.resource_scope(|world, mut run: Mut<Run>| {
        world.resource_mut::<Foreground>().clear();
        run.tick(world)
    });
    if !matches!(outcome, Ok(false)) {
        let run = world.remove_resource::<Run>().unwrap();
        run.restore(world);
        if outcome == Ok(true) {
            world.insert_resource(RenderReport(run.report));
        }
    }
    outcome
}

impl Run {
    fn restore(&self, world: &mut World) {
        if let Some(opposite) = self.opposite { world.despawn(opposite); }
        if let Ok(mut original) = world.get_entity_mut(self.original) { original.insert(self.original_visibility); }
        if let Ok(mut cube) = world.get_entity_mut(self.fixture_cube.0) { cube.insert(self.fixture_cube.1); }
        if let Some(mut window) = world.get_mut::<Window>(self.window.0) { window.present_mode = self.window.1; }
        world.resource_mut::<EditorSettings>().editor_snapping.show_grid = self.show_grid;
        if let Some(mut preview) = world.get_mut::<VegetationWindPreview>(self.camera) {
            preview.playing = false; // 异常退出也归还夹具相机；成功路径已用原按钮关闭。
        }
    }

    fn camera_ready(&self, world: &World) -> bool {
        let Some(pose) = world.get::<GlobalTransform>(self.camera) else { return false; };
        let (_, actual, position) = pose.to_scale_rotation_translation();
        let (_, expected, expected_position) = self.camera_pose.to_scale_rotation_translation();
        actual.dot(expected).abs() > 0.99999 && position.abs_diff_eq(expected_position, 0.0001)
            && world.get::<Camera>(self.camera).and_then(Camera::physical_target_size) == Some(self.view_size)
    }

    fn active(&self, world: &World, entity: Entity) -> bool {
        world.get::<ScenePlacementInstance>(entity).is_some_and(|instance| instance.has_adopted_wind_zone(world, entity))
    }

    fn scene_ready(&self, world: &World) -> bool {
        let expected_count = match self.case { Case::Background => 0, Case::Shelter | Case::Side => 1, Case::Overlap => 2 };
        let ready = if self.case == Case::Background {
            world.get::<InheritedVisibility>(self.original).is_some_and(|visibility| !visibility.get())
        } else {
            let strength = if self.case == Case::Shelter { 0.0 } else { STRENGTH };
            world.get::<LocalWindZone>(self.original).is_some_and(|zone| zone.strength == strength && zone.edge_fade == EDGE_FADE)
                && self.active(world, self.original)
        };
        ready && self.opposite.is_none_or(|entity| self.active(world, entity))
            && world.resource::<LocalWindField>().zone_count() == expected_count
            && world.get_resource::<GpuBladeRenderStats>().is_some_and(|stats| stats.drawn_draws > 0)
    }

    fn wind_time(&self, world: &World) -> f64 {
        let weather = world.resource::<LocalWindWeather>();
        // 本专项固定晴天背景风，将共享 Shader 相位换算为便于核对的时刻。
        self.virtual_time.as_secs_f64() + f64::from(weather.author_seconds)
            + f64::from(weather.background_phase_offset) / f64::from(weather.background_speed)
    }

    fn tick(&mut self, world: &mut World) -> Result<bool, String> {
        let clock = world.resource::<Time<Virtual>>();
        if !clock.is_paused() || clock.elapsed() != self.virtual_time {
            return Err("风摆预览推进了编辑器的世界时钟".into());
        }
        if !self.camera_ready(world) {
            if self.report["cases"].as_object().is_some_and(|cases| !cases.is_empty()) {
                return Err("风区对照过程中相机或分辨率发生变化".into());
            }
            return Ok(false);
        }
        match self.phase {
            Phase::TogglePreview { playing, click: Some(frame) } => {
                let button = action_button(world, EditorAction::ToggleWindPreview).ok_or("场景工具栏缺少风摆预览按钮")?;
                self.phase = Phase::TogglePreview { playing, click: click_control(world, button, frame)? };
            }
            Phase::TogglePreview { playing, click: None } => {
                let preview = world.get::<VegetationWindPreview>(self.camera).ok_or("正式场景相机丢失风摆预览状态")?;
                if preview.playing != playing { return Ok(false); }
                if playing {
                    request_screenshot(world, "wind-preview-enabled.png")?;
                    self.phase = Phase::ReadPreviewUi;
                } else {
                    self.phase = Phase::ConfirmStopped {
                        wind_time: self.wind_time(world),
                        until: world.resource::<Time<Real>>().elapsed_secs_f64() + CAPTURE_INTERVAL,
                    };
                }
            }
            Phase::ReadPreviewUi => {
                if screenshot_ready(world)? { self.phase = Phase::Measure; }
            }
            Phase::Measure => {
                if !self.scene_ready(world) {
                    self.timing.reset();
                    return Ok(false);
                }
                if let Some(timing) = self.timing.observe(world)? {
                    let weather = world.resource::<WeatherOutput>();
                    let background = json!({"strength":weather.wind, "direction_xz":weather.wind_direction.to_array()});
                    if !(weather.wind > 0.0 && weather.wind_direction.dot(Vec2::X) > 0.999)
                        || (!self.report["weather"].is_null() && self.report["weather"] != background)
                    {
                        return Err(format!("风区对照的背景风未保持相同晴天东风：{background}"));
                    }
                    eprintln!("风区帧间隔 {} {timing}", self.case.name());
                    self.report["weather"] = background;
                    self.report["cases"][self.case.name()] = json!({"frame_time":timing, "draws":
                        world.resource::<GpuBladeRenderStats>().drawn_draws, "frames":[],
                        "adopted_zones":world.resource::<LocalWindField>().zone_count()});
                    self.phase = Phase::Capture;
                }
            }
            Phase::Capture => {
                let now = world.resource::<Time<Real>>().elapsed_secs_f64();
                if now < self.next_capture { return Ok(false); }
                if !self.scene_ready(world) { return Err("局部风场或草叶绘制在截图时失效".into()); }
                let render_time = self.wind_time(world);
                let frames = self.report["cases"][self.case.name()]["frames"].as_array_mut().unwrap();
                if !render_time.is_finite()
                    || frames.last().and_then(|frame| frame["time"].as_f64()).is_some_and(|last| render_time <= last)
                {
                    return Err("打开风摆预览后，实际植被风相位未在取图间推进".into());
                }
                let name = format!("wind-{}-{:02}.png", self.case.name(), self.capture_index);
                let image = world.resource::<SceneEditorViewportState>()._image.clone();
                request_target_screenshot(world, &name, Screenshot::image(image))?;
                frames.push(json!({"file":name,"time":render_time}));
                self.next_capture = now + CAPTURE_INTERVAL;
                self.phase = Phase::Readback;
            }
            Phase::Readback => {
                if !screenshot_ready(world)? { return Ok(false); }
                self.capture_index += 1;
                if self.capture_index < FRAMES_PER_CASE { self.phase = Phase::Capture; }
                else { self.next_case(world)?; }
            }
            Phase::Edit => self.edit(world)?,
            Phase::ConfirmStopped { wind_time, until } => {
                if self.wind_time(world) != wind_time {
                    return Err("关闭风摆预览后，实际植被风相位没有冻结在当前姿态".into());
                }
                if world.resource::<Time<Real>>().elapsed_secs_f64() >= until
                    && record(world).is_some_and(|record| wind_zones::parameters(&record.asset_target) == Some((STRENGTH, EDGE_FADE)))
                    && adopted(world).is_some()
                {
                    self.report["preview_toolbar"] = json!({
                        "screenshot": "wind-preview-enabled.png",
                        "virtual_seconds_unchanged": self.virtual_time.as_secs_f64(),
                        "wind_phase_holds_after_stop": true,
                    });
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn next_case(&mut self, world: &mut World) -> Result<(), String> {
        self.capture_index = 0;
        self.timing.reset();
        self.phase = Phase::Measure;
        self.case = match self.case {
            Case::Background => {
                world.entity_mut(self.original).insert(self.original_visibility);
                let field = strength_field(world)?;
                commit(world, field, 0.0, NumericInputCommitSource::Text, true);
                Case::Shelter
            }
            Case::Shelter => {
                let field = strength_field(world)?;
                commit(world, field, STRENGTH, NumericInputCommitSource::Text, true);
                Case::Side
            }
            Case::Side => {
                // 第二盒只属于取证场景。通过正式内建摆放组件参与真实风场，并在保存前撤掉。
                let mut opposite = record(world).ok_or("缺少局部风区作者值")?.clone();
                opposite.id = "wind-zone-validation-opposite".into();
                opposite.translation[0] += OPPOSING_BOX_X;
                opposite.yaw_degrees -= 180.0;
                let scene = world.resource::<EditorAuthoringSession>().draft.as_ref().ok_or("场景草稿关闭")?.scene_id.clone();
                let root = world.spawn((ScenePlacementInstance::new(&scene, &opposite), Visibility::Inherited,
                    Transform::from_translation(Vec3::from_array(opposite.translation)).with_rotation(opposite.rotation())
                        .with_scale(Vec3::from_array(opposite.scale)))).id();
                feathrise_scene::spawn_builtin_placement_visual(&mut world.commands(), root, opposite.asset_target);
                self.opposite = Some(root);
                self.report["opposing_box_x_m"] = OPPOSING_BOX_X.into();
                Case::Overlap
            }
            Case::Overlap => {
                // 首次收到草稿变更时，真实时钟仍报告变更系统运行前一帧的间隔。
                self.timing = FrameSamples::new(1, EDIT_FRAMES);
                self.wind_revision_before_edit = world.resource::<LocalWindField>().revision();
                self.phase = Phase::Edit;
                Case::Overlap
            }
        };
        Ok(())
    }

    fn edit(&mut self, world: &mut World) -> Result<(), String> {
        let entity = strength_field(world)?;
        if self.edit_count != 0 {
            if record(world).and_then(|r| wind_zones::parameters(&r.asset_target)).map(|(strength, _)| strength)
                != Some(self.edit_value)
            {
                return Err("连续调风力没有通过原属性拖动事务更新作者数据".into());
            }
            if let Some(timing) = self.timing.observe(world)? {
                eprintln!("风区连续调参帧间隔 {timing}");
                self.report["edit_frame_time"] = timing;
                self.report["edit_updates"] = self.edit_count.into();
                self.report["edit_wind_revision_advance"] = world.resource::<LocalWindField>().revision()
                    .wrapping_sub(self.wind_revision_before_edit).into();
                // 结束原属性拖动事务，让保存重开继续核对初次设置的风力。
                commit(world, entity, STRENGTH, NumericInputCommitSource::Scrub, false);
                world.despawn(self.opposite.take().ok_or("反向风区丢失")?);
                self.phase = Phase::TogglePreview { playing: false, click: Some(0) };
                return Ok(());
            }
        }
        self.edit_value = 0.55 + (self.edit_count % 20) as f32 * 0.01;
        world.write_message(NumericInputChanged { entity, value: NumericValue::F32(self.edit_value) });
        self.edit_count += 1;
        Ok(())
    }
}

fn screenshot_ready(world: &mut World) -> Result<bool, String> {
    let Some(result) = world.get_resource_mut::<StartupScreenshot>().and_then(|mut shot| check_ready(&mut shot.0)) else {
        return Ok(false);
    };
    result?;
    world.remove_resource::<StartupScreenshot>();
    Ok(true)
}

fn strength_field(world: &mut World) -> Result<Entity, String> {
    wind_zone_input_button_for_validation(world, WindZoneField::Strength).ok_or("对照缺少原风力属性控件".into())
}

fn commit(world: &mut World, entity: Entity, value: f32, source: NumericInputCommitSource, changed: bool) {
    world.write_message(NumericInputCommitted { entity, value: NumericValue::F32(value),
        outcome: NumericInputCommitOutcome::Accepted, source, changed, edited: true });
}
