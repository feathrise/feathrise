//! 局部风区编辑依赖的 SDK 契约，以及新建盒形风区的初始值。

use feathrise_scene_content::ScenePlacementAssetTarget;

pub(crate) const LABEL: &str = "局部风区";
pub(crate) const DEFAULT_SIZE: [f32; 3] = [10.0, 4.0, 10.0];
pub(crate) const DEFAULT_WIND_GRADE: f32 = 6.0;

pub(crate) const AVAILABLE: bool = ScenePlacementAssetTarget::SUPPORTS_WIND_ZONES;

pub(crate) fn new() -> Result<ScenePlacementAssetTarget, String> {
    target(DEFAULT_WIND_GRADE, 1.0)
}

pub(crate) fn target(wind_grade: f32, edge_fade: f32) -> Result<ScenePlacementAssetTarget, String> {
    ScenePlacementAssetTarget::from_wind_zone(wind_grade, edge_fade)
}

pub(crate) fn parameters(target: &ScenePlacementAssetTarget) -> Option<(f32, f32)> {
    target.wind_zone_parameters()
}
