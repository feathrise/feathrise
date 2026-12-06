//! 环境方案模拟参数控件的局部 ECS 标记。

use bevy::prelude::*;

#[derive(Component, Clone, Copy, Default)]
pub(crate) struct WorldEnvironmentControlsSlot;
#[derive(Component, Clone, Default)]
pub(crate) struct BackgroundWindSlot;
#[derive(Component, Default)]
pub(crate) struct WorldTimePauseToggle;
#[derive(Component)]
pub(crate) struct WorldTimePauseLabel;
#[derive(Component, Default)]
pub(crate) struct WorldTimeSlider;
#[derive(Component, Default)]
pub(crate) struct WorldTimeSliderThumb;
#[derive(Component, Default)]
pub(crate) struct WorldTimeSliderLabel;
#[derive(Component, Default)]
pub(crate) struct WorldMonthSlider;
#[derive(Component, Default)]
pub(crate) struct WorldMonthSliderThumb;
#[derive(Component, Default)]
pub(crate) struct WorldMonthSliderLabel;
#[derive(Component, Default)]
pub(crate) struct WeatherModeSlider;
#[derive(Component, Default)]
pub(crate) struct WeatherModeSliderThumb;
#[derive(Component, Default)]
pub(crate) struct WeatherModeSliderLabel;
#[derive(Component, Default)]
pub(crate) struct WeatherPreviewSlider;
#[derive(Component, Default)]
pub(crate) struct WeatherPreviewSliderThumb;
#[derive(Component, Default)]
pub(crate) struct WeatherPreviewSliderLabel;
#[derive(Component, Default)]
pub(crate) struct WeatherRegionLabel;
#[derive(Component, Default)]
pub(crate) struct WeatherApplyImmediateButton;
#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BackgroundWindMode { Weather, Custom }
#[derive(Component)]
pub(crate) struct BackgroundWindGradeInput;
#[derive(Component)]
pub(crate) struct BackgroundWeatherWindRow;
#[derive(Component)]
pub(crate) struct BackgroundWeatherWindLabel;
