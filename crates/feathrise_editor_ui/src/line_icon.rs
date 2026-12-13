//! 统一工具栏和检查器线框图标的坐标、线宽和点击穿透。路径只在构建界面时展开一次。

use bevy::{prelude::*, ui::FocusPolicy};

const STROKE: f32 = 1.5;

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

/// 路径采用 24 × 24 坐标。图标跟随原按钮，不单独参与命中和焦点判定。
pub fn line_icon(paths: &[&[(f32, f32)]], size: f32, color: Color) -> impl Scene + use<> {
    let point = |(x, y)| Vec2::new(x, y) * (size / 24.0);
    let strokes: Vec<Box<dyn Scene>> = paths.iter().flat_map(|path| path.windows(2))
        .map(|points| Box::new(stroke(point(points[0]), point(points[1]), color)) as Box<dyn Scene>)
        .collect();
    // 只在图标内保留小数坐标。逐段取整会把相同线宽的上下箭头分别压成一像素和两像素。
    bsn! { Pickable::IGNORE ~{FocusPolicy::Pass} LayoutConfig { use_rounding: false }
        Node { width: px(size), height: px(size), flex_shrink: 0.0 }
        Children [{strokes}] }
}
