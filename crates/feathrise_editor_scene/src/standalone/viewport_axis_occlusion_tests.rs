//! XYZ 几何回归：物理缩放、斜线变换、空心圆及固定预算都通过正式轮廓提取实现。

use feathrise_editor_ui::InteractionButton;
use super::*;
use bevy::math::Affine2;
use crate::viewport::components::{ViewportCanvas, ViewportHost};

#[derive(Resource, Default)]
struct Captured(Option<Result<Vec<ViewportControlShape>, String>>);

#[derive(Resource)]
struct ProjectedCanvas(Entity);

fn capture(axes: AxisOcclusion, canvas: Res<ProjectedCanvas>, mut result: ResMut<Captured>) {
    result.0 = Some(axes.capture(canvas.0, Rect::new(0., 0., 500., 500.)));
}

fn fixture() -> (App, Entity) {
    let mut app = App::new();
    let canvas = app.world_mut().spawn(ViewportCanvas(ViewportHost::Scene)).id();
    app.insert_resource(ProjectedCanvas(canvas))
        .init_resource::<Captured>().add_systems(Update, capture);
    let root = app.world_mut().spawn((ChildOf(canvas), SceneEditorOrientationAxisRoot, Node::default(),
        InheritedVisibility::VISIBLE)).id();
    (app, root)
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
fn xyz_capture_reads_only_the_projected_canvas_and_is_stable_when_order_changes() {
    let (mut app, root) = fixture();
    // 剧情镜头和 GLB 都能挂载方向球。即使坐标重叠，其他画布也不占当前视口的轮廓。
    for host in [ViewportHost::Scene, ViewportHost::Asset] {
        let canvas = app.world_mut().spawn(ViewportCanvas(host)).id();
        let other_root = app.world_mut().spawn((ChildOf(canvas), SceneEditorOrientationAxisRoot,
            Node::default(), InheritedVisibility::VISIBLE)).id();
        app.world_mut().spawn((ChildOf(other_root), Node::default(),
            ComputedNode { size: Vec2::splat(14.), ..default() },
            UiGlobalTransform::from_xy(200., 100.), InheritedVisibility::VISIBLE, InteractionButton));
    }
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
    let first = app.world().resource::<Captured>().0.as_ref().unwrap().as_ref().unwrap().clone();
    assert_eq!(first.len(), 3);
    assert!(first.iter().all(|shape| matches!(shape, ViewportControlShape::Ellipse { inner: Some(_), .. })));
    app.world_mut().get_mut::<Children>(root).unwrap().swap(0, 2);
    app.update();
    assert_eq!(app.world().resource::<Captured>().0.as_ref().unwrap().as_ref().unwrap(), &first);
    app.world_mut().entity_mut(endpoints[0]).insert(InheritedVisibility::HIDDEN);
    app.update();
    assert_eq!(app.world().resource::<Captured>().0.as_ref().unwrap().as_ref().unwrap().len(), 2);
}

#[test]
fn xyz_capture_rejects_duplicate_roots_or_more_than_ten_fixed_nodes_without_truncating() {
    let (mut app, root) = fixture();
    for index in 0..11 {
        app.world_mut().spawn((ChildOf(root), Node::default(),
            ComputedNode { size: Vec2::new(10., 2.), ..default() },
            UiGlobalTransform::from_xy(100., 100. + index as f32), InheritedVisibility::VISIBLE,
            SceneEditorOrientationAxisLine { world_axis: Vec3::X }));
    }
    app.update();
    assert!(app.world().resource::<Captured>().0.as_ref().unwrap().is_err());

    app.world_mut().entity_mut(root).despawn();
    let canvas = app.world().resource::<ProjectedCanvas>().0;
    for _ in 0..2 {
        let root = app.world_mut().spawn((ChildOf(canvas), SceneEditorOrientationAxisRoot, Node::default(),
            InheritedVisibility::VISIBLE)).id();
        app.world_mut().spawn((ChildOf(root), Node::default(),
            ComputedNode { size: Vec2::splat(10.), ..default() },
            UiGlobalTransform::from_xy(100., 100.), InheritedVisibility::VISIBLE, InteractionButton));
    }
    app.update();
    assert!(app.world().resource::<Captured>().0.as_ref().unwrap().is_err());
}
