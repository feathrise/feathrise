//! 直接从插件取正式接口，验证无渲染世界的独立作者工具仍能运行。

use super::*;
use feathrise_editor_animation_model::gizmo::{
    handles::MoveCamera, presentation::PlacementGizmo, resources::AuthorToolFrame,
};
use feathrise_editor_core::viewport::{
    NavigationCanvas, NavigationFrame, ViewportHost, ViewportMode, ViewportView,
};

#[test]
fn releasing_over_another_canvas_keeps_motion_and_wheel_with_the_original_view() {
    let mut app = App::new();
    app.add_plugins(ViewportPlugin);
    let navigate = app.world().resource::<ViewportControls>().navigate;
    let scene = app.world_mut().spawn_empty().id();
    let asset = app.world_mut().spawn_empty().id();
    let mut mouse = ButtonInput::default();
    let mut scene_view = ViewportView::default();
    let mut asset_view = scene_view;
    let canvas = |entity, host, hovered| NavigationCanvas { entity, host, generation: 1, hovered, height: 720. };
    mouse.press(MouseButton::Right);
    let mut press = NavigationFrame {
        state: default(), mouse: &mouse, motion: Vec2::ZERO, wheel: 0., wheel_owner: None, timeline_wheel: false,
    };
    navigate(&mut press, canvas(scene, ViewportHost::Scene, true), &mut scene_view);
    let mut state = press.state;
    assert_eq!(state.drag_target(), Some((scene, MouseButton::Right)));
    mouse.clear();
    mouse.release(MouseButton::Right);
    state.captured = false;
    let mut release = NavigationFrame {
        state, mouse: &mouse, motion: Vec2::X * 10., wheel: 1., wheel_owner: Some(scene), timeline_wheel: false,
    };
    navigate(&mut release, canvas(asset, ViewportHost::Asset, true), &mut asset_view);
    let receipt = navigate(&mut release, canvas(scene, ViewportHost::Scene, false), &mut scene_view);
    assert_eq!(asset_view, ViewportView::default());
    assert_ne!(scene_view.yaw, asset_view.yaw);
    assert_ne!(scene_view.extent, asset_view.extent);
    assert!(receipt.wheel_owned && release.state.wheel_captured && release.state.owns_mouse());
    assert_eq!(release.state.drag_target(), None);
}

#[test]
fn installed_renderer_publishes_move_and_local_planes_in_one_pass() {
    let mut app = App::new();
    app.add_plugins(ViewportPlugin);
    let handles = app.world().resource::<ToolRenderer>().handles;
    let camera = MoveCamera::from_projection(&Projection::default(),
        &GlobalTransform::from(Transform::from_xyz(3., 4., 5.).looking_at(Vec3::ZERO, Vec3::Y)),
        Vec2::splat(640.), 1.).unwrap();
    let mut tools = AuthorToolFrame::default();
    let mut foreground = app.world_mut().resource_mut::<Foreground>();
    handles(&PlacementGizmo {
        camera, origin: Vec3::ZERO, basis: Mat3::IDENTITY,
        building: false, local: true, animated: false, yaw_only: false,
        active: None, guide: None, yaw: 0., before_yaw: None, anchor: None,
    }, ViewportMode::Move.into(), None, &mut tools, &mut foreground.canvas(camera.size));
    assert_eq!(tools.preview.items.len(), 1);
    assert!(tools.has_transforms() && tools.error.is_none());
    assert!(foreground.vertex_count() > 0);
}
