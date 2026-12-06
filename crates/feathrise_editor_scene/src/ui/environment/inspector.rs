//! 场景与全局方案共用的参数分组、属性行和环境示意。折叠与导航只属于作者界面。

use bevy::{prelude::*, text::FontSourceTemplate};
use feathrise_editor_ui::{InteractionButton, localization::EditorLocale, metrics};
use feathrise_scene_content::{EnvironmentSimulation, SceneEnvironmentSource};

use crate::ui::sidebars::{EditorRightSidebarTab, SceneEditorSidebarState};
use crate::world_environment_controls::{format_hour, hour_ratio, simulation_from_runtime};
use feathrise_atmosphere::{WeatherDebugOverride, WeatherOutput, WorldClock};
use feathrise_scene_content::{SceneSkyMode, resolve_scene_environment};

use super::library::{self, EnvironmentPage, LibraryButton, LibraryPanel, SourceChoice};
use crate::authoring::{EditorAuthoringSession, EditorSceneDraft, GlobalEnvironmentAuthoringState};
use crate::resources::SceneEditorState;
use crate::ui::{scene::FONT_PATH, theme as colors};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Group { Sky, Light, Time, Wind, Details }

impl Group {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Sky => "天空与环境光", Self::Light => "太阳与月光",
            Self::Time => "时间与天气", Self::Wind => "背景风", Self::Details => "来源与实时读数",
        }
    }
}

#[derive(Component, Clone, Copy)]
pub(crate) enum Caption {
    ActiveSource, Heading, TimeWeather, Scope, SkyMode, Asset, StartTime, Date, Pause, Weather, Transition, WindMode, WindGrade, Impact, Count, Summary(Group),
}

#[derive(Component, Clone, Copy)]
pub(crate) struct GroupArrow(pub(super) Group);

pub(super) fn font(size: f32) -> impl Scene {
    bsn! { TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
        font_size: px(size) } }
}

pub(super) fn caption(field: Caption, size: f32, color: Color) -> impl Scene {
    bsn! { ~{field} Text("") @font(size) TextColor(color) Pickable::IGNORE
        TextLayout { linebreak: bevy::text::LineBreak::AnyCharacter } }
}

pub(super) fn label(text: &'static str) -> impl Scene {
    bsn! { Text(text) @feathrise_editor_ui::localization::label_scene(text)
        @font(metrics::FONT_CONTROL) TextColor(colors::TEXT_MUTED) Pickable::IGNORE }
}

pub(super) fn group(kind: Group, content: impl Scene) -> impl Scene {
    bsn! { ~{library::column(Display::Flex)} Children [
        InteractionButton ~{LibraryButton::Fold(kind)}
        Node { width: percent(100), min_height: px(29), min_width: px(0), flex_shrink: 0.0,
            align_items: AlignItems::Center, column_gap: px(5), padding: UiRect::horizontal(px(7)), border: UiRect::top(px(1)) }
        BackgroundColor(colors::PANEL_BG) BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [@label(kind.title()) TextColor(colors::TEXT_PRIMARY)--
            ~{Caption::Summary(kind)} Text("") @font(metrics::FONT_HINT) TextColor(colors::TEXT_HINT)
            TextLayout { justify: Justify::Right, linebreak: bevy::text::LineBreak::NoWrap }
            Node { margin: UiRect::left(Val::Auto), min_width: px(0), overflow: Overflow::clip_x() } Pickable::IGNORE--
            ~{GroupArrow(kind)} ImageNode::default() Pickable::IGNORE Node { width: px(13), height: px(13), flex_shrink: 0.0 }]
        -- ~{LibraryPanel::Expanded(kind)} Node { display: Display::None, width: percent(100),
            min_width: px(0), flex_direction: FlexDirection::Column, flex_shrink: 0.0, row_gap: px(3),
            padding: UiRect::axes(px(6), px(3)) } Children [@content]
    ] }
}

pub(super) fn active_draft<'a>(editor: &SceneEditorState, session: &'a EditorAuthoringSession) -> Option<&'a EditorSceneDraft> {
    session.draft.as_ref().filter(|draft| !editor.scene_transition_in_progress
        && editor.selected_scene_id.as_ref() == Some(&draft.scene_id) && draft.manifest.is_data_driven())
}

pub(super) fn linked_id<'a>(source: Option<&'a SceneEnvironmentSource>, global: &'a GlobalEnvironmentAuthoringState) -> Option<&'a str> {
    match source {
        Some(SceneEnvironmentSource::InheritDefault) => Some(&global.draft.library.default_profile_id),
        Some(SceneEnvironmentSource::Shared(id)) => Some(id),
        _ => None,
    }
}

pub(super) fn weather(sim: EnvironmentSimulation, locale: EditorLocale) -> String {
    sim.weather_mode_index.checked_sub(1).and_then(|i| feathrise_atmosphere::WeatherKind::ALL.get(i as usize))
        .map_or_else(|| locale.editor_label("自动天气").to_string(), |kind| locale.editor_label(kind.display_name()).to_string())
}

#[derive(Component, Clone, Copy, Default)]
pub(crate) struct SceneTimeMarker;

pub(super) fn marker_width(hour: f32) -> Val {
    percent(hour_ratio(hour) * 100.)
}

/// 两种卡片共用只读时间条。透明节点的右边框标出时刻，最小宽度让午夜标记也完整可见。
pub(super) fn time_bar(marker: impl Scene, hour: f32) -> impl Scene {
    let night = Color::srgb(0.20, 0.27, 0.38);
    let twilight = Color::srgb(0.64, 0.44, 0.34);
    let day = Color::srgb(0.48, 0.68, 0.72);
    bsn! {
        Node { width: percent(100), height: px(6), min_width: px(0), flex_shrink: 0.0 }
        Pickable::IGNORE
        ~{BackgroundGradient::from(LinearGradient::new(90_f32.to_radians(),
            vec![night.into(), twilight.into(), day.into(), twilight.into(), night.into()]))}
        Children [
            @marker Node { width: marker_width(hour), min_width: px(2), height: percent(100), border: UiRect::right(px(2)) }
            BorderColor::all(Color::WHITE) Pickable::IGNORE
        ]
    }
}

pub(super) fn hero() -> impl Scene {
    let ticks = ["00:00", "12:00", "24:00"].into_iter().map(|tick| bsn! {
        Text(tick) @font(metrics::FONT_HINT) TextColor(colors::TEXT_HINT) Pickable::IGNORE
    }).collect::<Vec<_>>();
    bsn! { ~{LibraryPanel::SceneOptions}
        Node { width: percent(100), min_width: px(0), flex_shrink: 0.0,
            flex_direction: FlexDirection::Column, row_gap: px(3), padding: UiRect::axes(px(9), px(6)),
            border: UiRect::all(px(1)), border_radius: BorderRadius::all(px(3)) }
        BackgroundColor(colors::PANEL_BG_SECTION) BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [
            Text("当前生效环境") @feathrise_editor_ui::localization::label_scene("当前生效环境")
            @font(metrics::FONT_HINT) TextColor(colors::TEXT_MUTED) Pickable::IGNORE--
            @caption(Caption::Heading, 16., colors::TEXT_PRIMARY)--
            @caption(Caption::TimeWeather, metrics::FONT_CONTROL, colors::TEXT_PRIMARY)--
            @time_bar(bsn! { SceneTimeMarker }, 12.)--
            Node { width: percent(100), justify_content: JustifyContent::SpaceBetween }
            Pickable::IGNORE Children [{ticks}]
        ] }
}

pub(super) fn page_index(page: EnvironmentPage) -> usize { usize::from(page == EnvironmentPage::Library) }

pub(crate) fn sync_inspector(
    editor: Res<SceneEditorState>, sidebar: Res<SceneEditorSidebarState>, session: Res<EditorAuthoringSession>,
    global: Res<GlobalEnvironmentAuthoringState>, shared: Res<super::SharedEnvironment>,
    state: Res<library::EnvironmentPageState>, locale: Option<Res<EditorLocale>>,
    runtime: (Res<WorldClock>, Res<WeatherDebugOverride>, Res<feathrise_editor_core::EditorSettings>, Option<Res<WeatherOutput>>,
        Option<Res<feathrise_scene_content::ActiveDynamicScene>>),
    mut previous: Local<Option<(EnvironmentSimulation, Option<i32>, EditorLocale, bool)>>,
    mut markers: Query<&mut Node, With<SceneTimeMarker>>,
    mut captions: Query<(&Caption, &mut Text)>,
    added: Query<(), Added<Caption>>,
) {
    if !editor.open || sidebar.right != EditorRightSidebarTab::Environment { *previous = None; return; }
    let draft = active_draft(&editor, &session);
    let source = draft.map(|draft| &draft.manifest.environment.source);
    let scene = state.page == EnvironmentPage::Scene;
    let environment = shared.value().map(|value| &value.environment).or_else(|| draft.map(|draft| &draft.manifest.environment));
    let library = &global.draft.library;
    let linked = linked_id(source, &global);
    let profile = if scene { linked.and_then(|id| library.profiles.get(id)) } else { global.selected_environment() };
    let mut sim = if scene { environment.and_then(|env| env.simulation) } else { profile.map(|p| p.appearance.simulation) }
        .unwrap_or_else(|| simulation_from_runtime(&runtime.0, &runtime.1, &runtime.2));
    // 文本只显示到分钟，随天气风级只显示到两位，不因时钟亚秒或风场细微变化重复排版。
    sim.hour = (sim.hour * 60.).round() / 60.;
    let wind = if scene && state.expanded(Group::Wind) && sim.wind_grade.is_none() {
        state.page.live_wind_grade(&editor, &session, &global, runtime.4.as_deref(), runtime.3.as_deref())
            .map(|grade| (grade * 100.).round() as i32)
    } else { None };
    let locale = locale.as_deref().copied().unwrap_or_default();
    let stamp = (sim, wind, locale, draft.is_some());
    if previous.as_ref() == Some(&stamp) && !state.is_changed() && !global.is_changed() && !session.is_changed()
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
            Caption::TimeWeather => format!("{time}  ·  {weather}"),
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
    if scene && draft.is_some() {
        let width = marker_width(sim.hour);
        for mut marker in &mut markers {
            if marker.width != width { marker.width = width; }
        }
    }
}
