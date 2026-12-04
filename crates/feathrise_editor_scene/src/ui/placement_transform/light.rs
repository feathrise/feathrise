//! 局部灯光参数直接复用场景属性的数值拖动、精确输入和整条摆放历史。

use crate::authoring::local_lights::{self, Shape};
use feathrise_scene_content::ScenePlacementRecord;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LightField { Red, Green, Blue, Intensity, Power, Range, InnerAngle, OuterAngle, Width, Height }

impl LightField {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Red => "R", Self::Green => "G", Self::Blue => "B", Self::Intensity => "光强",
            Self::Power => "光通量", Self::Width => "宽度", Self::Height => "高度",
            Self::Range => "照射范围", Self::InnerAngle => "内锥半角", Self::OuterAngle => "外锥半角",
        }
    }

    pub(super) const fn unit(self) -> &'static str {
        match self {
            Self::Intensity => "cd", Self::Power => "lm", Self::Range | Self::Width | Self::Height => "m",
            Self::InnerAngle | Self::OuterAngle => "°", _ => "",
        }
    }

    pub(super) const fn limits(self) -> (f32, f32) {
        match self {
            Self::Intensity => (0.0, f32::MAX / (4.0 * std::f32::consts::PI)),
            Self::Power => (0.0, f32::MAX),
            Self::Range | Self::Width | Self::Height => (f32::MIN_POSITIVE, f32::MAX),
            Self::InnerAngle | Self::OuterAngle => (0.0, 90.0),
            _ => (0.0, 1.0),
        }
    }

    pub(crate) fn value(self, record: &ScenePlacementRecord) -> Option<f32> {
        let light = local_lights::parameters(&record.asset_target)?;
        Some(match (self, light.shape) {
            (Self::Red, _) => light.color[0],
            (Self::Green, _) => light.color[1],
            (Self::Blue, _) => light.color[2],
            (Self::Intensity, Shape::Point | Shape::Spot(_)) | (Self::Power, Shape::Rect(_)) => light.intensity,
            (Self::Range, _) => light.range.unwrap_or(20.0),
            (Self::InnerAngle, Shape::Spot(angles)) => angles[0].to_degrees(),
            (Self::OuterAngle, Shape::Spot(angles)) => angles[1].to_degrees(),
            (Self::Width, Shape::Rect(size)) => size[0],
            (Self::Height, Shape::Rect(size)) => size[1],
            _ => return None,
        })
    }

    pub(super) fn set(self, record: &mut ScenePlacementRecord, value: f32) -> Result<bool, String> {
        let mut light = local_lights::parameters(&record.asset_target).ok_or("当前选中对象不是局部灯光")?;
        match (self, &mut light.shape) {
            (Self::Red, _) => light.color[0] = value,
            (Self::Green, _) => light.color[1] = value,
            (Self::Blue, _) => light.color[2] = value,
            (Self::Intensity, Shape::Point | Shape::Spot(_)) | (Self::Power, Shape::Rect(_)) => light.intensity = value,
            (Self::Range, _) => light.range = Some(value),
            (Self::InnerAngle, Shape::Spot(angles)) => angles[0] = value.to_radians(),
            (Self::OuterAngle, Shape::Spot(angles)) => angles[1] = value.to_radians(),
            (Self::Width, Shape::Rect(size)) => size[0] = value,
            (Self::Height, Shape::Rect(size)) => size[1] = value,
            _ => return Err("当前灯具不支持这个字段".into()),
        }
        let replacement = local_lights::target(light)?;
        let changed = record.asset_target != replacement;
        if changed { record.asset_target = replacement; }
        Ok(changed)
    }
}
