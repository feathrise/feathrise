//! 场景与 GLB 时间轴的线框图标。图标只着色和显示，点击由原按钮接收。

use bevy::{prelude::*, ui::FocusPolicy};

const SIZE: f32 = 18.0;
const STROKE: f32 = 1.5;

#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    First,
    PreviousFrame,
    Play,
    Pause,
    NextFrame,
    Last,
    ZoomIn,
    ZoomOut,
    Close,
}

impl Icon {
    fn paths(self) -> &'static [&'static [(f32, f32)]] {
        use Icon::*;
        // 沿用确认稿的 24 格线框比例，首末帧和播放都用空心轮廓区分方向。
        match self {
            First => &[&[(4.0, 5.0), (4.0, 19.0)], &[(20.0, 5.0), (9.0, 12.0), (20.0, 19.0), (20.0, 5.0)]],
            PreviousFrame => &[&[(15.0, 6.0), (9.0, 12.0), (15.0, 18.0)]],
            Play => &[&[(6.0, 5.0), (19.0, 12.0), (6.0, 19.0), (6.0, 5.0)]],
            Pause => &[
                &[(6.0, 4.0), (10.0, 4.0), (10.0, 20.0), (6.0, 20.0), (6.0, 4.0)],
                &[(14.0, 4.0), (18.0, 4.0), (18.0, 20.0), (14.0, 20.0), (14.0, 4.0)],
            ],
            NextFrame => &[&[(9.0, 6.0), (15.0, 12.0), (9.0, 18.0)]],
            Last => &[&[(20.0, 5.0), (20.0, 19.0)], &[(4.0, 5.0), (15.0, 12.0), (4.0, 19.0), (4.0, 5.0)]],
            ZoomIn => &[&[(5.0, 12.0), (19.0, 12.0)], &[(12.0, 5.0), (12.0, 19.0)]],
            ZoomOut => &[&[(5.0, 12.0), (19.0, 12.0)]],
            Close => &[&[(6.0, 6.0), (18.0, 18.0)], &[(18.0, 6.0), (6.0, 18.0)]],
        }
    }
}

fn stroke(from: Vec2, to: Vec2, color: Color) -> impl Scene {
    let delta = to - from;
    let width = delta.length() + STROKE;
    let origin = (from + to - Vec2::new(width, STROKE)) * 0.5;
    let rotation = UiTransform::from_rotation(Rot2::radians(delta.y.atan2(delta.x)));
    // 线段以两端点中心定位。圆帽覆盖转角，界面缩放时描边始终使用同一逻辑像素宽度。
    bsn! { Pickable::IGNORE ~{FocusPolicy::Pass} ~{rotation}
        Node { position_type: PositionType::Absolute, left: px(origin.x), top: px(origin.y),
            width: px(width), height: px(STROKE), border_radius: BorderRadius::all(px(STROKE * 0.5)) }
        BackgroundColor(color) }
}

/// 图标根带 `Icon`，播放按钮可按状态切换两个子图标的 `Node.display`。
pub fn icon(icon: Icon, color: Color) -> impl Scene {
    let point = |(x, y)| Vec2::new(x, y) * (SIZE / 24.0);
    let strokes: Vec<Box<dyn Scene>> = icon.paths().iter().flat_map(|path| path.windows(2))
        .map(|points| Box::new(stroke(point(points[0]), point(points[1]), color)) as Box<dyn Scene>)
        .collect();
    bsn! { ~{icon} Pickable::IGNORE ~{FocusPolicy::Pass}
        Node { width: px(SIZE), height: px(SIZE), flex_shrink: 0.0 }
        Children [{strokes}] }
}
