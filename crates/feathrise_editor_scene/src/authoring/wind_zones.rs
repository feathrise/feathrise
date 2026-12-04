//! 局部风区编辑依赖的 SDK 契约，以及新建盒形风区的初始值。

use feathrise_scene_content::ScenePlacementAssetTarget;

pub(crate) const LABEL: &str = "局部风区";
pub(crate) const DEFAULT_SIZE: [f32; 3] = [10.0, 4.0, 10.0];

// 公开编辑器仍能使用原锁中的 SDK。旧版本隐藏创建入口，避免写出无法读取的新数据。
#[allow(dead_code)]
trait LegacyWindZones {
    const SUPPORTS_WIND_ZONES: bool = false;

    fn from_wind_zone(_: f32, _: f32) -> Result<Self, String> where Self: Sized {
        Err("当前 SDK 尚不支持局部风区".into())
    }

    fn wind_zone_parameters(&self) -> Option<(f32, f32)> { None }
}

impl LegacyWindZones for ScenePlacementAssetTarget {}

pub(crate) const AVAILABLE: bool = ScenePlacementAssetTarget::SUPPORTS_WIND_ZONES;

pub(crate) fn new() -> Result<ScenePlacementAssetTarget, String> {
    target(1.0, 1.0)
}

pub(crate) fn target(strength: f32, edge_fade: f32) -> Result<ScenePlacementAssetTarget, String> {
    ScenePlacementAssetTarget::from_wind_zone(strength, edge_fade)
}

pub(crate) fn parameters(target: &ScenePlacementAssetTarget) -> Option<(f32, f32)> {
    target.wind_zone_parameters()
}
