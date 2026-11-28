//! 图片交互及静态模型取景复用公共视口的回归。

use super::*;

#[test]
fn image_zoom_is_bounded_and_keeps_cursor_anchor() {
    let zoom = zoom_after_scroll(1.0, 2.0);
    assert!(zoom > 1.0);
    assert!((zoom_after_scroll(zoom, -2.0) - 1.0).abs() < 1e-6);
    assert_eq!(zoom_after_scroll(MAX_ZOOM, 1e9), MAX_ZOOM);
    assert_eq!(zoom_after_scroll(MIN_ZOOM, -1e9), MIN_ZOOM);
    assert_eq!(zoom_after_scroll(2.0, f32::NAN), 2.0);

    let pan = Vec2::new(0.2, -0.1);
    let cursor = Vec2::new(0.3, 0.2);
    let next = image_pan_after_zoom(pan, cursor, 2.0, 3.0);
    assert!(((cursor - pan) / 2.0 - (cursor - next) / 3.0).length() < 1e-6);
    let canvas = Vec2::new(300.0, 200.0);
    assert_eq!(clamp_image_pan(Vec2::splat(99.0), 1.0, canvas, canvas), Vec2::ZERO);
    assert_eq!(clamp_image_pan(Vec2::splat(99.0), 2.0, canvas, canvas), Vec2::splat(0.5));
}

#[test]
fn thumbnail_and_static_preview_use_the_same_public_camera() {
    let minimum = Vec3::new(10.0, -2.0, 20.0);
    let maximum = Vec3::new(14.0, 18.0, 26.0);
    let mut actual = Transform::default();
    let mut projection = Projection::Perspective(PerspectiveProjection::default());
    frame_thumbnail_camera(minimum, maximum, false, &mut actual, &mut projection);

    let center = minimum.midpoint(maximum);
    let half = (maximum - minimum) * 0.5;
    let mut view = AssetPreviewView::default();
    view.set_bounds(center, half);
    view.frame(center, half, UVec2::splat(1024));
    let mut expected = Transform::default();
    let mut expected_projection = Projection::Perspective(PerspectiveProjection::default());
    view.apply(1.0, &mut expected, &mut expected_projection);
    assert_eq!(actual, expected);
    assert!(actual.forward().dot((center - actual.translation).normalize()) > 0.9999);
    let Projection::Perspective(perspective) = projection else { panic!("缩略图应为透视") };
    assert!(perspective.near > 0.0 && perspective.far > perspective.near);
}
