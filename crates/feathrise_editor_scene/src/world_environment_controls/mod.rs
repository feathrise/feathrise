//! 场景独立环境和全局方案的时间、天气与背景风作者控件。

use feathrise_editor_scene_model::environment::controls;
mod authoring;
mod systems;
mod types;

pub(crate) use controls::{BackgroundWindSlot, WorldEnvironmentControlsSlot};
#[cfg(test)]
pub(crate) use feathrise_editor_environment::{setup_world_environment_controls, setup_world_environment_slider_layout};
pub(crate) use systems::{
    handle_world_environment_controls, sync_world_environment_controls,
};
pub(crate) use controls::{simulation_from_runtime, wind_grade_input_spec, wind_grade_scrub};
#[cfg(feature = "validation")]
pub(crate) use controls::{centered_cursor_x_to_ratio, hour_from_ratio};
#[cfg(any(test, feature = "validation"))]
pub(crate) use controls::BackgroundWindGradeInput;
pub(crate) use types::SimulationInputState;
