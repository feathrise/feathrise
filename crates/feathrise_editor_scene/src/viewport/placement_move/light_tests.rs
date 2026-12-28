//! 用普通移动工具相同的输入所有权与预览根，核对射程、锥角、取消和约束。

use super::*;
use crate::authoring::local_lights::{self, Parameters, Shape};
use crate::viewport::placement_move::{LightHandle, validation_drag_points};
use crate::viewport::modes::ViewportMode;
use bevy::ecs::system::RunSystemOnce;

fn spot(inner: f32) -> Shape { Shape::Spot([inner.to_radians(), 35f32.to_radians()]) }

fn fixture(shape: Shape) -> (App, Entity, Entity) {
    let mut lamp = record();
    lamp.asset_path.clear();
    lamp.asset_target = local_lights::target(Parameters { color: [0.2, 0.6, 1.0], intensity: 670.0, range: Some(7.0), shape }).unwrap();
    let (mut app, root, node) = app_with_record(lamp.clone());
    app.world_mut().run_system_once(move |mut commands: Commands| {
        assert!(feathrise_scene_facade::spawn_builtin_placement_visual(&mut commands, root, lamp.asset_target.clone()));
    }).unwrap();
    app.world_mut().resource_mut::<ViewportModeState>().mode = ViewportMode::Select;
    app.world_mut().resource_mut::<SceneEditorState>().placement_transform_enabled = false;
    let mut view = app.world_mut().resource_mut::<SceneEditorViewportState>();
    view.yaw = 0.7; view.pitch = 0.32; view.extent = 30.0;
    let size = view.render_size.as_vec2();
    app.world_mut().entity_mut(node).insert((ComputedNode { size, ..default() }, UiGlobalTransform::from_translation(size * 0.5)));
    (app, root, node)
}

fn pull(app: &mut App, node: Entity, handle: LightHandle, goal: f32) -> Vec2 {
    let (start, end) = validation_drag_points(app.world_mut(), handle, goal).expect("可见光界应有独立拾取位置");
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
    step(app, node, start);
    step(app, node, start.lerp(end, 0.5));
    step(app, node, end);
    end
}

fn component_value(app: &App, root: Entity, handle: LightHandle) -> f32 {
    if let Some(light) = app.world().get::<PointLight>(root) { return light.range; }
    if let Some(light) = app.world().get::<RectLight>(root) { return light.range; }
    let light = app.world().get::<SpotLight>(root).unwrap();
    match handle { LightHandle::Range => light.range, LightHandle::Outer => light.outer_angle.to_degrees(), LightHandle::Inner => light.inner_angle.to_degrees() }
}

#[test]
fn local_light_boundaries_preview_live_and_release_only_one_history_in_selection_mode() {
    let spot = spot(10.0);
    for (shape, handle, goal) in [(Shape::Point, LightHandle::Range, 9.0), (spot, LightHandle::Range, 9.0),
        (spot, LightHandle::Inner, 19.0), (spot, LightHandle::Outer, 48.0), (Shape::DEFAULT_RECT, LightHandle::Range, 9.0)] {
        if !shape.available() { continue; }
        let (mut app, root, node) = fixture(shape);
        let before = draft_record(&app).clone();
        let end = pull(&mut app, node, handle, goal);
        let session = app.world().resource::<EditorAuthoringSession>();
        assert!(session.undo.is_empty() && draft_record(&app) == &before);
        let preview = app.world().resource::<PlacementMoveState>().light_preview(&session.draft.as_ref().unwrap().scene_id, &before.id).unwrap();
        assert!((crate::ui::placement_transform::LightField::from(handle).value(preview).unwrap() - goal).abs() < 0.08, "{handle:?}: {:?}", crate::ui::placement_transform::LightField::from(handle).value(preview));
        assert!((component_value(&app, root, handle) - goal).abs() < 0.08);
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
        step(&mut app, node, end);
        assert!((component_value(&app, root, handle) - goal).abs() < 0.08, "松手不能让渲染组件回到拖动前");
        let after = draft_record(&app);
        assert!((crate::ui::placement_transform::LightField::from(handle).value(after).unwrap() - goal).abs() < 0.08);
        let mut same_pose = before.clone(); same_pose.asset_target = after.asset_target.clone();
        assert_eq!(after, &same_pose);
        assert!(matches!(app.world().resource::<EditorAuthoringSession>().undo.commands_for_test(),
            [EditorCommand::PlacementChanged { before: a, after: b, .. }] if a == &before && b == after));
    }
}

#[test]
fn local_light_boundaries_cancel_on_escape_or_selection_change_and_enforce_cone_limits() {
    if !crate::authoring::local_lights::AVAILABLE { return; }
    for escape in [true, false] {
        let (mut app, root, node) = fixture(spot(10.0));
        let before = draft_record(&app).clone();
        let end = pull(&mut app, node, LightHandle::Inner, 55.0);
        let preview = app.world().get::<SpotLight>(root).unwrap();
        assert!(preview.inner_angle < preview.outer_angle && preview.inner_angle.to_degrees() > 34.8);
        if escape { app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape); }
        else { app.world_mut().resource_mut::<EditorGltfBrowserState>().selected_placement_id = None; }
        step(&mut app, node, end);
        assert!(app.world().resource::<PlacementMoveState>().drag.is_none());
        assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
        assert_eq!(draft_record(&app), &before);
        assert!((app.world().get::<SpotLight>(root).unwrap().inner_angle.to_degrees() - 10.0).abs() < 0.001);
    }
}

#[test]
fn local_light_default_zero_inner_cone_opens_by_dragging_the_axis() {
    if !crate::authoring::local_lights::AVAILABLE { return; }
    let (mut app, root, node) = fixture(spot(0.0));
    pull(&mut app, node, LightHandle::Inner, 12.0);
    let angle = app.world().get::<SpotLight>(root).unwrap().inner_angle.to_degrees();
    assert!((angle - 12.0).abs() < 1.0, "零度内锥拖离轴线后得到 {angle}°");
}

#[test]
fn local_light_spot_cones_pick_and_drag_at_window_pixel_positions_in_move_mode() {
    if !crate::authoring::local_lights::AVAILABLE { return; }
    // 同时覆盖整数与半像素中心。不同 DPI 的同一次拖动都必须落在原角度精度内。
    for (size, scale) in [(UVec2::new(1122, 852), 1.5), (UVec2::new(1143, 833), 1.25)] {
        assert_spot_cone_drag(size, scale);
    }
}

fn assert_spot_cone_drag(size: UVec2, scale: f32) {
    let (mut app, root, node) = fixture(spot(8.0));
    let position = Vec3::new(4.875, 5.5, 0.0);
    let rotation = Quat::from_rotation_x(-45f32.to_radians());
    {
        let mut author = app.world_mut().resource_mut::<EditorAuthoringSession>();
        let lamp = &mut author.draft.as_mut().unwrap().placements.placements[0];
        lamp.translation = position.to_array();
        lamp.scale = [1.0; 3];
        crate::authoring::placement_pose::set_placement_rotation(lamp, rotation).unwrap();
        lamp.asset_target = local_lights::target(Parameters { color: [1.0, 1.0, 0.5], intensity: 850.0,
            range: Some(14.005), shape: Shape::Spot([8f32.to_radians(), 24f32.to_radians()]) }).unwrap();
    }
    let layout = ComputedNode { size: size.as_vec2(), inverse_scale_factor: 1.0 / scale, ..default() };
    let center = Vec2::new(357.0, 192.0) + layout.size() * 0.5;
    let transform = UiGlobalTransform::from_xy(center.x, center.y);
    app.world_mut().entity_mut(node).insert((layout, transform));
    app.world_mut().resource_mut::<ViewportModeState>().mode = ViewportMode::Move;
    app.world_mut().resource_mut::<SceneEditorState>().placement_transform_enabled = true;
    let mut view = app.world_mut().resource_mut::<SceneEditorViewportState>();
    view.center = position + rotation * Vec3::NEG_Z * 5.0;
    view.extent = 35.0;
    view.render_size = size;

    // 系统窗口只接收整物理像素。以 Bevy 实际还原的相对位置检查悬停、按下和拖动。
    let window_pixel = |point: Vec2| (transform * (layout.size() * point)).round();
    for (handle, goal) in [(LightHandle::Inner, 15.0), (LightHandle::Outer, 32.0)] {
        let (start, end) = validation_drag_points(app.world_mut(), handle, goal).unwrap();
        let (start, end) = (window_pixel(start), window_pixel(end));
        let start_cursor = layout.normalize_point(transform, start).unwrap();
        let end_cursor = layout.normalize_point(transform, end).unwrap();
        step(&mut app, node, start_cursor);
        assert_eq!(app.world().resource::<PlacementMoveState>().hover, Some(MoveHandle::Light(handle)), "{handle:?} 起点 {start}");
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
        step(&mut app, node, start_cursor);
        assert_eq!(app.world().resource::<PlacementMoveState>().drag.as_ref().map(|d| d.handle), Some(MoveHandle::Light(handle)));
        step(&mut app, node, end_cursor);
        let value = component_value(&app, root, handle);
        assert!((value - goal).abs() < 0.08, "{handle:?} 从 {start} 到 {end} 得到 {value}，目标 {goal}");
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
        step(&mut app, node, end_cursor);
        step(&mut app, node, end_cursor); // 公共输入门在松手后的静默帧归还上一笔手势。
    }
}
