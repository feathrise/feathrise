//! 场景树和风区工具共享同一名称及 SDK 能力标记。
use feathrise_scene_content::ScenePlacementAssetTarget;

pub const LABEL: &str = "局部风区";
pub const AVAILABLE: bool = ScenePlacementAssetTarget::SUPPORTS_WIND_ZONES;
