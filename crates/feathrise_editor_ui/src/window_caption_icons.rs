//! 主窗口和编辑器内浮窗共用的标题栏字形，窗口命令和状态仍由各自的宿主处理。

use bevy::prelude::*;

#[derive(Clone, Copy)]
pub enum WindowCaptionIcon {
    Minimize,
    Maximize,
    Restore,
    Close,
}

impl WindowCaptionIcon {
    pub fn strokes(self) -> impl Iterator<Item = impl Bundle> {
        // 单框与叠框共用 16px 图标框，切换窗口状态时不改变按钮尺寸。
        let strokes: &[(f32, f32, f32, f32, f32)] = match self {
            Self::Minimize => &[(3., 8., 10., 1., 0.)],
            Self::Maximize => &[
                (3., 3., 10., 1., 0.), (3., 12., 10., 1., 0.),
                (3., 3., 1., 10., 0.), (12., 3., 1., 10., 0.),
            ],
            Self::Restore => &[
                (5., 2., 9., 1., 0.), (5., 10., 9., 1., 0.),
                (5., 2., 1., 9., 0.), (13., 2., 1., 9., 0.),
                (2., 5., 9., 1., 0.), (2., 13., 9., 1., 0.),
                (2., 5., 1., 9., 0.), (10., 5., 1., 9., 0.),
            ],
            Self::Close => &[
                (2., 7.5, 12., 1., std::f32::consts::FRAC_PI_4),
                (2., 7.5, 12., 1., -std::f32::consts::FRAC_PI_4),
            ],
        };
        strokes.iter().map(|&(x, y, width, height, angle)| stroke(x, y, width, height, angle))
    }
}

pub fn icon_frame() -> Node {
    Node { width: px(16), height: px(16), flex_shrink: 0., ..default() }
}

pub fn stroke(x: f32, y: f32, width: f32, height: f32, angle: f32) -> impl Bundle {
    (
        Pickable::IGNORE,
        Node { position_type: PositionType::Absolute, left: px(x), top: px(y), width: px(width), height: px(height), ..default() },
        UiTransform::from_rotation(Rot2::radians(angle)),
        BackgroundColor(crate::colors::TEXT_PRIMARY),
    )
}
