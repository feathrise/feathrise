//! 局部风区属性接入公共数值框和完整摆放历史。

use crate::authoring::wind_zones;
use feathrise_scene_content::{MAX_WIND_GRADE, ScenePlacementRecord};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WindZoneField { WindGrade, EdgeFade }

impl WindZoneField {
    pub(super) const fn label(self) -> &'static str {
        match self { Self::WindGrade => "风级", Self::EdgeFade => "过渡宽度" }
    }

    pub(super) const fn unit(self) -> &'static str {
        match self { Self::WindGrade => "", Self::EdgeFade => "m" }
    }

    pub(super) const fn limits(self) -> (f32, f32) {
        (0.0, match self { Self::WindGrade => MAX_WIND_GRADE, Self::EdgeFade => f32::MAX })
    }

    pub(super) fn value(self, record: &ScenePlacementRecord) -> Option<f32> {
        let (wind_grade, edge_fade) = wind_zones::parameters(&record.asset_target)?;
        Some(match self { Self::WindGrade => wind_grade, Self::EdgeFade => edge_fade })
    }

    pub(super) fn set(self, record: &mut ScenePlacementRecord, value: f32) -> Result<bool, String> {
        let (wind_grade, edge_fade) = wind_zones::parameters(&record.asset_target).ok_or("当前选中对象不是局部风区")?;
        let replacement = match self {
            Self::WindGrade => wind_zones::target(value, edge_fade),
            Self::EdgeFade => wind_zones::target(wind_grade, value),
        }?;
        let changed = replacement != record.asset_target;
        if changed { record.asset_target = replacement; }
        Ok(changed)
    }
}
