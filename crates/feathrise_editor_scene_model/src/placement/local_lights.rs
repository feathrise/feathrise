//! 树、属性与视口共用局部灯光的光学参数和形状。

use feathrise_scene_content::ScenePlacementAssetTarget;

pub use crate::tree::lights::Shape;
pub use crate::tree::lights::{AVAILABLE, RECT_AVAILABLE};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Parameters {
    pub color: [f32; 3],
    pub intensity: f32, // 点光与聚光使用坎德拉，矩形面光使用流明。
    pub range: Option<f32>,
    pub shape: Shape,
}

#[allow(dead_code)]
trait LegacyLighting {
    fn from_local_light(
        _: [f32; 3],
        _: f32,
        _: Option<f32>,
        _: Option<[f32; 2]>,
    ) -> Result<Self, String>
    where
        Self: Sized,
    {
        Err("当前 SDK 尚不支持场景局部灯光".into())
    }
    fn local_light_parameters(&self) -> Option<([f32; 3], f32, Option<f32>, Option<[f32; 2]>)> {
        None
    }
    fn from_rect_light(_: [f32; 3], _: f32, _: f32, _: f32, _: f32) -> Result<Self, String>
    where
        Self: Sized,
    {
        Err("当前 SDK 尚不支持矩形面光源".into())
    }
    fn rect_light_parameters(&self) -> Option<([f32; 3], f32, f32, f32, f32)> {
        None
    }
}
impl LegacyLighting for ScenePlacementAssetTarget {}

pub fn parameters(target: &ScenePlacementAssetTarget) -> Option<Parameters> {
    if let Some((color, intensity, range, width, height)) = target.rect_light_parameters() {
        return Some(Parameters {
            color,
            intensity,
            range: Some(range),
            shape: Shape::Rect([width, height]),
        });
    }
    let (color, intensity, range, cone) = target.local_light_parameters()?;
    Some(Parameters {
        color,
        intensity,
        range,
        shape: cone.map_or(Shape::Point, Shape::Spot),
    })
}

pub fn target(
    Parameters {
        color,
        intensity,
        range,
        shape,
    }: Parameters,
) -> Result<ScenePlacementAssetTarget, String> {
    match shape {
        Shape::Point => ScenePlacementAssetTarget::from_local_light(color, intensity, range, None),
        Shape::Spot(cone) => {
            ScenePlacementAssetTarget::from_local_light(color, intensity, range, Some(cone))
        }
        Shape::Rect([width, height]) => ScenePlacementAssetTarget::from_rect_light(
            color,
            intensity,
            range.ok_or("矩形面光源需要照射范围")?,
            width,
            height,
        ),
    }
}

pub fn new(shape: Shape) -> Result<ScenePlacementAssetTarget, String> {
    target(Parameters {
        color: [1.0; 3],
        intensity: 1000.0,
        range: Some(12.0),
        shape,
    })
}

pub fn label(target: &ScenePlacementAssetTarget) -> Option<&'static str> {
    parameters(target).map(|light| light.shape.label())
}
