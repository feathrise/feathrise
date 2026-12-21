//! 环境方案模拟参数控件的局部 ECS 标记。

use bevy::prelude::*;
use feathrise_atmosphere::{WeatherDebugOverride, WorldClock};
use feathrise_editor_core::EditorSettings;
use feathrise_scene_content::EnvironmentSimulation;

#[derive(Component, Clone, Copy, Default)]
pub struct WorldEnvironmentControlsSlot;
#[derive(Component, Clone, Default)]
pub struct BackgroundWindSlot;
#[derive(Component, Default)]
pub struct WorldTimePauseToggle;
#[derive(Component)]
pub struct WorldTimePauseLabel;
#[derive(Component, Default)]
pub struct WorldTimeSlider;
#[derive(Component, Default)]
pub struct WorldTimeSliderThumb;
#[derive(Component, Default)]
pub struct WorldTimeSliderLabel;
#[derive(Component, Default)]
pub struct WorldMonthSlider;
#[derive(Component, Default)]
pub struct WorldMonthSliderThumb;
#[derive(Component, Default)]
pub struct WorldMonthSliderLabel;
#[derive(Component, Default)]
pub struct WeatherModeSlider;
#[derive(Component, Default)]
pub struct WeatherModeSliderThumb;
#[derive(Component, Default)]
pub struct WeatherModeSliderLabel;
#[derive(Component, Default)]
pub struct WeatherPreviewSlider;
#[derive(Component, Default)]
pub struct WeatherPreviewSliderThumb;
#[derive(Component, Default)]
pub struct WeatherPreviewSliderLabel;
#[derive(Component, Default)]
pub struct WeatherRegionLabel;
#[derive(Component, Default)]
pub struct WeatherApplyImmediateButton;
#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub enum BackgroundWindMode { Weather, Custom }
#[derive(Component)]
pub struct BackgroundWindGradeInput;
#[derive(Component)]
pub struct BackgroundWeatherWindRow;
#[derive(Component)]
pub struct BackgroundWeatherWindLabel;

use feathrise_editor_ui::{NumericInputScrubConfig, NumericInputSpec, NumericValue};
use feathrise_scene_content::MAX_WIND_GRADE;

pub const WORLD_SLIDER_TRACK_WIDTH: f32 = 260.0;
pub const WORLD_SLIDER_THUMB_WIDTH: f32 = 14.0;
pub const WORLD_SLIDER_TRAVEL: f32 = WORLD_SLIDER_TRACK_WIDTH - WORLD_SLIDER_THUMB_WIDTH;
pub const WEATHER_MODE_COUNT: usize = 6;
pub const DEFAULT_WEATHER_WIND_GRADE: f32 = 2.0;
const WIND_GRADE_STEP: f32 = 0.01;

pub fn normalized_ratio(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

pub fn centered_cursor_x_to_ratio(cursor_x: f32) -> f32 {
    let cursor_px = normalized_ratio(cursor_x + 0.5) * WORLD_SLIDER_TRACK_WIDTH;
    normalized_ratio((cursor_px - WORLD_SLIDER_THUMB_WIDTH * 0.5) / WORLD_SLIDER_TRAVEL)
}

pub fn hour_from_ratio(ratio: f32) -> f32 {
    (normalized_ratio(ratio) * 24.0 * 60.0).round() / 60.0
}

pub fn month_from_ratio(ratio: f32) -> u8 {
    (1.0 + normalized_ratio(ratio) * 11.0)
        .round()
        .clamp(1.0, 12.0) as u8
}

pub fn weather_mode_from_ratio(ratio: f32) -> usize {
    let last = WEATHER_MODE_COUNT - 1;
    (normalized_ratio(ratio) * last as f32).round() as usize
}

/// 时间滑块和只读时间条共用端点，24:00 对应当天最右侧。
pub fn hour_ratio(hour: f32) -> f32 {
    normalized_ratio(hour / 24.0)
}

pub fn hour_thumb_left(hour: f32) -> f32 {
    hour_ratio(hour) * WORLD_SLIDER_TRAVEL
}

pub fn month_thumb_left(month: u8) -> f32 {
    f32::from(month.clamp(1, 12) - 1) / 11.0 * WORLD_SLIDER_TRAVEL
}

pub fn weather_mode_thumb_left(index: usize) -> f32 {
    index.min(WEATHER_MODE_COUNT - 1) as f32 / (WEATHER_MODE_COUNT - 1) as f32 * WORLD_SLIDER_TRAVEL
}

pub fn weather_preview_thumb_left(preview: f32) -> f32 {
    normalized_ratio(preview) * WORLD_SLIDER_TRAVEL
}

/// 环境和风区提交相同范围、精度的作者风级。
pub fn wind_grade_input_spec() -> NumericInputSpec {
    NumericInputSpec::f32(2)
        .with_min(NumericValue::F32(0.0))
        .with_max(NumericValue::F32(MAX_WIND_GRADE))
        .with_step(NumericValue::F32(WIND_GRADE_STEP))
        .with_step_buttons(false)
        .with_live_update(false)
        .with_replace_on_first_key(true)
}

pub fn wind_grade_scrub(sensitivity: f32) -> NumericInputScrubConfig {
    NumericInputScrubConfig::linear(0.1, WIND_GRADE_STEP, 0.0, MAX_WIND_GRADE, sensitivity)
}

pub fn authored_weather_wind_grade(grade: f32) -> f32 {
    // 天气的连续值可有更多小数。切换到作者输入时落在数据允许的百分之一档位。
    (grade.clamp(0.0, MAX_WIND_GRADE) * 100.0).round() / 100.0
}

pub fn format_hour(hour: f32) -> String {
    let safe = if hour.is_finite() {
        hour.clamp(0.0, 24.0)
    } else {
        0.0
    };
    let minutes = (safe * 60.0).round() as u32;
    if minutes >= 24 * 60 {
        "24:00".to_owned()
    } else {
        format!("{:02}:{:02}", minutes / 60, minutes % 60)
    }
}

pub fn simulation_from_runtime(
    clock: &WorldClock,
    weather: &WeatherDebugOverride,
    settings: &EditorSettings,
) -> EnvironmentSimulation {
    EnvironmentSimulation {
        hour: clock.hour_for_display(), month: clock.month(), day: clock.day(),
        paused: settings.environment.world_time_paused,
        weather_mode_index: weather.mode_index() as u8,
        weather_transition: weather.preview(),
        wind_grade: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_month_and_weather_sliders_reach_all_endpoints() {
        assert_eq!(hour_from_ratio(0.0), 0.0);
        assert_eq!(hour_from_ratio(0.5), 12.0);
        assert_eq!(hour_from_ratio(1.0), 24.0);
        assert_eq!(month_from_ratio(0.0), 1);
        assert_eq!(month_from_ratio(1.0), 12);
        assert_eq!(weather_mode_from_ratio(0.0), 0);
        assert_eq!(weather_mode_from_ratio(1.0), 5);
        assert_eq!(centered_cursor_x_to_ratio(-0.5), 0.0);
        assert_eq!(centered_cursor_x_to_ratio(0.5), 1.0);
    }

    #[test]
    fn wind_grade_input_uses_shared_limits_and_preserves_hundredths() {
        let spec = wind_grade_input_spec();
        assert_eq!(spec.min, Some(NumericValue::F32(0.0)));
        assert_eq!(spec.max, Some(NumericValue::F32(20.0)));
        assert_eq!(spec.decimals, 2);
        assert_eq!(authored_weather_wind_grade(6.249), 6.25);
    }
}
