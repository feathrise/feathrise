//! 方案与场景共用标题、来源、只读提示和折叠摘要。

use bevy::prelude::*;
use feathrise_editor_ui::localization::EditorLocale;
use feathrise_scene_content::{EnvironmentSimulation, SceneEnvironmentSource, SceneSkyMode, resolve_scene_environment};
use feathrise_atmosphere::{WeatherDebugOverride, WeatherOutput, WorldClock};
use feathrise_editor_scene_model::environment::{
    GlobalEnvironmentAuthoringState,
    controls::{format_hour, simulation_from_runtime},
    panel::{Caption, EnvironmentPage, EnvironmentPageState, Group, SharedEnvironment, SourceChoice, linked_id},
};

pub(super) fn weather(sim: EnvironmentSimulation, locale: EditorLocale) -> String {
    sim.weather_mode_index.checked_sub(1).and_then(|i| feathrise_atmosphere::WeatherKind::ALL.get(i as usize))
        .map_or_else(|| locale.editor_label("自动天气").to_string(), |kind| locale.editor_label(kind.display_name()).to_string())
}

pub fn sync_inspector(
    global: Res<GlobalEnvironmentAuthoringState>, shared: Res<SharedEnvironment>,
    state: Res<EnvironmentPageState>, locale: Option<Res<EditorLocale>>,
    runtime: (Res<WorldClock>, Res<WeatherDebugOverride>, Res<feathrise_editor_core::EditorSettings>, Option<Res<WeatherOutput>>,
        Option<Res<feathrise_scene_content::ActiveDynamicScene>>),
    mut previous: Local<Option<(EnvironmentSimulation, Option<i32>, EditorLocale, bool, Option<i32>)>>,
    mut captions: Query<(&Caption, &mut Text)>,
    added: Query<(), Added<Caption>>,
) {
    if !shared.open { *previous = None; return; }
    let draft = shared.dynamic();
    let source = draft.map(|(_, env)| &env.source);
    let scene = state.page == EnvironmentPage::Scene;
    let environment = shared.value().map(|value| &value.environment).or_else(|| draft.map(|(_, env)| env));
    let library = &global.draft.library;
    let linked = linked_id(source, &global);
    let profile = if scene { linked.and_then(|id| library.profiles.get(id)) } else { global.selected_environment() };
    let mut sim = if scene { environment.and_then(|env| env.simulation) } else { profile.map(|p| p.appearance.simulation) }
        .unwrap_or_else(|| simulation_from_runtime(&runtime.0, &runtime.1, &runtime.2));
    // 文本只显示到分钟，随天气风级只显示到两位，不因时钟亚秒或风场细微变化重复排版。
    sim.hour = (sim.hour * 60.).round() / 60.;
    let wind = if scene && state.expanded(Group::Wind) && sim.wind_grade.is_none() {
        state.page.live_wind_grade(draft.map(|(id, env)| (id, &env.source)), &global, runtime.4.as_deref(), runtime.3.as_deref())
            .map(|grade| (grade * 100.).round() as i32)
    } else { None };
    let locale = locale.as_deref().copied().unwrap_or_default();
    let live_minute = draft.filter(|(id, _)| scene && runtime.4.as_deref().and_then(|a| a.scene_id.as_ref()) == Some(*id))
        .map(|_| (runtime.0.hour_for_display() * 60.).round() as i32);
    let stamp = (sim, wind, locale, draft.is_some(), live_minute);
    if previous.as_ref() == Some(&stamp) && !state.is_changed() && !global.is_changed()
        && !shared.is_changed() && added.is_empty() { return; }
    *previous = Some(stamp);
    let mode = if scene { environment.map(|env| env.sky_mode) } else { profile.map(|p| p.appearance.sky_mode) };
    let path = if scene { environment.and_then(|env| env.skybox_path.as_deref()) } else { profile.and_then(|p| p.appearance.skybox_path.as_deref()) };
    let sky = locale.editor_label(if mode == Some(SceneSkyMode::Skybox) { "天空盒" } else { "动态天空" });
    let lighting = if scene {
        shared.value().map(|r| r.celestial_lighting.clone()).or_else(|| environment.map(|env| {
            resolve_scene_environment(env, &global.draft.celestial_lighting, library).celestial_lighting
        }))
    } else { profile.map(|p| p.appearance.celestial_lighting.clone()) };
    let time = format_hour(sim.hour);
    let weather = weather(sim, locale);
    let wind_mode = locale.editor_label(if sim.wind_grade.is_some() { "自定义" } else { "随天气" });
    let grade = |value: f32| locale.format("environment.grade", &[("grade", format!("{value:.2}"))]);
    let missing = shared.value().is_some_and(|r| r.missing_profile.is_some());
    for (field, mut text) in &mut captions {
        let value = match *field {
            Caption::ActiveSource => SourceChoice::current(source, &shared).map_or_else(String::new, |choice|
                locale.format("environment.active_source", &[("source", locale.editor_label(choice.label()).to_owned())])),
            Caption::Heading if missing => locale.editor_label("方案缺失 · 场景回退").to_owned(),
            Caption::Heading => profile.map(|p| p.name.clone()).unwrap_or_else(|| locale.editor_label(match source {
                Some(SceneEnvironmentSource::Local) => "场景独立环境",
                Some(SceneEnvironmentSource::InheritDefault | SceneEnvironmentSource::Shared(_)) => "默认环境",
                _ => "场景原有环境",
            }).to_owned()),
            Caption::TimeWeather => format!("{}  ·  {weather}", live_minute.map(|m| format_hour(m as f32 / 60.)).unwrap_or_else(|| time.clone())),
            Caption::Scope => locale.editor_label(match source {
                Some(SceneEnvironmentSource::InheritDefault) if missing => "只读 · 工程默认方案缺失",
                Some(SceneEnvironmentSource::Shared(_)) if missing => "只读 · 引用的方案已缺失",
                Some(SceneEnvironmentSource::InheritDefault) => "只读 · 随工程默认方案更新",
                Some(SceneEnvironmentSource::Shared(_)) => "只读 · 跟随所引用的方案",
                Some(SceneEnvironmentSource::Local) => "可编辑 · 仅影响当前场景",
                Some(SceneEnvironmentSource::Legacy) => "日月未覆盖项沿用工程基准",
                None => "",
            }).to_owned(),
            Caption::SkyMode => sky.to_owned(),
            Caption::Asset => path.unwrap_or_else(|| locale.editor_label("未设置")).to_owned(),
            Caption::StartTime => time.clone(),
            Caption::Date => locale.format("environment.date", &[("month", sim.month.to_string()), ("day", sim.day.to_string())]),
            Caption::Pause => locale.editor_label(if sim.paused { "开启" } else { "关闭" }).to_owned(),
            Caption::Weather => weather.clone(),
            Caption::Transition => format!("{:.0}%", sim.weather_transition * 100.),
            Caption::WindMode => wind_mode.to_owned(),
            Caption::WindGrade => sim.wind_grade.or_else(|| wind.map(|w| w as f32 / 100.)).map(&grade)
                .unwrap_or_else(|| locale.editor_label("由当前天气决定").to_owned()),
            Caption::Impact if profile.is_none() => String::new(),
            Caption::Impact => locale.editor_label(if global.selected_environment_id.as_ref() == Some(&library.default_profile_id) {
                "修改将同步到继承工程默认或直接引用此方案的场景。"
            } else { "修改将同步到所有直接引用此方案的场景。" }).to_owned(),
            Caption::Count => library.profiles.len().to_string(),
            Caption::Summary(group) if state.expanded(group) => String::new(),
            Caption::Summary(Group::Sky) => sky.to_owned(),
            Caption::Summary(Group::Light) => lighting.as_ref().map(|p| format!("{:.0} / {:.1} lux",
                p.day_base_illuminance_lux, p.night_peak_illuminance_lux)).unwrap_or_default(),
            Caption::Summary(Group::Time) => format!("{time} · {weather}"),
            Caption::Summary(Group::Wind) => sim.wind_grade.map(&grade).map_or_else(|| wind_mode.to_owned(), |v| format!("{wind_mode} · {v}")),
            Caption::Summary(Group::Details) => String::new(),
        };
        if text.as_str() != value { **text = value; }
    }
}
