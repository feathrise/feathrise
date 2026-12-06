//! 场景独立环境和全局方案的时间、天气与背景风作者控件。

mod components;
mod authoring;
mod helpers;
mod scene;
mod systems;
mod types;

pub(crate) use components::{BackgroundWindSlot, WorldEnvironmentControlsSlot};
pub(crate) use scene::{setup_world_environment_controls, setup_world_environment_slider_layout};
pub(crate) use systems::{
    handle_world_environment_controls, sync_world_environment_controls,
};
pub(crate) use authoring::simulation_from_runtime;
pub(crate) use helpers::{format_hour, hour_ratio, wind_grade_input_spec, wind_grade_scrub};
#[cfg(feature = "validation")]
pub(crate) use helpers::{centered_cursor_x_to_ratio, hour_from_ratio};
#[cfg(any(test, feature = "validation"))]
pub(crate) use components::BackgroundWindGradeInput;
pub(crate) use types::SimulationInputState;
