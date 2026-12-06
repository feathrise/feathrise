//! 自有工程环境验收。原控件修改全局和独立配方，引用与保存仍交给生产事务。

use bevy::{input::{ButtonState, keyboard::Key}, prelude::*, tasks::futures::check_ready, ui::RelativeCursorPosition};
use feathrise_atmosphere::{WeatherDebugOverride, WeatherOutput, WorldClock};
use feathrise_editor_ui::{ActiveNumericInput, NumericInputConfig, NumericInputDisabled, NumericInputDisplayText,
    NumericInputFieldButton, NumericInputValue, format_numeric_value};
use feathrise_environment::vegetation::wind::LocalWindWeather;
use feathrise_scene_content::{
    ActiveEnvironmentSimulation, DEFAULT_ENVIRONMENT_PROFILE_ID, EnvironmentSimulation, SceneEnvironmentSource, SceneId,
    WorldEnvironmentRegistry, resolve_scene_environment, wind_grade_strength,
};
use serde_json::{Value, json};

use super::{StartupScreenshot, key, named_button, pointer_context, ui_visible};
use crate::{
    authoring::{EditorAuthoringSession, EnvironmentNumericInputSlot, EnvironmentNumericKind, GlobalEnvironmentAuthoringState, GlobalEnvironmentNumericInputSlot},
    standalone::{scene_format_validation::action_button, validation_fixture::key_state},
    types::EditorAction,
    ui::{environment::{EnvironmentPage, EnvironmentPageState}, file_manager_validation::{mouse, move_cursor, pointer_click}},
    world_environment_controls::{BackgroundWindGradeInput, WorldEnvironmentControlsSlot},
};

const SKY_FOLDER: &str = "00-sky";
const GLOBAL_SKY: &str = "00-sky/day.ktx2";
const LOCAL_SKY: &str = "00-sky/night.ktx2";
const SCREENSHOT: &str = "scene-tree-environment.png";
const ORIGINAL_SCREENSHOT: &str = "scene-tree-environment-original.png";
const DEFAULT_SCREENSHOT: &str = "scene-tree-environment-default.png";
const LIBRARY_SCREENSHOT: &str = "scene-tree-environment-library.png";
const LOCAL_SCREENSHOT: &str = "scene-tree-environment-local.png";
const GLOBAL_WIND_GRADE: f32 = 12.34;
const GLOBAL_SLIDERS: [(&str, f32); 4] = [
    ("起始时间", 0.25), ("起始月份", 0.75), ("天气模式", 0.6),
    ("过渡进度", 0.5),
];

pub(in crate::standalone) fn enabled() -> bool {
    std::env::var("FEATHRISE_SCENE_TREE_STARTUP_VALIDATION").as_deref() == Ok("environment")
}

// 系统鼠标以整数物理像素命中。记录原轨道的几何与点击，核对该像素能选中的精确分钟。
#[derive(Clone, Copy, Debug, serde::Serialize)]
struct HourClick { center: f64, width: f64, pixel: f64 }

impl HourClick {
    fn hour(self) -> f32 {
        use crate::world_environment_controls::{centered_cursor_x_to_ratio, hour_from_ratio};
        hour_from_ratio(centered_cursor_x_to_ratio(((self.pixel - self.center) / self.width) as f32))
    }
}

#[derive(Resource, Clone, Copy, Default)]
struct HourClicks { global: Option<HourClick>, local: Option<HourClick>, local_morning: Option<HourClick> }

#[derive(Resource)]
struct SkyDrag { initial: f32, held: f32, released: f32, saves: u64, undo: usize, revision: u64 }

fn recipe_matches(value: &EnvironmentSimulation, grade: f32) -> bool {
    value.month == 9 && value.day == 15 && value.paused && value.weather_mode_index == 3
        && (value.weather_transition - 0.5).abs() < 0.01 && value.wind_grade == Some(grade)
}

fn runtime_matches(world: &World, value: &EnvironmentSimulation) -> bool {
    // 解析结果之外再读实际天气和供草、网格植被采样的共享背景风。
    world.get_resource::<ActiveEnvironmentSimulation>()
        .is_some_and(|active| active.configuration.as_ref() == Some(value))
        && world.get_resource::<WorldClock>().is_some_and(|clock|
            (clock.hour_for_display() - value.hour).abs() < 0.03
                && clock.month() == value.month && clock.day() == value.day)
        && world.get_resource::<WeatherDebugOverride>().is_some_and(|weather|
            weather.mode_index() == usize::from(value.weather_mode_index)
                && (weather.preview() - value.weather_transition).abs() < 0.01)
        && world.get_resource::<WeatherOutput>().is_some_and(|weather| {
            value.wind_grade.map_or(weather.wind_grade > 0.0, |grade| weather.wind_grade == grade)
                && world.get_resource::<LocalWindWeather>()
                    .is_some_and(|wind| wind.strength == wind_grade_strength(weather.wind_grade))
        })
}

fn controls_hidden(world: &mut World) -> bool {
    world.query_filtered::<&ComputedNode, With<WorldEnvironmentControlsSlot>>().single(world)
        .is_ok_and(ComputedNode::is_empty)
}

// 同时核对用户可见的来源文字和所选按钮底边。方案同名时仍能识别跟随默认与直接引用。
fn source_visible(world: &mut World, source: &str) -> bool {
    let label = format!("当前使用：{source}");
    world.query::<(Entity, &Text)>().iter(world).any(|(entity, text)| text.as_str() == label && ui_visible(world, entity))
        && named_button(world, source).is_some_and(|button| ui_visible(world, button)
            && world.get::<Node>(button).is_some_and(|node| node.border.bottom == px(3)))
}

/// 从实窗截图采样卡片右侧没有文字的区域，验证 GPU 实际显示的工程资源或原生天空。
fn sky_screenshot(world: &mut World, name: &str, profile: Option<&str>, cube: Option<&'static str>) -> Result<bool, String> {
    use image::GenericImageView;
    // 上一步可能正在右栏底部调节时间，此处把原滚动面板移回顶部再检查卡片。
    let mut scrolls = world.query_filtered::<(&ComputedNode, &mut ScrollPosition), With<crate::components::SceneEditorRightPanelScroll>>();
    if let Some((_, mut scroll)) = scrolls.iter_mut(world).find(|(node, pos)| !node.is_empty() && pos.y != 0.) {
        scroll.y = 0.;
        return Ok(false);
    }
    let Some(rect) = crate::ui::environment::preview::displayed_rect(world, profile, cube) else { return Ok(false); };
    super::request_checked_screenshot(world, name, super::Screenshot::primary_window(), move |image| {
        let sample = |y: f32| {
            let p = rect.min + rect.size() * Vec2::new(0.80, y);
            image.get_pixel(p.x as u32, p.y as u32).0.map(i16::from)
        };
        let [r, g, b, _] = sample(0.27);
        let valid = match cube {
            Some(GLOBAL_SKY) => r > g + 15 && g > b + 15,
            Some(LOCAL_SKY) => b > g + 15 && g > r + 15,
            _ => { let lower = sample(0.71); [r, g, b].iter().zip(lower).any(|(a, b)| (a - b).abs() > 2) },
        };
        if valid { Ok(()) } else { Err(format!("天空预览实窗像素与来源 {cube:?} 不符：{r}/{g}/{b}，下面为 {:?}", sample(0.71))) }
    })?;
    Ok(true)
}

fn screenshot_ready(world: &mut World) -> Result<bool, String> {
    let Some(result) = world.get_resource_mut::<StartupScreenshot>().and_then(|mut shot| check_ready(&mut shot.0))
        else { return Ok(false); };
    result?;
    world.remove_resource::<StartupScreenshot>();
    Ok(true)
}

pub(super) fn reopened(world: &mut World, scene: &SceneId) -> Option<Value> {
    let draft = world.resource::<EditorAuthoringSession>().draft.as_ref()?;
    if &draft.scene_id != scene || draft.environment_dirty { return None; }
    let environment = &draft.manifest.environment;
    let SceneEnvironmentSource::Shared(id) = &environment.source else { return None; };
    let registry = world.resource::<WorldEnvironmentRegistry>();
    let profile = registry.library.profiles.get(id)?;
    let resolved = resolve_scene_environment(environment, &registry.celestial_lighting, &registry.library);
    if registry.revision == 0 || registry.last_error.is_some()
        || &registry.library.default_profile_id != id || resolved.profile_id.as_ref() != Some(id)
        || resolved.missing_profile.is_some() || !recipe_matches(&profile.appearance.simulation, GLOBAL_WIND_GRADE)
        || profile.appearance.skybox_path.as_deref() != Some(GLOBAL_SKY) || environment.skybox_path.as_deref() != Some(LOCAL_SKY)
        || resolved.environment.skybox_path.as_deref() != Some(GLOBAL_SKY)
        || resolved.environment.simulation.as_ref() != Some(&profile.appearance.simulation)
        || !environment.simulation.as_ref().is_some_and(|local| recipe_matches(local, 0.0))
    { return None; }
    let (id, name, simulation, local, diffuse) = (id.clone(), profile.name.clone(),
        profile.appearance.simulation, environment.simulation, resolved.environment.environment_diffuse_intensity);
    let visible = source_visible(world, "引用方案") && [&name[..], "只读 · 跟随所引用的方案"].into_iter().all(|label|
        world.query::<(Entity, &Text)>().iter(world).any(|(entity, text)| text.as_str() == label && ui_visible(world, entity)));
    if !visible {
        if let Some(tab) = named_button(world, "场景环境").or_else(|| named_button(world, "环境")) {
            world.entity_mut(tab).insert(feathrise_editor_ui::EditorButtonClick::triggered());
        }
        return None;
    }
    if !controls_hidden(world) || !runtime_matches(world, &simulation)
        || !diffuse_displayed(world, EnvironmentPage::Scene, diffuse) { return None; }
    Some(json!({"profile_id": id, "profile_name": name, "scene_source": "shared",
        "visible_source": "当前使用：引用方案", "simulation": simulation, "local_simulation": local, "diffuse": diffuse,
        "profile_skybox": GLOBAL_SKY, "scene_skybox": LOCAL_SKY,
        "shared_controls_hidden": true, "runtime_adopted": true}))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::standalone) struct Step { phase: Phase, frame: u8, pending_click: Option<(Entity, bool)> }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Tool, ReselectOriginal, Original, OriginalScreenshot, Library, Create, ConfirmNew, SetDefault, SkyDragSave, OpenGlobalTime, Pause, Global(usize), GlobalWeather, OpenGlobalWind, GlobalCustom, GlobalDone, CloseGlobalWind, CloseGlobalTime, SelectOther, Scene, Choose,
    Bind, Shared, OpenLinked, Linked, LibraryScreenshot, SceneForLocal, MakeLocal, OpenLocalTime, LocalCopy, OpenLocalWind, DragSave(DragSave), FollowLocal, FollowingLocal, RestoreCustom, RestoredCustom,
    WindInput(bool), WindType(bool, Entity), WindCommit(bool, usize), WindApplied(bool, usize), UndoLocal, UndoneLocal, RedoLocal, LocalDone,
    LocalScreenshot, Inherit, Default, DefaultScreenshot, RestoreLocal, RestoredLocal, InheritAgain, DefaultAgain,
    ChooseAgain, BindAgain, Capture, Screenshot, SkyFile(SkyPick, FileStep),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SkyPick { Global, CancelLocal, Local }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FileStep { Open, Directory, File, Confirm, Applied }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DragSave { frame: u8, save_before: u64, revision_before: u64, undo_before: usize }

impl Step {
    pub(super) fn begin() -> Self { Self { phase: Phase::Tool, frame: 0, pending_click: None } }
    fn next(&mut self, phase: Phase) { *self = Self { phase, frame: 0, pending_click: None }; }
    fn button(&self) -> Option<Entity> { self.pending_click.map(|(entity, _)| entity) }
}

fn created_profile(world: &World) -> Option<(String, String)> {
    let global = world.resource::<GlobalEnvironmentAuthoringState>();
    let mut profiles = global.draft.library.profiles.iter()
        .filter(|(id, _)| id.as_str() != DEFAULT_ENVIRONMENT_PROFILE_ID);
    let (id, profile) = profiles.next()?;
    // 独占夹具只允许原按钮新建的一套方案，不能认领历史工程或已存在的配方。
    profiles.next().is_none().then(|| (id.clone(), profile.name.clone()))
}

fn profile_simulation(world: &World, id: &str) -> Option<EnvironmentSimulation> {
    world.resource::<GlobalEnvironmentAuthoringState>().draft.library.profiles.get(id)
        .map(|profile| profile.appearance.simulation)
}

fn scene_simulation(world: &World) -> Option<EnvironmentSimulation> {
    world.resource::<EditorAuthoringSession>().draft.as_ref()?.manifest.environment.simulation
}

fn project_default(world: &World, id: &str) -> bool {
    let global = world.resource::<GlobalEnvironmentAuthoringState>();
    global.draft.library.default_profile_id == id
}

fn scene_references(world: &World, id: &str) -> bool {
    world.resource::<EditorAuthoringSession>().draft.as_ref().is_some_and(|draft| {
        draft.environment_dirty && matches!(&draft.manifest.environment.source,
            SceneEnvironmentSource::Shared(active) if active == id)
    })
}

fn resolved_simulation(world: &World) -> Option<EnvironmentSimulation> {
    let session = world.resource::<EditorAuthoringSession>();
    let global = world.resource::<GlobalEnvironmentAuthoringState>();
    resolve_scene_environment(&session.draft.as_ref()?.manifest.environment,
        &global.draft.celestial_lighting, &global.draft.library).environment.simulation
}

pub(super) fn advance(world: &mut World, step: &mut Step) -> Result<Option<Value>, String> {
    let hits = world.get_resource::<HourClicks>().copied().unwrap_or_default();
    let global_matches = |value: &EnvironmentSimulation| recipe_matches(value, GLOBAL_WIND_GRADE)
        && hits.global.is_some_and(|hit| hit.hour() == value.hour);
    let local_matches = |value: &EnvironmentSimulation| recipe_matches(value, 0.0)
        && hits.local.is_some_and(|hit| hit.hour() == value.hour);
    let expected = created_profile(world);
    let (label, next) = match step.phase {
        Phase::Tool => ("环境", Phase::ReselectOriginal),
        Phase::ReselectOriginal => ("场景自身", Phase::Original),
        Phase::Original => {
            let draft = world.resource::<EditorAuthoringSession>().draft.as_ref().ok_or("缺少原有场景夹具")?;
            if draft.manifest.environment.source != SceneEnvironmentSource::Legacy || draft.environment_dirty {
                return Err("重选场景自身改变了原有场景配置".into());
            }
            if !source_visible(world, "场景自身") { return Ok(None); }
            if !sky_screenshot(world, ORIGINAL_SCREENSHOT, None, None)? { return Ok(None); }
            step.next(Phase::OriginalScreenshot);
            return Ok(None);
        }
        Phase::OriginalScreenshot => {
            if screenshot_ready(world)? { step.next(Phase::Library); }
            return Ok(None);
        }
        Phase::Library | Phase::Scene | Phase::SceneForLocal => {
            let (page, label, next) = match step.phase {
                Phase::Library => (EnvironmentPage::Library, "全局环境库", Phase::Create),
                Phase::Scene => (EnvironmentPage::Scene, "场景环境", Phase::Choose),
                _ => (EnvironmentPage::Scene, "场景环境", Phase::MakeLocal),
            };
            // 卡片切换会触发布局更新。收到真实页签切换后再找下一页的控件。
            if step.pending_click.is_none() && world.resource::<EnvironmentPageState>().page == page {
                step.next(next);
            } else if let Some(button) = step.button().or_else(|| named_button(world, label)) {
                click(world, step, button, step.phase)?;
            }
            return Ok(None);
        }
        Phase::Create => ("新建方案", Phase::ConfirmNew),
        Phase::ConfirmNew => ("确认", Phase::SetDefault),
        Phase::OpenGlobalTime => ("时间与天气", Phase::Pause),
        Phase::OpenGlobalWind => ("背景风", Phase::GlobalCustom),
        Phase::CloseGlobalWind => ("背景风", Phase::CloseGlobalTime),
        Phase::CloseGlobalTime => ("时间与天气", Phase::SelectOther),
        Phase::SelectOther => ("默认环境", Phase::Scene),
        Phase::OpenLocalTime => ("时间与天气", Phase::LocalCopy),
        Phase::OpenLocalWind => ("背景风", Phase::FollowLocal),
        Phase::SetDefault => {
            let Some((id, _)) = expected.as_ref() else { return Ok(None); };
            if step.pending_click.is_none() && project_default(world, id) { step.next(Phase::SkyFile(SkyPick::Global, FileStep::Open)); }
            else if let Some(button) = step.button().or_else(|| named_button(world, "设为工程默认")) {
                click(world, step, button, Phase::SetDefault)?;
            }
            return Ok(None);
        }
        Phase::SkyFile(which, stage) => {
            pick_sky_file(world, step, which, stage)?;
            return Ok(None);
        }
        Phase::SkyDragSave => {
            if sky_drag_save(world, step)? { step.next(Phase::OpenGlobalTime); }
            return Ok(None);
        }
        Phase::Pause => {
            let Some((id, _)) = expected.as_ref() else { return Ok(None); };
            if step.pending_click.is_none() && profile_simulation(world, id).is_some_and(|value| value.paused) {
                step.next(Phase::Global(0));
            } else if let Some(button) = step.button().or_else(|| named_button(world, "时间暂停：关"))
                .or_else(|| named_button(world, "时间暂停：开"))
            { click(world, step, button, Phase::Pause)?; }
            return Ok(None);
        }
        Phase::Global(index) => {
            if index == GLOBAL_SLIDERS.len() { step.next(Phase::GlobalWeather); }
            else { slider(world, step, GLOBAL_SLIDERS[index], Phase::Global(index + 1))?; }
            return Ok(None);
        }
        Phase::GlobalWeather => {
            let Some((id, _)) = expected.as_ref() else { return Ok(None); };
            if !profile_simulation(world, id).is_some_and(|value| value.wind_grade.is_none()
                && global_matches(&EnvironmentSimulation { wind_grade: Some(GLOBAL_WIND_GRADE), ..value }))
            { return Err(format!("全局滑块未写入对应物理像素的配置：预期时间 {:?}，实际 {:?}", hits.global.map(HourClick::hour), profile_simulation(world, id))); }
            step.next(Phase::OpenGlobalWind);
            return Ok(None);
        }
        Phase::GlobalCustom => ("自定义", Phase::WindInput(false)),
        Phase::GlobalDone => {
            let Some((id, _)) = expected.as_ref() else { return Ok(None); };
            if !profile_simulation(world, id).as_ref().is_some_and(global_matches) {
                return Err("没有将时间、天气与精确背景风级写入全局方案".into());
            }
            step.next(Phase::CloseGlobalWind);
            return Ok(None);
        }
        Phase::Choose => ("引用方案", Phase::Bind),
        Phase::ChooseAgain => ("引用方案", Phase::BindAgain),
        Phase::Bind | Phase::BindAgain => {
            let Some((id, name)) = expected.as_ref() else { return Ok(None); };
            let next = if matches!(step.phase, Phase::BindAgain) { Phase::Capture } else { Phase::Shared };
            if step.pending_click.is_none() && scene_references(world, id) { step.next(next); return Ok(None); }
            if let Some(button) = step.button().or_else(|| named_button(world, &format!("{name} · 工程默认")))
                .or_else(|| named_button(world, name))
            { click(world, step, button, next)?; }
            return Ok(None);
        }
        Phase::Shared => {
            if !controls_hidden(world) || !source_visible(world, "引用方案") { return Ok(None); }
            if !resolved_simulation(world).as_ref().is_some_and(global_matches) {
                return Err("共享场景没有采用全局方案的完整模拟配置".into());
            }
            if !resolved_simulation(world).as_ref().is_some_and(|value| runtime_matches(world, value)) {
                return Ok(None);
            }
            if world.resource::<GlobalEnvironmentAuthoringState>().selected_environment_id.as_deref() != Some(DEFAULT_ENVIRONMENT_PROFILE_ID) {
                return Err("库中尚未切换到与场景引用不同的方案".into());
            }
            step.next(Phase::OpenLinked);
            return Ok(None);
        }
        Phase::OpenLinked => ("编辑此方案", Phase::Linked),
        Phase::Linked => {
            let Some((id, _)) = expected.as_ref() else { return Ok(None); };
            if world.resource::<crate::ui::environment::EnvironmentPageState>().page != crate::ui::environment::EnvironmentPage::Library
                || world.resource::<GlobalEnvironmentAuthoringState>().selected_environment_id.as_ref() != Some(id) { return Ok(None); }
            if named_button(world, "全局环境库").is_none() { return Ok(None); }
            let diffuse = world.resource::<SkyDrag>().released;
            if !diffuse_displayed(world, EnvironmentPage::Library, diffuse) { return Ok(None); }
            if !sky_screenshot(world, LIBRARY_SCREENSHOT, Some(id), Some(GLOBAL_SKY))? { return Ok(None); }
            step.next(Phase::LibraryScreenshot);
            return Ok(None);
        }
        Phase::LibraryScreenshot => {
            if screenshot_ready(world)? { step.next(Phase::SceneForLocal); }
            return Ok(None);
        }
        Phase::MakeLocal => ("场景自身", Phase::SkyFile(SkyPick::CancelLocal, FileStep::Open)),
        Phase::LocalCopy => {
            let local = world.resource::<EditorAuthoringSession>().draft.as_ref().is_some_and(|draft|
                draft.manifest.environment.source == SceneEnvironmentSource::Local);
            if !local { return Ok(None); }
            if !scene_simulation(world).as_ref().is_some_and(global_matches) {
                return Err("制作场景独立副本没有复制全局时间、天气和背景风级".into());
            }
            let session = world.resource::<EditorAuthoringSession>();
            step.next(Phase::DragSave(DragSave { frame: 0, save_before: session.successful_save_sequence,
                revision_before: session.revision, undo_before: session.undo.len() }));
            return Ok(None);
        }
        Phase::DragSave(mut probe) => {
            if drag_save(world, &mut probe)? { step.next(Phase::OpenLocalWind); }
            else { step.phase = Phase::DragSave(probe); }
            return Ok(None);
        }
        Phase::FollowLocal => ("随天气", Phase::FollowingLocal),
        Phase::FollowingLocal => {
            let Some(value) = scene_simulation(world) else { return Ok(None); };
            if value.wind_grade.is_some() || !local_matches(&EnvironmentSimulation { wind_grade: Some(0.0), ..value }) {
                return Err("切回随天气时没有清除独立场景的显式风级".into());
            }
            if !runtime_matches(world, &value) { return Ok(None); }
            step.next(Phase::RestoreCustom);
            return Ok(None);
        }
        Phase::RestoreCustom | Phase::UndoLocal | Phase::RedoLocal => {
            let (action, next) = match step.phase {
                Phase::RestoreCustom => (EditorAction::Undo, Phase::RestoredCustom),
                Phase::UndoLocal => (EditorAction::Undo, Phase::UndoneLocal),
                _ => (EditorAction::Redo, Phase::LocalDone),
            };
            // 顶栏历史是图标按钮，按原动作身份查找，再用窗口指针完整点击。
            if let Some(button) = step.button().or_else(|| action_button(world, action)) {
                click(world, step, button, next)?;
            }
            return Ok(None);
        }
        Phase::RestoredCustom => {
            let Some(value) = scene_simulation(world) else { return Ok(None); };
            if value.wind_grade != Some(GLOBAL_WIND_GRADE) {
                return Err("撤销随天气没有恢复复制来的精确自定义风级".into());
            }
            step.next(Phase::WindInput(true));
            return Ok(None);
        }
        Phase::WindInput(local) => {
            let Some((root, button)) = wind_input(world)? else { return Ok(None); };
            click(world, step, button, Phase::WindType(local, root))?;
            return Ok(None);
        }
        Phase::WindType(local, root) => {
            if world.resource::<ActiveNumericInput>().entity != Some(root) {
                return Err("背景风级没有取得公共数值框的精确输入焦点".into());
            }
            let text = if local { "0.00" } else { "12.34" };
            let history = world.resource::<EditorAuthoringSession>().undo.len();
            key(world, KeyCode::Digit0, Key::Character(text.into()), Some(text.into()))?;
            step.next(Phase::WindCommit(local, history));
            return Ok(None);
        }
        Phase::WindCommit(local, history) => {
            if world.resource::<EditorAuthoringSession>().undo.len() != history {
                return Err("精确键入风级时提前形成了作者历史".into());
            }
            key(world, KeyCode::Enter, Key::Enter, None)?;
            step.next(Phase::WindApplied(local, history));
            return Ok(None);
        }
        Phase::WindApplied(local, history) => {
            if world.resource::<EditorAuthoringSession>().undo.len() != history + 1 {
                return Err("背景风级精确提交没有形成一笔历史".into());
            }
            step.next(if local { Phase::UndoLocal } else { Phase::GlobalDone });
            return Ok(None);
        }
        Phase::UndoneLocal => {
            let Some(value) = scene_simulation(world) else { return Ok(None); };
            let expected = EnvironmentSimulation { wind_grade: Some(GLOBAL_WIND_GRADE), ..value };
            if value != expected || !local_matches(&EnvironmentSimulation {
                wind_grade: Some(0.0), ..value
            }) { return Err("撤销没有单独恢复最后一次风级输入".into()); }
            if !runtime_matches(world, &value) { return Ok(None); }
            step.next(Phase::RedoLocal);
            return Ok(None);
        }
        Phase::LocalDone => {
            let Some((id, _)) = expected.as_ref() else { return Ok(None); };
            if !scene_simulation(world).as_ref().is_some_and(local_matches)
                || !profile_simulation(world, id).as_ref().is_some_and(global_matches)
            { return Err("场景独立模拟配置未生效，或反向改写了全局方案".into()); }
            if !scene_simulation(world).as_ref().is_some_and(|value| runtime_matches(world, value)) {
                return Ok(None);
            }
            if !sky_screenshot(world, LOCAL_SCREENSHOT, None, Some(LOCAL_SKY))? { return Ok(None); }
            step.next(Phase::LocalScreenshot);
            return Ok(None);
        }
        Phase::LocalScreenshot => {
            if screenshot_ready(world)? { step.next(Phase::Inherit); }
            return Ok(None);
        }
        Phase::Inherit => ("工程默认", Phase::Default),
        Phase::InheritAgain => ("工程默认", Phase::DefaultAgain),
        Phase::Default | Phase::DefaultAgain => {
            let inherited = world.resource::<EditorAuthoringSession>().draft.as_ref().is_some_and(|draft|
                draft.manifest.environment.source == SceneEnvironmentSource::InheritDefault);
            if !inherited || !controls_hidden(world) || !source_visible(world, "工程默认") { return Ok(None); }
            if !resolved_simulation(world).as_ref().is_some_and(global_matches)
                || !scene_simulation(world).as_ref().is_some_and(local_matches)
            { return Err("切回工程默认没有恢复全局模拟配置，或丢失了场景独立副本".into()); }
            if !resolved_simulation(world).as_ref().is_some_and(|value| runtime_matches(world, value)) {
                return Ok(None);
            }
            if step.phase == Phase::Default {
                if !sky_screenshot(world, DEFAULT_SCREENSHOT, None, Some(GLOBAL_SKY))? { return Ok(None); }
                step.next(Phase::DefaultScreenshot);
            } else { step.next(Phase::ChooseAgain); }
            return Ok(None);
        }
        Phase::DefaultScreenshot => {
            if screenshot_ready(world)? { step.next(Phase::RestoreLocal); }
            return Ok(None);
        }
        Phase::RestoreLocal => ("场景自身", Phase::RestoredLocal),
        Phase::RestoredLocal => {
            let local = world.resource::<EditorAuthoringSession>().draft.as_ref().is_some_and(|draft|
                draft.manifest.environment.source == SceneEnvironmentSource::Local);
            if !local || !source_visible(world, "场景自身") { return Ok(None); }
            if !scene_simulation(world).as_ref().is_some_and(local_matches) {
                return Err("重新独立时没有恢复已保存的场景配方".into());
            }
            if !scene_simulation(world).as_ref().is_some_and(|value| runtime_matches(world, value)) {
                return Ok(None);
            }
            step.next(Phase::InheritAgain);
            return Ok(None);
        }
        Phase::Capture | Phase::Screenshot => {
            let Some((id, name)) = expected else { return Ok(None); };
            if !scene_references(world, &id) || !project_default(world, &id) || !controls_hidden(world) {
                return Ok(None);
            }
            let global = profile_simulation(world, &id).ok_or("环境方案已失效")?;
            let local = scene_simulation(world).ok_or("场景独立副本已丢失")?;
            if !global_matches(&global) || !local_matches(&local)
                || resolved_simulation(world) != Some(global)
            { return Err("保存前的共享引用没有恢复完整全局方案".into()); }
            if step.phase == Phase::Capture {
                if named_button(world, "场景环境").is_none() { return Ok(None); }
                if !sky_screenshot(world, SCREENSHOT, None, Some(GLOBAL_SKY))? { return Ok(None); }
                step.next(Phase::Screenshot);
            } else if screenshot_ready(world)? {
                return Ok(Some(json!({"startup": {"environment": {
                    "profile_id": id, "profile_name": name, "scene_source": "shared",
                    "simulation": global, "local_simulation": local, "global_click": hits.global, "local_click": hits.local, "inherited_default_verified": true,
                    "shared_controls_hidden": true, "runtime_adopted": true,
                    "local_zero_wind_adopted": true, "follow_weather_adopted": true, "undo_redo_verified": true,
                    "skybox_picker_cancelled": true, "profile_skybox": GLOBAL_SKY, "scene_skybox": LOCAL_SKY,
                    "drag_save_verified": true, "diffuse": world.resource::<SkyDrag>().released,
                    "linked_profile_opened": true, "library_screenshot": LIBRARY_SCREENSHOT,
                    "local_restored": true, "local_screenshot": LOCAL_SCREENSHOT, "screenshot": SCREENSHOT
                }}})));
            }
            return Ok(None);
        }
    };
    if let Some(button) = step.button().or_else(|| named_button(world, label)) {
        click(world, step, button, next)?;
    }
    Ok(None)
}

/// 用相同的文件行和确认按钮依次验证方案写入、场景取消和场景写入。
fn pick_sky_file(world: &mut World, step: &mut Step, which: SkyPick, stage: FileStep) -> Result<(), String> {
    use crate::ui::file_manager::{FileAction, FileManagerButton, FileManagerState};
    let next = |stage| Phase::SkyFile(which, stage);
    if stage == FileStep::Open {
        if let Some(button) = step.button().or_else(|| named_button(world, "选择资源")) {
            click(world, step, button, next(FileStep::Directory))?;
        }
        return Ok(());
    }
    let files = world.resource::<FileManagerState>();
    if stage == FileStep::Applied {
        if !files.windows.is_empty() { return Ok(()); }
        let global = world.resource::<GlobalEnvironmentAuthoringState>().selected_environment()
            .and_then(|profile| profile.appearance.skybox_path.as_deref());
        let local = world.resource::<EditorAuthoringSession>().draft.as_ref()
            .and_then(|draft| draft.manifest.environment.skybox_path.as_deref());
        let (expected_local, following) = match which {
            SkyPick::Global => (None, Phase::SkyDragSave),
            SkyPick::CancelLocal => (Some(GLOBAL_SKY), Phase::SkyFile(SkyPick::Local, FileStep::Open)),
            SkyPick::Local => (Some(LOCAL_SKY), Phase::OpenLocalTime),
        };
        if global != Some(GLOBAL_SKY) || local != expected_local {
            return Err(format!("天空文件选择 {which:?} 回填错误：方案 {global:?}，场景 {local:?}"));
        }
        step.next(following);
        return Ok(());
    }
    let Some(window) = files.windows.iter().find(|w| Some(w.id) == files.focused && !w.loading) else { return Ok(()); };
    let id = window.id;
    match stage {
        FileStep::Directory => {
            if window.directory().is_some_and(|p| p.ends_with(SKY_FOLDER)) {
                if window.entries.len() != 2 || !window.entries.iter().all(|row| matches!(row.name.as_str(), "day.ktx2" | "night.ktx2")) {
                    return Err("天空选择窗没有过滤普通文件和 IBL 派生图".into());
                }
                step.next(next(FileStep::File));
            } else if which != SkyPick::Global {
                return Err("替换天空资源时未从原文件所在目录打开".into());
            } else if let Some(row) = super::creation::picker_row(world, id, SKY_FOLDER) {
                click(world, step, row, next(FileStep::Directory))?;
            }
        }
        FileStep::File => {
            let name = if which == SkyPick::Global { GLOBAL_SKY } else { LOCAL_SKY };
            if let Some(row) = super::creation::picker_row(world, id, name) { click(world, step, row, next(FileStep::Confirm))?; }
        }
        FileStep::Confirm => {
            let action = if which == SkyPick::CancelLocal { FileAction::CancelPicker } else { FileAction::ChooseClip };
            if let Some(button) = world.query::<(Entity, &FileManagerButton)>().iter(world).find_map(|(entity, button)|
                (button.window == Some(id) && button.action == action && ui_visible(world, entity)
                    && world.get::<bevy::ui::InteractionDisabled>(entity).is_none()).then_some(entity)) {
                click(world, step, button, next(FileStep::Applied))?;
            }
        }
        _ => unreachable!(),
    }
    Ok(())
}

fn wind_input(world: &mut World) -> Result<Option<(Entity, Entity)>, String> {
    let Some(root) = world.query_filtered::<Entity, (With<BackgroundWindGradeInput>, Without<NumericInputDisabled>)>()
        .single(world).ok() else { return Ok(None); };
    Ok(visible_numeric_button(world, root)?.map(|button| (root, button)))
}

fn visible_numeric_button(world: &mut World, root: Entity) -> Result<Option<Entity>, String> {
    let button = world.query::<(Entity, &NumericInputFieldButton)>().iter(world)
        .find_map(|(entity, button)| (button.root == root).then_some(entity))
        .ok_or("环境字段缺少公共数值输入按钮")?;
    if !ui_visible(world, button) {
        crate::standalone::validation_fixture::reveal_property_control(world, button)?;
        return Ok(None);
    }
    Ok(Some(button))
}

fn diffuse_root(world: &mut World, page: EnvironmentPage) -> Option<Entity> {
    let kind = EnvironmentNumericKind::EnvironmentDiffuseIntensity;
    match page {
        EnvironmentPage::Library => world.query::<(&GlobalEnvironmentNumericInputSlot, &Children)>().iter(world)
            .find(|(slot, _)| slot.0 == kind).and_then(|(_, children)| children.first().copied()),
        EnvironmentPage::Scene => world.query::<(&EnvironmentNumericInputSlot, &Children)>().iter(world)
            .find(|(slot, _)| slot.0 == kind).and_then(|(_, children)| children.first().copied()),
    }
}

/// 页签和方案可先于公共数字框回显更新，以可见字段文字核对截图时机。
fn diffuse_displayed(world: &mut World, page: EnvironmentPage, expected: f32) -> bool {
    let Some(root) = diffuse_root(world, page) else { return false; };
    let (Some(value), Some(config)) = (world.get::<NumericInputValue>(root), world.get::<NumericInputConfig>(root))
        else { return false; };
    if value.0.as_f32() != Some(expected) { return false; }
    let display = format_numeric_value(value.0, config.0);
    world.query::<(Entity, &NumericInputDisplayText, &Text)>().iter(world)
        .any(|(entity, label, text)| label.root == root && text.as_str() == display && ui_visible(world, entity))
}

/// 在原数值框左拖途中按 Ctrl+S，再移动一段。单笔历史、保存回执与宿主回读必须对应松手值。
fn sky_drag_save(world: &mut World, step: &mut Step) -> Result<bool, String> {
    let current = world.resource::<GlobalEnvironmentAuthoringState>().selected_environment()
        .ok_or("天空拖动缺少选中的全局方案")?.appearance.environment_diffuse_intensity;
    let session = world.resource::<EditorAuthoringSession>();
    let (saves, undo, saving) = (session.successful_save_sequence, session.undo.len(), session.saving);
    let revision = world.resource::<GlobalEnvironmentAuthoringState>().revision;
    if step.frame > 7 {
        let probe = world.resource::<SkyDrag>();
        if saves == probe.saves || saving { return Ok(false); }
        // 全局保存成功会裁掉已落盘的历史，单笔提交以全局修订恰好增加一次为准。
        if revision != probe.revision.wrapping_add(1) || current != probe.released { return Err("天空拖动在保存后丢失最终值或修订笔数不符".into()); }
        return Ok(true);
    }
    let Some(root) = diffuse_root(world, EnvironmentPage::Library) else { return Ok(false); };
    let Some(button) = visible_numeric_button(world, root)? else { return Ok(false); };
    let (window, mut pos) = pointer_context(world, button)?;
    pos.x += if step.frame >= 6 { 30.0 } else if step.frame >= 2 { 14.0 } else { 0.0 };
    move_cursor(world, window, pos);
    match step.frame {
        0 => world.insert_resource(SkyDrag { initial: current, held: current, released: current, saves, undo, revision }),
        1 => {
            if world.get::<feathrise_editor_ui::UiInteraction>(button) != Some(&feathrise_editor_ui::UiInteraction::Hovered) { return Ok(false); }
            mouse(world, window, ButtonState::Pressed);
        }
        3 => {
            let mut probe = world.resource_mut::<SkyDrag>();
            if current == probe.initial { return Ok(false); }
            probe.held = current;
            key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Pressed);
        }
        4 => key_state(world, window, KeyCode::KeyS, Key::Character("s".into()), ButtonState::Pressed),
        5 => {
            key_state(world, window, KeyCode::KeyS, Key::Character("s".into()), ButtonState::Released);
            key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Released);
        }
        7 => {
            let requested = world.resource::<crate::resources::SceneEditorState>().save_requested;
            let mut probe = world.resource_mut::<SkyDrag>();
            if !requested || saving || saves != probe.saves || undo != probe.undo || revision != probe.revision {
                return Err(format!("天空数值拖动未等松手或未继续响应：请求 {requested}，保存中 {saving}，回执 {saves}，历史 {undo}，当前值 {current}"));
            }
            if current == probe.held { return Ok(false); }
            probe.released = current;
            mouse(world, window, ButtonState::Released);
        }
        _ => {}
    }
    step.frame += 1;
    Ok(false)
}

fn slider_pointer(world: &mut World, (label, ratio): (&str, f32)) -> Result<Option<(Entity, bevy::math::DVec2)>, String> {
    let time = label == "起始时间";
    let label = world.query::<(Entity, &Text, &ComputedNode)>().iter(world)
        .find_map(|(entity, text, node)| (text.0 == label && !node.is_empty()).then_some(entity));
    let Some(label) = label else { return Ok(None); };
    let block = world.get::<ChildOf>(label).and_then(|row| world.get::<ChildOf>(row.parent()))
        .map(ChildOf::parent).ok_or("模拟参数标签没有对应的滑块块")?;
    let track = world.get::<Children>(block).into_iter().flat_map(|children| children.iter())
        .find(|entity| world.get::<RelativeCursorPosition>(*entity).is_some())
        .ok_or("模拟参数缺少原滑块轨道")?;
    if !ui_visible(world, track) {
        crate::standalone::validation_fixture::reveal_property_control(world, track)?;
        return Ok(None);
    }
    let (window, mut position) = pointer_context(world, track)?;
    let width = world.get::<ComputedNode>(track).ok_or("模拟滑块尚未布局")?.size().x;
    // 与正式控件相同的260/14轨道映射，通过真实按压和松开提交草稿及单条历史。
    let center = position.x;
    position.x += f64::from(((7.0 + 246.0 * ratio) / 260.0 - 0.5) * width);
    if time {
        let library = world.resource::<crate::ui::environment::EnvironmentPageState>().page == crate::ui::environment::EnvironmentPage::Library;
        let mut hits = world.get_resource_or_init::<HourClicks>();
        let target = if library { &mut hits.global } else if ratio == 0.25 { &mut hits.local_morning } else { &mut hits.local };
        *target = Some(HourClick { center, width: f64::from(width), pixel: position.x.round() });
    }
    Ok(Some((window, position)))
}

fn slider(world: &mut World, step: &mut Step, slider: (&str, f32), next: Phase) -> Result<(), String> {
    let Some((window, position)) = slider_pointer(world, slider)? else { return Ok(()); };
    let mut pending = Some((position, step.frame));
    pointer_click(world, &mut pending, window, position, MouseButton::Left);
    if let Some((_, frame)) = pending { step.frame = frame; } else { step.next(next); }
    Ok(())
}

fn drag_save(world: &mut World, probe: &mut DragSave) -> Result<bool, String> {
    let ratio = if probe.frame == 6 { 0.25 } else { 0.75 };
    let Some((window, position)) = slider_pointer(world, ("起始时间", ratio))? else { return Ok(false); };
    move_cursor(world, window, position);
    let session = world.resource::<EditorAuthoringSession>();
    if (5..=8).contains(&probe.frame)
        && (session.saving || session.successful_save_sequence != probe.save_before
            || session.revision != probe.revision_before || session.undo.len() != probe.undo_before
            || !world.resource::<crate::resources::SceneEditorState>().save_requested)
    { return Err("环境滑块尚未松手时保存请求未保留，或提前冻结了未收口的草稿".into()); }
    if probe.frame >= 2 {
        let value = scene_simulation(world).ok_or("拖动保存验收缺少场景独立参数")?;
        if !recipe_matches(&value, GLOBAL_WIND_GRADE) { return Err("拖动时间时改写了其他环境参数".into()); }
        let hits = world.resource::<HourClicks>();
        let expected = if probe.frame == 6 { hits.local_morning } else { hits.local }.map(HourClick::hour);
        if expected != Some(value.hour) {
            // 操作系统回送光标与 UI 更新可能跨帧。保持同一按压和位置，读到实际落点后再移往下一处。
            if matches!(probe.frame, 2 | 6 | 7) { return Ok(false); }
            return Err(format!("时间滑块在后续操作中丢失已核对的落点：阶段 {}，预期 {expected:?}，实际 {}", probe.frame, value.hour));
        }
    }
    match probe.frame {
        0 => {}
        1 => mouse(world, window, ButtonState::Pressed),
        2 => {
            if session.undo.len() != probe.undo_before { return Err("时间滑块尚未松手就提前生成历史".into()); }
            key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Pressed);
        }
        3 => key_state(world, window, KeyCode::KeyS, Key::Character("s".into()), ButtonState::Pressed),
        4 => {
            key_state(world, window, KeyCode::KeyS, Key::Character("s".into()), ButtonState::Released);
            key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Released);
        }
        5 | 6 | 7 => {} // 持续按住，移到六点再回十八点，证明保存等待期间仍是同一笔可编辑拖动。
        8 => mouse(world, window, ButtonState::Released),
        _ => {
            // 松手后只认原保存成功回执；等待帧数或输入注入都不能冒充落盘成功。
            if session.successful_save_sequence <= probe.save_before || session.saving { return Ok(false); }
            if session.revision != probe.revision_before.wrapping_add(1)
                || session.draft.as_ref().is_none_or(|draft| draft.environment_dirty)
                || world.resource::<GlobalEnvironmentAuthoringState>().dirty
            { return Err("拖动保存未形成单笔历史，或保存回执后仍有环境脏状态".into()); }
            return Ok(!world.resource::<ButtonInput<MouseButton>>().pressed(MouseButton::Left));
        }
    }
    probe.frame += 1;
    Ok(false)
}

fn click(world: &mut World, step: &mut Step, button: Entity, next: Phase) -> Result<(), String> {
    // 折叠组展开和自动滚动可能移动按钮，沿用公共实窗点击，等该实体实际悬停、按下再松开。
    let (window, _) = pointer_context(world, button)?;
    if crate::ui::file_manager_validation::click(world, &mut step.pending_click, window, Some(button)) {
        step.next(next);
    }
    Ok(())
}
