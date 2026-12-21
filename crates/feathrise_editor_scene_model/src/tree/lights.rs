//! 树中新建灯光与属性面板共用 SDK 类型及参数。
use feathrise_scene_content::ScenePlacementAssetTarget;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    Point,
    Spot([f32; 2]), // 内外半角使用弧度。
    Rect([f32; 2]), // 本地 X/Y 的发光面尺寸，单位为米。
}

impl Shape {
    pub const DEFAULT_SPOT: Self = Self::Spot([0.0, std::f32::consts::FRAC_PI_4]);
    pub const DEFAULT_RECT: Self = Self::Rect([1.0; 2]);

    pub fn available(self) -> bool {
        match self {
            Self::Rect(_) => RECT_AVAILABLE,
            Self::Point | Self::Spot(_) => AVAILABLE,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Point => "点光源",
            Self::Spot(_) => "聚光灯",
            Self::Rect(_) => "矩形面光源",
        }
    }
}

pub const AVAILABLE: bool = ScenePlacementAssetTarget::SUPPORTS_LOCAL_LIGHTS;
pub const RECT_AVAILABLE: bool = ScenePlacementAssetTarget::SUPPORTS_RECT_LIGHTS;
