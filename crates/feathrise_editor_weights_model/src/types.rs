//! 蒙皮工具标识，按钮分派与原权重会话共用。

use bevy::prelude::Vec3;

/// 视口热力材质与右栏图例共用线性 RGB 色标，依次对应 0、25%、50%、75%、100%。
pub const HEAT_COLORS: [Vec3; 5] = [
    Vec3::new(0.025, 0.050, 0.120),
    Vec3::new(0.015, 0.29, 0.9),
    Vec3::new(0.025, 0.78, 0.33),
    Vec3::new(1.0, 0.67, 0.025),
    Vec3::new(1.0, 0.05, 0.015),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    #[default]
    Point,
    Bone,
    Set,
    Add,
    Subtract,
    Smooth,
}

impl Tool {
    pub fn paint(self) -> bool {
        matches!(self, Self::Add | Self::Subtract | Self::Smooth)
    }
}
