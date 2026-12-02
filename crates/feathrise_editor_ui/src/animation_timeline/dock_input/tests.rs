//! 真实窗口消息经 Bevy 鼠标转换后进入唯一分隔条控制器。

use super::*;
use bevy::{
    app::{HierarchyPropagatePlugin, PropagateSet},
    camera::{RenderTarget, RenderTargetInfo},
    ecs::{message::MessageUpdateSystems, system::RunSystemOnce},
    input::{ButtonState, InputPlugin, InputSystems, keyboard::{Key, KeyboardInput}, mouse::MouseButtonInput},
    picking::{Pickable, input::mouse_pick_events, pointer::Location},
    ui::{CalculatedClip, UiStack, update::propagate_ui_target_cameras},
    window::{CursorMoved, WindowEvent, WindowRef},
};

struct Fixture {
    app: App,
    window: Entity,
    dock: Entity,
    splitter: Entity,
    overlay: Entity,
    camera: Entity,
}

impl Fixture {
    fn new(owner: u64) -> Self {
        let mut app = App::new();
        app.add_plugins((InputPlugin, TimelineDockInputPlugin))
            .add_plugins(HierarchyPropagatePlugin::<ComputedUiTargetCamera>::new(PostUpdate))
            .add_message::<WindowEvent>()
            .init_resource::<UiScale>()
            .configure_sets(PreUpdate, crate::UiInteractionSystems::Sync.after(InputSystems))
            .configure_sets(PostUpdate, PropagateSet::<ComputedUiTargetCamera>::default().after(propagate_ui_target_cameras))
            .add_systems(First, mouse_pick_events.after(MessageUpdateSystems))
            .add_systems(PostUpdate, propagate_ui_target_cameras);
        let window = app.world_mut().spawn((Window { focused: true, ..default() }, PrimaryWindow)).id();
        let camera = app.world_mut().spawn((Camera::default(), RenderTarget::Window(WindowRef::Entity(window)))).id();
        let dock = app.world_mut().spawn((
            Dock, Node::default(), UiTargetCamera(camera), InheritedVisibility::VISIBLE,
            ComputedNode { size: Vec2::new(500., 280.), inverse_scale_factor: 1., ..default() },
        )).id();
        let splitter = app.world_mut().spawn((
            DockSplitter, DockTarget { owner: Some(owner), revision: 1, available: 800., can_start: true },
            Node::default(), ChildOf(dock), InheritedVisibility::VISIBLE,
            ComputedNode { size: Vec2::new(100., 6.), ..default() }, UiGlobalTransform::from_xy(150., 100.),
        )).id();
        let overlay = app.world_mut().spawn((
            Node::default(), UiTargetCamera(camera), InheritedVisibility::VISIBLE, Pickable::IGNORE,
            ComputedNode { size: Vec2::new(100., 6.), ..default() }, UiGlobalTransform::from_xy(150., 100.),
        )).id();
        app.insert_resource(UiStack { partition: vec![0..2], uinodes: vec![splitter, overlay] });
        app.update(); // 用 Bevy 的相机传播建立 ComputedUiTargetCamera，不伪造悬停状态。
        assert_eq!(app.world().get::<ComputedUiTargetCamera>(splitter).unwrap().get(), Some(camera));
        assert_eq!(app.world().get::<ComputedUiTargetCamera>(overlay).unwrap().get(), Some(camera));
        Self { app, window, dock, splitter, overlay, camera }
    }

    fn cursor(&mut self, x: f32, y: f32) {
        self.app.world_mut().write_message(WindowEvent::CursorMoved(CursorMoved {
            window: self.window, position: Vec2::new(x, y), delta: None,
        }));
    }

    fn button(&mut self, button: MouseButton, state: ButtonState) {
        let event = MouseButtonInput { window: self.window, button, state };
        self.app.world_mut().write_message(event);
        self.app.world_mut().write_message(WindowEvent::MouseButtonInput(event));
    }

    fn height(&self) -> f32 { self.app.world().resource::<DockLayout>().preferred_height }
    fn owner(&self) -> Option<u64> { self.app.world().resource::<DockLayout>().owner() }
}

#[test]
fn same_batch_without_hover_uses_ordered_press_and_release_positions_for_both_hosts() {
    for owner in [1, 2] {
        let mut f = Fixture::new(owner);
        // 帧首没有三态悬停；末位置也不在分隔条上，不能用帧末位置替代按下命中。
        assert!(f.app.world().get::<crate::UiInteraction>(f.splitter).is_none());
        f.cursor(150., 100.);
        f.button(MouseButton::Left, ButtonState::Pressed);
        f.cursor(150., 70.);
        f.button(MouseButton::Left, ButtonState::Released);
        f.cursor(150., 200.);
        f.app.update();
        assert_eq!(f.height(), 310.);
        assert_eq!(f.owner(), None);
        assert!(f.app.world().resource::<TimelineDockPointer>().owned_this_frame);
        assert!(f.app.world().resource::<SceneEditorNumericScrubMouseGuard>().blocked());
        f.app.update();
        assert_eq!(f.height(), 310.);
        assert!(!f.app.world().resource::<TimelineDockPointer>().owned_this_frame);
    }
}

#[test]
fn pressing_outside_then_moving_inside_never_captures() {
    for owner in [1, 2] {
        let mut f = Fixture::new(owner);
        f.cursor(250., 100.);
        f.button(MouseButton::Left, ButtonState::Pressed);
        f.cursor(150., 100.);
        f.button(MouseButton::Left, ButtonState::Released);
        f.app.update();
        assert_eq!(f.height(), 280.);
        assert_eq!(f.owner(), None);
        assert!(!f.app.world().resource::<TimelineDockPointer>().owned_this_frame);
    }
}

#[test]
fn topmost_blocker_prevents_drag_but_ignored_decoration_does_not() {
    for (pickable, expected) in [
        (Pickable::default(), 280.), (Pickable::IGNORE, 310.),
        // 场景树展开箭头可自己悬停并让所属行接收右键；不可悬停的遮罩也可以拦住下面的控件。
        (Pickable { should_block_lower: false, is_hoverable: true }, 310.),
        (Pickable { should_block_lower: true, is_hoverable: false }, 280.),
    ] {
        let mut f = Fixture::new(1);
        f.app.world_mut().entity_mut(f.overlay).insert(pickable);
        f.cursor(150., 100.);
        f.button(MouseButton::Left, ButtonState::Pressed);
        f.cursor(150., 70.);
        f.button(MouseButton::Left, ButtonState::Released);
        f.app.update();
        assert_eq!(f.height(), expected);
        assert_eq!(f.owner(), None);
    }
}

#[test]
fn ignored_decoration_limits_the_caption_area_without_claiming_the_row() {
    let mut f = Fixture::new(1);
    let (overlay, splitter) = (f.overlay, f.splitter);
    let target = RenderTarget::Window(WindowRef::Entity(f.window)).normalize(Some(f.window)).unwrap();
    let clip = CalculatedClip::default().with_rect(Rect::new(140., 97., 160., 103.), &UiGlobalTransform::default());
    f.app.world_mut().entity_mut(overlay).insert(clip);
    f.app.world_mut().run_system_once(move |hit: crate::UiPointerHit| {
        for (x, covered) in [(150., true), (180., false)] {
            let origin = Location { target: target.clone(), position: Vec2::new(x, 100.) };
            assert_eq!(hit.covers(&origin, overlay), covered);
            assert!(!hit.contains(&origin, overlay));
            assert_eq!(hit.target_at(&origin, |_| true), Some(splitter));
        }
    }).unwrap();
}

#[test]
fn across_frames_resize_both_directions_and_release_retains_last_position() {
    for owner in [1, 2] {
        for (movement, release, expected) in [(70., 60., 320.), (130., 140., 240.)] {
            let mut f = Fixture::new(owner);
            f.cursor(150., 100.);
            f.button(MouseButton::Left, ButtonState::Pressed);
            f.app.update();
            assert_eq!(f.owner(), Some(owner));
            f.cursor(150., movement);
            f.app.update();
            assert_eq!(f.height(), 280. + 100. - movement);
            f.cursor(150., release);
            f.button(MouseButton::Left, ButtonState::Released);
            f.app.update();
            assert_eq!(f.height(), expected);
            assert_eq!(f.owner(), None);
            f.cursor(150., 200.);
            f.app.update();
            assert_eq!(f.height(), expected);
        }
    }
}

#[test]
fn click_preserves_height_with_fractional_dpi_and_rounded_layout() {
    for owner in [1, 2] {
        let mut f = Fixture::new(owner);
        f.app.world_mut().get_mut::<Window>(f.window).unwrap().resolution.set_scale_factor_override(Some(1.5));
        f.app.world_mut().get_mut::<Camera>(f.camera).unwrap().computed.target_info = Some(RenderTargetInfo {
            physical_size: UVec2::new(1600, 900), scale_factor: 1.5,
        });
        f.app.world_mut().resource_mut::<DockLayout>().preferred_height = 240.;
        {
            let mut dock = f.app.world_mut().get_mut::<ComputedNode>(f.dock).unwrap();
            // 物理像素取整后，高度为 239⅓，但单击不能改写原本的 240 偏好。
            dock.size.y = 359.;
            dock.inverse_scale_factor = 1. / 1.5;
        }
        f.cursor(150. / 1.5, 100. / 1.5);
        f.button(MouseButton::Left, ButtonState::Pressed);
        f.app.update();
        assert_eq!(f.owner(), Some(owner));
        f.button(MouseButton::Left, ButtonState::Released);
        f.app.update();
        assert_eq!(f.height(), 240.);
        assert_eq!(f.owner(), None);

        // 真正移动一个物理像素仍须调整，不能通过扩大点击死区掩盖误差。
        f.app.update();
        // 该最小夹具未安装编辑器总鼠标门更新，静默帧按同一状态机归还所有权。
        f.app.world_mut().resource_mut::<SceneEditorNumericScrubMouseGuard>().advance(false, false, false);
        f.button(MouseButton::Left, ButtonState::Pressed);
        f.app.update();
        f.cursor(150. / 1.5, 101. / 1.5);
        f.button(MouseButton::Left, ButtonState::Released);
        f.app.update();
        assert!((f.height() - 358. / 1.5).abs() < 1e-4);
    }
}

#[test]
fn window_dpi_and_ui_scale_map_physical_movement_to_logical_dock_height() {
    for owner in [1, 2] {
        for ui_scale in [1., 2.] {
            let mut f = Fixture::new(owner);
            f.app.world_mut().get_mut::<Window>(f.window).unwrap().resolution.set_scale_factor_override(Some(1.5));
            f.app.world_mut().get_mut::<Camera>(f.camera).unwrap().computed.target_info = Some(RenderTargetInfo {
                physical_size: UVec2::new(1600, 900), scale_factor: 1.5,
            });
            f.app.world_mut().resource_mut::<UiScale>().0 = ui_scale;
            let inverse = 1. / (1.5 * ui_scale);
            {
                let mut dock = f.app.world_mut().get_mut::<ComputedNode>(f.dock).unwrap();
                dock.size.y = 280. / inverse;
                dock.inverse_scale_factor = inverse;
            }
            // 命中使用窗口逻辑坐标；30 物理像素按 DPI 和 UiScale 换算为 20 或 10 逻辑像素。
            f.cursor(150. / 1.5, 100. / 1.5);
            f.button(MouseButton::Left, ButtonState::Pressed);
            f.cursor(150. / 1.5, 70. / 1.5);
            f.button(MouseButton::Left, ButtonState::Released);
            f.app.update();
            let expected = 280. + 30. * inverse;
            assert!((f.height() - expected).abs() < 1e-4, "owner={owner} ui_scale={ui_scale}");
            assert_eq!(f.owner(), None);
        }
    }
}

#[test]
fn changing_host_revision_focus_dpi_or_ui_scale_cancels_held_drag() {
    for owner in [1, 2] {
        for change in 0..6 {
            let mut f = Fixture::new(owner);
            f.cursor(150., 100.);
            f.button(MouseButton::Left, ButtonState::Pressed);
            f.app.update();
            assert_eq!(f.owner(), Some(owner));
            f.cursor(150., 70.);
            f.app.update();
            assert_eq!(f.height(), 310.);
            match change {
                0 => f.app.world_mut().get_mut::<DockTarget>(f.splitter).unwrap().revision += 1,
                1 => f.app.world_mut().get_mut::<DockTarget>(f.splitter).unwrap().owner = Some(3 - owner),
                2 => f.app.world_mut().get_mut::<Window>(f.window).unwrap().focused = false,
                3 => f.app.world_mut().get_mut::<Window>(f.window).unwrap().resolution.set_scale_factor_override(Some(2.)),
                4 => f.app.world_mut().get_mut::<ComputedNode>(f.dock).unwrap().inverse_scale_factor = 0.5,
                5 => f.app.world_mut().get_mut::<DockTarget>(f.splitter).unwrap().available = 0.,
                _ => unreachable!(),
            }
            f.app.update();
            assert_eq!(f.owner(), None, "owner={owner} change={change}");
            assert!(f.app.world().resource::<TimelineDockPointer>().owned_this_frame);
            f.cursor(150., 30.);
            f.button(MouseButton::Left, ButtonState::Released);
            f.app.update();
            assert_eq!(f.height(), 310., "owner={owner} change={change}");
            assert_eq!(f.owner(), None);
        }
    }
}

#[test]
fn escape_cancels_held_capture_and_ignores_late_release() {
    let mut f = Fixture::new(1);
    f.cursor(150., 100.);
    f.button(MouseButton::Left, ButtonState::Pressed);
    f.app.update();
    f.cursor(150., 70.);
    f.app.update();
    f.app.world_mut().write_message(KeyboardInput {
        window: f.window, key_code: KeyCode::Escape, logical_key: Key::Escape,
        state: ButtonState::Pressed, text: None, repeat: false,
    });
    f.app.update();
    assert_eq!(f.owner(), None);
    f.cursor(150., 30.);
    f.button(MouseButton::Left, ButtonState::Released);
    f.app.update();
    assert_eq!(f.height(), 310.);
}

#[test]
fn existing_mouse_guard_blocks_new_capture() {
    for owner in [1, 2] {
        let mut f = Fixture::new(owner);
        f.app.world_mut().resource_mut::<SceneEditorNumericScrubMouseGuard>().advance(true, false, false);
        f.cursor(150., 100.);
        f.button(MouseButton::Left, ButtonState::Pressed);
        f.cursor(150., 70.);
        f.button(MouseButton::Left, ButtonState::Released);
        f.app.update();
        assert_eq!(f.height(), 280.);
        assert_eq!(f.owner(), None);
    }
}
