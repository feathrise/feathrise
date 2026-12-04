//! 作者灯光的 SDK 能力边界；旧公开 SDK 仍可独立编译并显示其支持的创建菜单。

use feathrise_scene_content::ScenePlacementAssetTarget;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Shape {
    Point,
    Spot([f32; 2]), // 内外半角使用弧度。
    Rect([f32; 2]), // 本地 X/Y 的发光面尺寸，单位为米。
}

impl Shape {
    pub(crate) const DEFAULT_SPOT: Self = Self::Spot([0.0, std::f32::consts::FRAC_PI_4]);
    pub(crate) const DEFAULT_RECT: Self = Self::Rect([1.0; 2]);

    pub(crate) fn available(self) -> bool {
        match self {
            Self::Rect(_) => RECT_AVAILABLE,
            Self::Point | Self::Spot(_) => AVAILABLE,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Point => "点光源",
            Self::Spot(_) => "聚光灯",
            Self::Rect(_) => "矩形面光源",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Parameters {
    pub(crate) color: [f32; 3],
    pub(crate) intensity: f32, // 点光与聚光使用坎德拉，矩形面光使用流明。
    pub(crate) range: Option<f32>,
    pub(crate) shape: Shape,
}

#[allow(dead_code)]
trait LegacyLighting {
    const SUPPORTS_LOCAL_LIGHTS: bool = false;
    const SUPPORTS_RECT_LIGHTS: bool = false;
    fn from_local_light(_: [f32; 3], _: f32, _: Option<f32>, _: Option<[f32; 2]>) -> Result<Self, String> where Self: Sized {
        Err("当前 SDK 尚不支持场景局部灯光".into())
    }
    fn local_light_parameters(&self) -> Option<([f32; 3], f32, Option<f32>, Option<[f32; 2]>)> { None }
    fn from_rect_light(_: [f32; 3], _: f32, _: f32, _: f32, _: f32) -> Result<Self, String> where Self: Sized {
        Err("当前 SDK 尚不支持矩形面光源".into())
    }
    fn rect_light_parameters(&self) -> Option<([f32; 3], f32, f32, f32, f32)> { None }
}
impl LegacyLighting for ScenePlacementAssetTarget {}

pub(crate) const AVAILABLE: bool = ScenePlacementAssetTarget::SUPPORTS_LOCAL_LIGHTS;
pub(crate) const RECT_AVAILABLE: bool = ScenePlacementAssetTarget::SUPPORTS_RECT_LIGHTS;

pub(crate) fn parameters(target: &ScenePlacementAssetTarget) -> Option<Parameters> {
    if let Some((color, intensity, range, width, height)) = target.rect_light_parameters() {
        return Some(Parameters { color, intensity, range: Some(range), shape: Shape::Rect([width, height]) });
    }
    let (color, intensity, range, cone) = target.local_light_parameters()?;
    Some(Parameters { color, intensity, range, shape: cone.map_or(Shape::Point, Shape::Spot) })
}

pub(crate) fn is_builtin_mesh(target: &ScenePlacementAssetTarget) -> bool {
    target.is_builtin() && parameters(target).is_none()
}

pub(crate) fn target(Parameters { color, intensity, range, shape }: Parameters) -> Result<ScenePlacementAssetTarget, String> {
    match shape {
        Shape::Point => ScenePlacementAssetTarget::from_local_light(color, intensity, range, None),
        Shape::Spot(cone) => ScenePlacementAssetTarget::from_local_light(color, intensity, range, Some(cone)),
        Shape::Rect([width, height]) => ScenePlacementAssetTarget::from_rect_light(
            color, intensity, range.ok_or("矩形面光源需要照射范围")?, width, height),
    }
}

pub(crate) fn new(shape: Shape) -> Result<ScenePlacementAssetTarget, String> {
    target(Parameters { color: [1.0; 3], intensity: 1000.0, range: Some(12.0), shape })
}

pub(crate) fn label(target: &ScenePlacementAssetTarget) -> Option<&'static str> {
    parameters(target).map(|light| light.shape.label())
}
