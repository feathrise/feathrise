//! 环境方案模拟参数的持久编辑、单笔拖动事务及回显。

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::ui::RelativeCursorPosition;
use feathrise_atmosphere::{WeatherDebugOverride, WeatherOutput, WorldClock};
use feathrise_editor_core::EditorSettings;
use feathrise_editor_ui::{
    ActiveNumericInput, ActiveNumericInputScrub, ButtonColors, EditorButtonClick, NumericInputChanged,
    NumericInputCommitOutcome, NumericInputCommitted, NumericInputDisabled, NumericInputSetValue,
    NumericInputValue, NumericValue, UiInteraction, dialog_button_style,
};
use feathrise_editor_ui::localization::EditorLocale;

use super::components::*;
use super::authoring::{editing_target, simulation_from_runtime};
use super::types::{SimulationInputState, SimulationTarget, WindGradeCapture};
use crate::authoring::{EditorAuthoringSession, GlobalEnvironmentAuthoringState, GlobalEnvironmentSaveTask};
use crate::ui::{environment::EnvironmentPageState, sidebars::SceneEditorSidebarState};
use super::helpers::{
    authored_weather_wind_grade, centered_cursor_x_to_ratio, format_hour, hour_from_ratio, hour_thumb_left,
    month_from_ratio, month_thumb_left, weather_mode_from_ratio, weather_mode_thumb_left,
    weather_preview_thumb_left, DEFAULT_WEATHER_WIND_GRADE, WORLD_SLIDER_TRACK_WIDTH,
};
use crate::resources::SceneEditorState;

#[derive(SystemParam)]
pub(crate) struct BackgroundWindInput<'w, 's> {
    active: Res<'w, ActiveNumericInput>,
    scrub: Res<'w, ActiveNumericInputScrub>,
    inputs: Query<'w, 's, Has<NumericInputDisabled>, With<BackgroundWindGradeInput>>,
    changed: MessageReader<'w, 's, NumericInputChanged>,
    committed: MessageReader<'w, 's, NumericInputCommitted>,
    set_value: MessageWriter<'w, NumericInputSetValue>,
}

impl BackgroundWindInput<'_, '_> {
    fn apply(
        &mut self, target: Option<&SimulationTarget>, state: &mut SimulationInputState,
        session: &mut EditorAuthoringSession, global: &mut GlobalEnvironmentAuthoringState,
        editor: &mut SceneEditorState,
    ) {
        let active = [self.active.entity, self.scrub.entity].into_iter().flatten()
            .find(|&entity| self.inputs.contains(entity));
        let changed = self.changed.read().filter(|event| self.inputs.contains(event.entity)).last();
        let committed = self.committed.read().filter(|event| self.inputs.contains(event.entity)).last();
        let origin = active.or_else(|| committed.map(|event| event.entity));
        let editable = target.and_then(|target| {
            let value = target.value(session, global)?;
            value.wind_grade.map(|_| (target, value))
        });
        if let Some(entity) = origin
            && state.wind_capture.is_none()
        {
            // 按下时冻结作者身份；同帧按下与松开的完整手势由公共终态提供根实体。
            let target = editable.filter(|_| matches!(self.inputs.get(entity), Ok(false)))
                .map(|(target, _)| (target.clone(), target.version(session, global)));
            state.wind_capture = Some(WindGradeCapture { entity, target });
        }
        let captured_entity = state.wind_capture.as_ref().map(|capture| capture.entity);
        let editable = editable.filter(|(target, _)| state.wind_capture.as_ref().is_some_and(|capture| {
            capture.target.as_ref().is_some_and(|(captured, version)| {
                captured == *target && *version == target.version(session, global)
            })
        }));
        if editable.is_none() && let Some(capture) = &mut state.wind_capture {
            capture.target = None; // 换页或撤销后重新回到原目标，也要等本次旧手势收口。
        }
        let changed = changed.filter(|event| Some(event.entity) == captured_entity);
        let committed = committed.filter(|event| Some(event.entity) == captured_entity);
        let accepted = committed.filter(|event| event.outcome == NumericInputCommitOutcome::Accepted);

        if let Some((target, mut value)) = editable {
            let grade = if let Some(event) = accepted {
                event.edited.then(|| event.value.as_f32()).flatten()
            } else if committed.is_none() && active.is_some() {
                changed.and_then(|event| event.value.as_f32())
            } else { None };
            if let Some(grade) = grade.filter(|grade| grade.is_finite()) {
                value.wind_grade = Some(authored_weather_wind_grade(grade));
                state.write(target, value, captured_entity, session, global, editor);
            }
        } else if let Some(entity) = captured_entity.filter(|&entity| self.active.entity == Some(entity)) {
            // 立即撤销旧文本焦点，松手前仍保留拖动身份供迟到事件隔离。
            let grade = target.and_then(|target| target.value(session, global)).and_then(|value| value.wind_grade)
                .unwrap_or(DEFAULT_WEATHER_WIND_GRADE);
            self.set_value.write(NumericInputSetValue { entity, value: NumericValue::F32(grade), cancel_edit: true });
        }

        let ended = committed.is_some() || active.is_none();
        if state.drag.as_ref().is_some_and(|drag| drag.wind_entity.is_some()) && (ended || editable.is_none()) {
            if let Some(drag) = state.drag.take() {
                drag.finish(accepted.is_none() || editable.is_none(), session, global, editor);
            }
        }
        if ended { state.wind_capture = None; }
    }
}

fn weather_wind_grade(weather: Option<&WeatherOutput>) -> Option<f32> {
    weather.map(|value| value.wind_grade).filter(|grade| grade.is_finite())
}

/// 输入只写明确选中的方案或独立场景，原运行时资源统一消费解析后的持久配置。
#[allow(clippy::too_many_arguments)]
pub(crate) fn handle_world_environment_controls(
    mut editor: ResMut<SceneEditorState>,
    sidebar: Res<SceneEditorSidebarState>,
    page: Res<EnvironmentPageState>,
    mut session: ResMut<EditorAuthoringSession>,
    mut global: ResMut<GlobalEnvironmentAuthoringState>,
    save: Res<GlobalEnvironmentSaveTask>,
    mouse: Res<ButtonInput<MouseButton>>,
    keyboard: Res<ButtonInput<KeyCode>>,
    runtime: (Res<WorldClock>, Res<WeatherDebugOverride>, Res<EditorSettings>, Option<Res<WeatherOutput>>),
    buttons: Query<(&EditorButtonClick, Has<WorldTimePauseToggle>),
        (Changed<EditorButtonClick>, Or<(With<WorldTimePauseToggle>, With<WeatherApplyImmediateButton>)>)>,
    wind_modes: Query<(&EditorButtonClick, &BackgroundWindMode), Changed<EditorButtonClick>>,
    tracks: Query<(&UiInteraction, &RelativeCursorPosition, Has<WorldTimeSlider>, Has<WorldMonthSlider>,
        Has<WeatherModeSlider>),
        Or<(With<WorldTimeSlider>, With<WorldMonthSlider>, With<WeatherModeSlider>, With<WeatherPreviewSlider>)>>,
    mut wind_input: BackgroundWindInput,
    mut state: ResMut<SimulationInputState>,
) {
    let target = editing_target(&editor, &sidebar, &page, &session, &global, &save);
    let cancel = keyboard.just_pressed(KeyCode::Escape);
    let identity_changed = state.drag.as_ref().is_some_and(|drag| {
        target.as_ref() != Some(&drag.target) || drag.target.version(&session, &global) != drag.version
    });
    if state.drag.as_ref().is_some_and(|drag| drag.wind_entity.is_none())
        && (cancel || identity_changed || !mouse.pressed(MouseButton::Left)) {
        let drag = state.drag.take().expect("已确认存在模拟参数拖动");
        drag.finish(cancel || identity_changed, &mut session, &mut global, &mut editor);
        state.blocked = (cancel || identity_changed) && mouse.pressed(MouseButton::Left);
    }
    if !mouse.pressed(MouseButton::Left) { state.blocked = false; }
    let target = target.filter(|_| !state.blocked && !cancel);
    let wind_target = target.as_ref().filter(|_| state.drag.as_ref().is_none_or(|drag| drag.wind_entity.is_some()));
    wind_input.apply(wind_target, &mut state, &mut session, &mut global, &mut editor);
    let Some(target) = target.filter(|_| !state.drag.as_ref().is_some_and(|drag| drag.wind_entity.is_some())) else { return };
    let before = target.value(&session, &global);
    let mut value = before.unwrap_or_else(|| simulation_from_runtime(&runtime.0, &runtime.1, &runtime.2));
    let mut discrete = false;
    for (click, pause) in &buttons {
        if !click.is_clicked() { continue; }
        if pause { value.paused = !value.paused; } else { value.weather_transition = 1.0; }
        discrete = true;
    }
    for (click, mode) in &wind_modes {
        if !click.is_clicked() { continue; }
        value.wind_grade = match mode {
            BackgroundWindMode::Weather => None,
            BackgroundWindMode::Custom => value.wind_grade.or_else(|| Some(authored_weather_wind_grade(
                weather_wind_grade(runtime.3.as_deref()).unwrap_or(DEFAULT_WEATHER_WIND_GRADE),
            ))),
        };
        discrete = true;
    }
    let mut touched = discrete;
    for (interaction, cursor, hour, month, mode) in &tracks {
        if *interaction != UiInteraction::Pressed || !mouse.pressed(MouseButton::Left) { continue; }
        let Some(position) = cursor.normalized else { continue };
        touched = true;
        let ratio = centered_cursor_x_to_ratio(position.x);
        if hour { value.hour = hour_from_ratio(ratio); }
        else if month { value.month = month_from_ratio(ratio); value.day = 15; }
        else if mode { value.weather_mode_index = weather_mode_from_ratio(ratio) as u8; }
        else { value.weather_transition = ratio; }
    }
    if touched && state.write(&target, value, None, &mut session, &mut global, &mut editor) && discrete {
        state.drag.take().expect("离散操作立即提交").finish(false, &mut session, &mut global, &mut editor);
    }
}

type WorldEnvironmentNodeFilter = Or<(
    With<WorldTimeSliderThumb>,
    With<WorldMonthSliderThumb>,
    With<WeatherModeSliderThumb>,
    With<WeatherPreviewSliderThumb>,
    With<BackgroundWindGradeInput>,
    With<BackgroundWeatherWindRow>,
)>;
type WorldEnvironmentTextFilter = Or<(
    With<WorldTimePauseLabel>,
    With<WorldTimeSliderLabel>,
    With<WorldMonthSliderLabel>,
    With<WeatherModeSliderLabel>,
    With<WeatherPreviewSliderLabel>,
    With<WeatherRegionLabel>,
    With<BackgroundWeatherWindLabel>,
)>;

/// 显示被编辑方案的持久值，浏览未引用方案也能准确回显自己的配置。
pub(crate) fn sync_world_environment_controls(
    mut commands: Commands,
    editor: Res<SceneEditorState>,
    locale: Option<Res<EditorLocale>>,
    page: Res<EnvironmentPageState>,
    shared: Option<Res<crate::ui::environment::SharedEnvironment>>,
    session: Res<EditorAuthoringSession>,
    global: Res<GlobalEnvironmentAuthoringState>,
    runtime: (Res<WorldClock>, Res<WeatherDebugOverride>, Res<EditorSettings>, Option<Res<WeatherOutput>>),
    context: (Res<SceneEditorSidebarState>, Res<GlobalEnvironmentSaveTask>, Option<Res<feathrise_scene_content::ActiveDynamicScene>>),
    (active, scrub): (Res<ActiveNumericInput>, Res<ActiveNumericInputScrub>),
    mut values: MessageWriter<NumericInputSetValue>,
    mut modes: Query<(&BackgroundWindMode, &mut ButtonColors)>,
    mut nodes: Query<
        (
            Entity,
            &mut Node,
            Has<WorldTimeSliderThumb>,
            Has<WorldMonthSliderThumb>,
            Has<WeatherModeSliderThumb>,
            Has<WeatherPreviewSliderThumb>,
            Has<BackgroundWeatherWindRow>,
            Option<&NumericInputValue>,
            Has<NumericInputDisabled>,
        ),
        WorldEnvironmentNodeFilter,
    >,
    mut texts: Query<
        (
            &mut Text,
            Has<WorldTimePauseLabel>,
            Has<WorldTimeSliderLabel>,
            Has<WorldMonthSliderLabel>,
            Has<WeatherModeSliderLabel>,
            Has<WeatherPreviewSliderLabel>,
            Has<WeatherRegionLabel>,
            Has<BackgroundWeatherWindLabel>,
        ),
        WorldEnvironmentTextFilter,
    >,
) {
    if !editor.open {
        return;
    }
    let locale = locale.as_deref().copied().unwrap_or_default();
    let configuration = match page.page {
        crate::ui::environment::EnvironmentPage::Library => global.selected_environment().map(|profile| profile.appearance.simulation),
        crate::ui::environment::EnvironmentPage::Scene => shared.as_deref().and_then(|shared| shared.value())
            .map(|value| &value.environment).or_else(|| session.draft.as_ref().map(|draft| &draft.manifest.environment))
            .and_then(|env| env.simulation),
    }.unwrap_or_else(|| simulation_from_runtime(&runtime.0, &runtime.1, &runtime.2));
    let mut clock = WorldClock::default();
    clock.set_month_midpoint(configuration.month);
    let mode_text = if configuration.weather_mode_index == 0 {
        locale.text("label.auto")
    } else {
        feathrise_atmosphere::WeatherKind::ALL.get(configuration.weather_mode_index as usize - 1)
            .map_or(locale.text("label.auto"), |kind| locale.editor_label(kind.display_name()))
    };
    let status_text = format!("{} · {:.0}%", mode_text, configuration.weather_transition * 100.0);
    let custom_grade = configuration.wind_grade;
    let wind_mode = if custom_grade.is_some() { BackgroundWindMode::Custom } else { BackgroundWindMode::Weather };
    for (&mode, mut colors) in &mut modes {
        colors.set_if_neq(dialog_button_style(mode == wind_mode).colors);
    }
    let editable = editing_target(&editor, &context.0, &page, &session, &global, &context.1).is_some();
    let weather_grade = page.page.live_wind_grade(&editor, &session, &global, context.2.as_deref(), runtime.3.as_deref());

    for (entity, mut node, time, month, mode, preview, wind_weather, input, disabled) in &mut nodes {
        if let Some(input) = input {
            let can_edit = editable && custom_grade.is_some();
            let display = if custom_grade.is_some() { Display::Flex } else { Display::None };
            if node.display != display { node.display = display; }
            if can_edit && disabled {
                commands.entity(entity).remove::<NumericInputDisabled>();
            } else if !can_edit && !disabled {
                commands.entity(entity).insert(NumericInputDisabled);
            }
            if let Some(grade) = custom_grade
                && active.entity != Some(entity) && scrub.entity != Some(entity)
                && input.0.as_f32() != Some(grade)
            {
                // 权威作者值走公共消息桥，同步数值、文本和填充。输入期间保留编辑缓冲。
                values.write(NumericInputSetValue { entity, value: NumericValue::F32(grade), cancel_edit: true });
            }
        } else if wind_weather {
            let display = if custom_grade.is_none() { Display::Flex } else { Display::None };
            if node.display != display { node.display = display; }
        }
        let left = if time {
            Some(hour_thumb_left(configuration.hour))
        } else if month {
            Some(month_thumb_left(configuration.month))
        } else if mode {
            Some(weather_mode_thumb_left(configuration.weather_mode_index as usize))
        } else if preview {
            Some(weather_preview_thumb_left(configuration.weather_transition))
        } else {
            None
        };
        if let Some(left) = left {
            let desired = percent(left / WORLD_SLIDER_TRACK_WIDTH * 100.0);
            if node.left != desired {
                node.left = desired;
            }
        }
    }
    for (mut text, pause, time, month, mode, preview, region, wind) in &mut texts {
        let desired = if pause {
            locale.text(if configuration.paused { "world.pause.on" } else { "world.pause.off" }).to_owned()
        } else if time {
            format_hour(configuration.hour)
        } else if month {
            let month = configuration.month;
            let month_name = if locale == EditorLocale::English {
                // 世界时钟的月份只用于呈现，不受操作系统地区格式影响。
                ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"]
                    .get(month.saturating_sub(1) as usize).copied().unwrap_or("—").to_owned()
            } else {
                month.to_string()
            };
            locale.format("world.calendar.date", &[
                ("month", month_name),
                ("day", configuration.day.to_string()),
                ("season", locale.editor_label(clock.season_name()).to_owned()),
            ])
        } else if mode {
            mode_text.to_owned()
        } else if preview {
            status_text.clone()
        } else if region {
            locale.format("world.weather.current", &[("weather", mode_text.to_owned())])
        } else if wind && custom_grade.is_none() {
            weather_grade.map_or_else(|| locale.editor_label("由当前天气决定").to_owned(), |grade| format!("{grade:.2}"))
        } else {
            continue;
        };
        if text.as_str() != desired {
            **text = desired;
        }
    }
}

#[cfg(test)]
#[path = "save_tests.rs"]
mod save_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use feathrise_editor_ui::NumericInputCommitSource;
    use feathrise_scene_content::{EnvironmentSimulation, SceneEnvironmentSource, WorldEnvironmentLibrary};
    use crate::ui::{environment::EnvironmentPage, sidebars::EditorRightSidebarTab};

    fn editor() -> App {
        let mut app = App::new();
        let draft = crate::authoring::test_heightfield_draft(vec![0; 121].into());
        app.insert_resource(SceneEditorState { open: true, selected_scene_id: Some(draft.scene_id.clone()), ..default() })
            .insert_resource(EditorAuthoringSession { draft: Some(draft), ..default() })
            .init_resource::<GlobalEnvironmentAuthoringState>()
            .init_resource::<GlobalEnvironmentSaveTask>()
            .init_resource::<SimulationInputState>()
            .init_resource::<SceneEditorSidebarState>()
            .init_resource::<EnvironmentPageState>()
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<WorldClock>()
            .init_resource::<WeatherDebugOverride>()
            .init_resource::<EditorSettings>()
            .init_resource::<ActiveNumericInput>()
            .init_resource::<ActiveNumericInputScrub>()
            .add_message::<NumericInputChanged>()
            .add_message::<NumericInputCommitted>()
            .add_message::<NumericInputSetValue>()
            .add_systems(Update, handle_world_environment_controls);
        app.world_mut().resource_mut::<SceneEditorSidebarState>().right = EditorRightSidebarTab::Environment;
        app.world_mut().resource_mut::<EnvironmentPageState>().page = EnvironmentPage::Library;
        let mut global = app.world_mut().resource_mut::<GlobalEnvironmentAuthoringState>();
        global.draft.library = WorldEnvironmentLibrary::default().with_legacy_default(&global.draft.celestial_lighting);
        global.maintain_environment_selection();
        app
    }

    fn profile_simulation(app: &App) -> EnvironmentSimulation {
        app.world().resource::<GlobalEnvironmentAuthoringState>().selected_environment().unwrap().appearance.simulation
    }

    #[test]
    fn environment_weather_wind_readout_requires_the_running_scene_or_its_profile() {
        let mut app = editor();
        let scene_id = app.world().resource::<SceneEditorState>().selected_scene_id.clone();
        app.insert_resource(feathrise_scene_content::ActiveDynamicScene { scene_id })
            .insert_resource(WeatherOutput { wind_grade: 6.249, ..default() })
            .add_systems(Update, sync_world_environment_controls.after(handle_world_environment_controls));
        let label = app.world_mut().spawn((Text::default(), BackgroundWeatherWindLabel)).id();
        // 旧场景使用自身配置，即使库中正选中工程默认，也不能把实时风归到该方案。
        app.update();
        assert_eq!(app.world().get::<Text>(label).unwrap().as_str(), "由当前天气决定");
        app.world_mut().resource_mut::<EditorAuthoringSession>().draft.as_mut().unwrap().manifest.environment.source =
            SceneEnvironmentSource::InheritDefault;
        app.update();
        assert_eq!(app.world().get::<Text>(label).unwrap().as_str(), "6.25");
        app.world_mut().resource_mut::<feathrise_scene_content::ActiveDynamicScene>().scene_id = None;
        app.update();
        assert_eq!(app.world().get::<Text>(label).unwrap().as_str(), "由当前天气决定");
    }

    fn begin_wind_scrub(app: &mut App) -> Entity {
        let mut global = app.world_mut().resource_mut::<GlobalEnvironmentAuthoringState>();
        let id = global.selected_environment_id.clone().unwrap();
        global.draft.library.profiles_mut().get_mut(&id).unwrap().appearance.simulation.wind_grade = Some(6.25);
        let input = app.world_mut().spawn(BackgroundWindGradeInput).id();
        app.world_mut().resource_mut::<ActiveNumericInputScrub>().entity = Some(input);
        app.update();
        input
    }

    fn change_wind(app: &mut App, input: Entity, value: f32) {
        app.world_mut().write_message(NumericInputChanged { entity: input, value: NumericValue::F32(value) });
        app.update();
    }

    fn release_wind(app: &mut App, input: Entity, value: f32) {
        app.world_mut().resource_mut::<ActiveNumericInputScrub>().entity = None;
        app.world_mut().write_message(NumericInputCommitted { entity: input, value: NumericValue::F32(value),
            outcome: NumericInputCommitOutcome::Accepted, source: NumericInputCommitSource::Scrub,
            changed: value != 6.25, edited: true });
        app.update();
    }

    #[test]
    fn background_wind_seeds_from_weather_and_distinguishes_zero_from_following_weather() {
        let mut app = editor();
        app.insert_resource(WeatherOutput { wind_grade: 6.249, ..default() });
        app.world_mut().spawn((BackgroundWindMode::Custom, EditorButtonClick::triggered()));
        app.update();
        assert_eq!(profile_simulation(&app).wind_grade, Some(6.25));

        let input = app.world_mut().spawn(BackgroundWindGradeInput).id();
        app.world_mut().write_message(NumericInputCommitted { entity: input, value: NumericValue::F32(0.0),
            outcome: NumericInputCommitOutcome::Accepted, source: NumericInputCommitSource::Text,
            changed: true, edited: true });
        app.update();
        assert_eq!(profile_simulation(&app).wind_grade, Some(0.0));

        app.world_mut().spawn((BackgroundWindMode::Weather, EditorButtonClick::triggered()));
        app.update();
        assert_eq!(profile_simulation(&app).wind_grade, None);
        assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 3);
    }

    #[test]
    fn wind_scrub_writes_the_selected_profile_and_records_one_undo_on_release() {
        let mut app = editor();
        let input = begin_wind_scrub(&mut app);
        change_wind(&mut app, input, 9.12);
        change_wind(&mut app, input, 12.34);
        assert_eq!(profile_simulation(&app).wind_grade, Some(12.34));
        assert!(app.world().resource::<SimulationInputState>().busy());
        assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
        release_wind(&mut app, input, 12.34);
        let session = app.world().resource::<EditorAuthoringSession>();
        assert_eq!(session.undo.len(), 1);
        assert!(session.undo[0].is_global_environment());
    }

    #[test]
    fn interrupted_or_unchanged_wind_scrub_restores_the_previous_value_and_dirty_state() {
        for switch_page in [false, true] {
            let mut app = editor();
            let input = begin_wind_scrub(&mut app);
            change_wind(&mut app, input, 9.12);
            let final_value = if switch_page {
                app.world_mut().resource_mut::<EnvironmentPageState>().page = EnvironmentPage::Scene;
                app.update();
                app.world_mut().resource_mut::<EnvironmentPageState>().page = EnvironmentPage::Library;
                change_wind(&mut app, input, 8.0);
                8.0
            } else {
                change_wind(&mut app, input, 6.25);
                6.25
            };
            release_wind(&mut app, input, final_value);
            assert_eq!(profile_simulation(&app).wind_grade, Some(6.25));
            assert!(!app.world().resource::<GlobalEnvironmentAuthoringState>().dirty);
            assert!(!app.world().resource::<SceneEditorState>().dirty);
            assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
        }
    }

    #[test]
    fn a_legacy_local_environment_is_untouched_until_actual_input() {
        let mut app = editor();
        app.world_mut().resource_mut::<EnvironmentPageState>().page = EnvironmentPage::Scene;
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        let environment = &mut session.draft.as_mut().unwrap().manifest.environment;
        environment.source = SceneEnvironmentSource::Local;
        environment.simulation = None;
        app.update();
        let session = app.world().resource::<EditorAuthoringSession>();
        assert!(session.undo.is_empty());
        assert!(session.draft.as_ref().unwrap().manifest.environment.simulation.is_none());
        assert!(!app.world().resource::<SceneEditorState>().dirty);
    }

    #[test]
    fn inherited_scene_rejects_hidden_inputs_and_local_copy_accepts_them() {
        let mut app = editor();
        app.world_mut().resource_mut::<EnvironmentPageState>().page = EnvironmentPage::Scene;
        app.world_mut().resource_mut::<EditorAuthoringSession>().draft.as_mut().unwrap()
            .manifest.environment.source = SceneEnvironmentSource::InheritDefault;
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
        app.world_mut().spawn((WorldTimeSlider, UiInteraction::Pressed,
            RelativeCursorPosition { cursor_over: true, normalized: Some(Vec2::new(0.25, 0.0)) }));
        app.update();
        assert!(app.world().resource::<EditorAuthoringSession>().draft.as_ref().unwrap().manifest.environment.simulation.is_none());
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        session.draft.as_mut().unwrap().manifest.environment.source = SceneEnvironmentSource::Local;
        session.draft.as_mut().unwrap().manifest.environment.simulation = Some(EnvironmentSimulation::default());
        app.update();
        assert!(app.world().resource::<EditorAuthoringSession>().draft.as_ref().unwrap().manifest.environment.simulation.unwrap().hour > 12.0);
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
        app.update();
        assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 1);
    }
}
