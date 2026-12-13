//! XYZ 几何回归：物理缩放、斜线变换、空心圆及固定预算都通过正式轮廓提取实现。

use feathrise_editor_ui::InteractionButton;
use super::*;
use super::super::{ViewportHostProjection, install};
use bevy::math::Affine2;
use crate::{viewport::components::{DocumentCanvas, ViewportCanvas, ViewportHost}, resources::SceneEditorState};

fn fixture() -> (App, Entity, Entity) {
    let mut app = App::new();
    app.insert_resource(SceneEditorState { open: true, ..default() });
    install(&mut app);
    let canvas = app.world_mut().spawn((DocumentCanvas, ViewportCanvas(ViewportHost::Scene),
        ComputedNode { size: Vec2::splat(500.), ..default() },
        UiGlobalTransform::from_xy(250., 250.), InheritedVisibility::VISIBLE)).id();
    let root = axis_root(app.world_mut(), canvas);
    (app, canvas, root)
}

fn axis_root(world: &mut World, canvas: Entity) -> Entity {
    world.spawn((ChildOf(canvas), SceneEditorOrientationAxisRoot, Node::default(),
        InheritedVisibility::VISIBLE)).id()
}

fn axis_center(world: &mut World, root: Entity, center: Vec2) {
    world.spawn((ChildOf(root), Node::default(),
        ComputedNode { size: Vec2::splat(10.), ..default() },
        UiGlobalTransform::from_xy(center.x, center.y), InheritedVisibility::VISIBLE, InteractionButton));
}

#[test]
fn xyz_contours_transform_the_actual_line_and_keep_negative_endpoint_hollow() {
    let computed = ComputedNode { size: Vec2::new(20., 2.), ..default() };
    let transform = UiGlobalTransform::from(Affine2::from_scale_angle_translation(
        Vec2::splat(1.5), std::f32::consts::FRAC_PI_4, Vec2::new(100., 60.)));
    let ViewportControlShape::Quad { points } = node_shape(&computed, &transform, None).unwrap() else {
        panic!("斜线必须保留四个实际角，不能退回外接矩形");
    };
    assert!((points[0].distance(points[1]) - 30.).abs() < 0.001);
    assert!((points[1].distance(points[2]) - 3.).abs() < 0.001);
    assert!((points[0].y - points[1].y).abs() > 20.);

    let mut circle = ComputedNode { size: Vec2::splat(14.), ..default() };
    circle.border.min_inset = Vec2::splat(2.);
    circle.border.max_inset = Vec2::splat(2.);
    let transform = UiGlobalTransform::from(Affine2::from_scale_angle_translation(
        Vec2::splat(1.5), 0., Vec2::new(100., 60.)));
    assert_eq!(node_shape(&circle, &transform, Some(true)).unwrap(), ViewportControlShape::Ellipse {
        outer: Rect::from_center_size(Vec2::new(100., 60.), Vec2::splat(21.)),
        inner: Some(Rect::from_center_size(Vec2::new(100., 60.), Vec2::splat(15.))),
    });
    assert!(matches!(node_shape(&circle, &transform, Some(false)).unwrap(),
        ViewportControlShape::Ellipse { inner: None, .. }));
}

#[test]
fn xyz_capture_reads_only_visible_direct_children_and_is_stable_when_order_changes() {
    let (mut app, _, root) = fixture();
    let mut endpoints = Vec::new();
    for (axis, x) in [(Vec3::X, 110.), (Vec3::Y, 140.), (Vec3::Z, 170.)] {
        let mut circle = ComputedNode { size: Vec2::splat(14.), ..default() };
        circle.border.min_inset = Vec2::splat(2.);
        circle.border.max_inset = Vec2::splat(2.);
        let child = app.world_mut().spawn((ChildOf(root), Node::default(), circle,
            UiGlobalTransform::from_xy(x, 100.), InheritedVisibility::VISIBLE,
            SceneEditorOrientationAxisEndpoint { world_axis: axis, positive: false }, InteractionButton)).id();
        endpoints.push(child);
    }
    app.update();
    let first = app.world().resource::<ViewportHostProjection>().excluded_shapes.clone();
    assert_eq!(first.len(), 3);
    assert!(first.iter().all(|shape| matches!(shape, ViewportControlShape::Ellipse { inner: Some(_), .. })));
    app.world_mut().get_mut::<Children>(root).unwrap().swap(0, 2);
    app.update();
    assert_eq!(app.world().resource::<ViewportHostProjection>().excluded_shapes, first);
    app.world_mut().entity_mut(endpoints[0]).insert(InheritedVisibility::HIDDEN);
    app.update();
    assert_eq!(app.world().resource::<ViewportHostProjection>().excluded_shapes.len(), 2);
}

#[test]
fn xyz_capture_uses_the_projected_canvas_even_when_the_glb_axis_is_visible() {
    use crate::viewport::components::{ViewportCanvas, ViewportHost};

    let (mut app, _, root) = fixture();
    let scene_center = Vec2::new(100., 100.);
    axis_center(app.world_mut(), root, scene_center);
    let glb = app.world_mut().spawn(ViewportCanvas(ViewportHost::Asset)).id();
    let glb_root = axis_root(app.world_mut(), glb);
    // 即使侧栏的轴像素与工程视口相交，也不能借用另一个画布的控件或配额。
    axis_center(app.world_mut(), glb_root, Vec2::new(150., 100.));
    app.update();
    let projection = app.world().resource::<ViewportHostProjection>();
    assert!(!projection.obscured && projection.error.is_none());
    assert_eq!(projection.excluded_shapes, vec![ViewportControlShape::Ellipse {
        outer: Rect::from_center_size(scene_center, Vec2::splat(10.)), inner: None,
    }]);

    app.world_mut().get_mut::<Node>(root).unwrap().display = Display::None;
    app.update();
    let projection = app.world().resource::<ViewportHostProjection>();
    assert!(!projection.obscured && projection.error.is_none());
    assert!(projection.excluded_shapes.is_empty());
}

#[test]
fn xyz_capture_rejects_duplicate_roots_or_more_than_ten_fixed_nodes_without_truncating() {
    let (mut app, canvas, root) = fixture();
    for index in 0..11 {
        app.world_mut().spawn((ChildOf(root), Node::default(),
            ComputedNode { size: Vec2::new(10., 2.), ..default() },
            UiGlobalTransform::from_xy(100., 100. + index as f32), InheritedVisibility::VISIBLE,
            SceneEditorOrientationAxisLine { world_axis: Vec3::X }));
    }
    app.update();
    assert!(app.world().resource::<ViewportHostProjection>().error.is_some());

    app.world_mut().entity_mut(root).despawn();
    for _ in 0..2 {
        let root = axis_root(app.world_mut(), canvas);
        axis_center(app.world_mut(), root, Vec2::new(100., 100.));
    }
    app.update();
    let projection = app.world().resource::<ViewportHostProjection>();
    assert!(projection.error.is_some() && projection.obscured);
}
