//! 小地图端点映射、短文档和空白区直接验证插件使用的量化与栅格化。
use super::*;
use feathrise_editor_documents_model::types::SourceKey;

#[test]
fn minimap_scenes_long_document_and_minimum_thumb_to_exact_endpoints() {
    let metrics = OverviewMetrics::new(
        Vec2::new(500.0, 100_000.0),
        Vec2::new(500.0, 300.0),
        Vec2::new(96.0, 600.0),
        99_700.0,
        2.0,
    )
    .unwrap();
    assert_eq!(metrics.thumb_height, 24.0);
    assert_eq!(metrics.thumb_top + metrics.thumb_height, 600.0);
    assert_eq!(metrics.scroll_for_top(-1.0), 0.0);
    assert_eq!(metrics.scroll_for_top(600.0), 99_700.0);
    assert!((metrics.scroll_for_top(288.0) - 49_850.0).abs() < 0.01);
}

#[test]
fn minimap_short_document_does_not_stretch_or_scroll() {
    let metrics = OverviewMetrics::new(
        Vec2::new(500.0, 100.0),
        Vec2::new(500.0, 300.0),
        Vec2::new(96.0, 600.0),
        0.0,
        1.0,
    )
    .unwrap();
    assert!((metrics.height - 19.2).abs() < 0.01);
    assert_eq!(metrics.thumb_height, metrics.height);
    assert_eq!(metrics.scroll_for_top(600.0), 0.0);
}

#[test]
fn minimap_rejects_missing_and_nonfinite_layout() {
    for extent in [
        Vec2::ZERO,
        Vec2::new(f32::NAN, 100.0),
        Vec2::new(100.0, f32::INFINITY),
    ] {
        assert!(
            OverviewMetrics::new(extent, Vec2::splat(100.0), Vec2::splat(100.0), 0.0, 1.0)
                .is_none()
        );
    }
    assert!(math::mark(Vec2::splat(10.0), Vec2::ZERO, Vec2::splat(100.0)).is_none());
}

#[test]
fn minimap_empty_document_has_no_vertical_travel() {
    let metrics = OverviewMetrics::new(
        Vec2::new(0.0, 18.0),
        Vec2::new(500.0, 300.0),
        Vec2::new(96.0, 600.0),
        0.0,
        1.0,
    )
    .unwrap();
    assert_eq!(metrics.maximum, 0.0);
}

#[test]
fn minimap_raster_keeps_indentation_and_transparent_gaps() {
    let mark = math::mark(
        Vec2::new(250.0, 50.0),
        Vec2::new(100.0, 10.0),
        Vec2::new(500.0, 100.0),
    )
    .unwrap();
    assert!(mark.min[0] > 30);
    let key = MinimapKey {
        source: Entity::PLACEHOLDER,
        document: SourceKey {
            path: "test.rs".into(),
            generation: 1,
        },
        revision: 0,
        extent: Vec2::new(500.0, 100.0),
        view_width: 500.0,
        glyphs: 1,
    };
    let result = raster::rasterize(key, vec![mark], [160, 150, 140, 255]);
    assert_eq!(
        result.pixels.len(),
        (MINIMAP_WIDTH * MINIMAP_HEIGHT * 4) as usize
    );
    assert_eq!(&result.pixels[..4], &[0, 0, 0, 0]);
    let offset = (512 * MINIMAP_WIDTH as usize + 48) * 4;
    assert_eq!(&result.pixels[offset..offset + 4], &[160, 150, 140, 255]);
}
