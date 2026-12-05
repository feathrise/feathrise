//! 两个宿主使用同一输入系统，验证滚轮、快捷键和捕获失效不会互相串线。

use super::*;

struct Fixture {
    app: App,
    window: Entity,
    roots: [Entity; 2],
    targets: [Entity; 2],
    lanes: [Entity; 2],
}

impl Fixture {
    fn new() -> Self {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<SceneEditorNumericScrubMouseGuard>()
            .init_resource::<TimelineDockPointer>()
            .add_message::<MouseWheel>()
            .add_systems(Update, input);
        let window = app.world_mut().spawn((Window { focused: true, ..default() }, PrimaryWindow)).id();
        let mut roots = Vec::new();
        let mut targets = Vec::new();
        let mut lanes = Vec::new();
        for identity in [1, 2] {
            let dock = app.world_mut().spawn(TimelineViewRoot).id();
            roots.push(dock);
            let target = TimelineViewInput { identity, available: true, can_start: true, allow_shortcuts: true,
                duration: 2.0, fps: 30, rows: 20, viewport: Viewport::new(2.0, 30), ..default() };
            targets.push(app.world_mut().spawn((target, ChildOf(dock), InheritedVisibility::VISIBLE,
                ComputedNode { size: Vec2::new(500.0, 2.0 * ROW_HEIGHT), inverse_scale_factor: 1.0, ..default() },
                RelativeCursorPosition { cursor_over: false, normalized: Some(Vec2::ZERO) })).id());
            lanes.push(app.world_mut().spawn((TimelineLane, ChildOf(dock), InheritedVisibility::VISIBLE,
                ComputedNode { size: Vec2::new(350.0, ROW_HEIGHT), inverse_scale_factor: 1.0, ..default() },
                RelativeCursorPosition { cursor_over: false, normalized: Some(Vec2::ZERO) })).id());
        }
        Self { app, window, roots: roots.try_into().unwrap(), targets: targets.try_into().unwrap(), lanes: lanes.try_into().unwrap() }
    }

    fn hover(&mut self, host: usize) {
        for index in 0..2 {
            self.app.world_mut().get_mut::<RelativeCursorPosition>(self.targets[index]).unwrap().cursor_over = index == host;
            self.app.world_mut().get_mut::<RelativeCursorPosition>(self.lanes[index]).unwrap().cursor_over = index == host;
        }
    }

    fn wheel(&mut self, y: f32) {
        self.app.world_mut().write_message(MouseWheel { window: self.window, unit: MouseScrollUnit::Line,
            x: 0.0, y, phase: bevy::input::touch::TouchPhase::Moved });
        self.app.update();
    }

    fn view(&self, host: usize) -> Viewport {
        self.app.world().get::<TimelineViewInput>(self.targets[host]).unwrap().viewport
    }
}

#[test]
fn both_hosts_share_scroll_zoom_pan_and_home_without_changing_the_other() {
    let mut fixture = Fixture::new();
    for host in 0..2 {
        fixture.hover(host);
        fixture.wheel(-1.0);
        assert_eq!(fixture.view(host).page, 3);
        fixture.app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ControlLeft);
        fixture.wheel(1.0);
        assert!(fixture.view(host).span < 2.0);
        fixture.app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::ControlLeft);
        fixture.app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ShiftLeft);
        let previous = fixture.view(host).start;
        fixture.wheel(-1.0);
        assert!(fixture.view(host).start > previous);
        fixture.app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::ShiftLeft);
        fixture.app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Home);
        fixture.app.update();
        fixture.app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::Home);
        fixture.app.world_mut().resource_mut::<ButtonInput<KeyCode>>().clear();
        assert_eq!((fixture.view(host).start, fixture.view(host).span), (0.0, 2.0));
        if host == 0 { assert_eq!(fixture.view(1).page, 0); }
    }
    assert_eq!(fixture.view(0), fixture.view(1));
}

#[test]
fn middle_capture_is_canceled_on_identity_change_without_mutating_the_other_host() {
    let mut fixture = Fixture::new();
    fixture.hover(0);
    fixture.app.world_mut().get_mut::<TimelineViewInput>(fixture.targets[0]).unwrap().viewport.start = 1.0;
    fixture.app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Middle);
    fixture.app.update();
    fixture.app.world_mut().resource_mut::<ButtonInput<MouseButton>>().clear();
    fixture.app.world_mut().get_mut::<RelativeCursorPosition>(fixture.lanes[0]).unwrap().normalized = Some(Vec2::new(-0.25, 0.0));
    fixture.app.update();
    assert!((fixture.view(0).start - 1.5).abs() < 1e-6);
    fixture.app.world_mut().get_mut::<TimelineViewInput>(fixture.targets[0]).unwrap().identity += 1;
    fixture.hover(1);
    fixture.app.update();
    let old = fixture.app.world().get::<TimelineViewInput>(fixture.targets[0]).unwrap();
    assert!(old.pan_finished && old.mouse_owned);
    assert_eq!(fixture.view(1), Viewport::new(2.0, 30));
    assert!(fixture.app.world().resource::<SceneEditorNumericScrubMouseGuard>().blocked());
}

#[test]
fn same_panel_accepts_scroll_when_reparented_between_dock_and_sidebar() {
    let mut fixture = Fixture::new();
    let dock = fixture.app.world_mut().spawn(crate::animation_timeline::Dock).id();
    let sidebar = fixture.app.world_mut().spawn(Node::default()).id();
    fixture.app.world_mut().entity_mut(fixture.roots[1]).insert(ChildOf(dock));
    fixture.hover(1);
    fixture.wheel(-1.0);
    assert_eq!(fixture.view(1).page, 3);
    fixture.app.world_mut().entity_mut(fixture.roots[1]).insert(ChildOf(sidebar));
    fixture.wheel(-1.0);
    assert_eq!(fixture.view(1).page, 6);
    assert_eq!(fixture.view(0).page, 0);
}

#[test]
fn native_scrollbar_rebinds_visible_rows_outside_the_track_and_releases_on_clip_change() {
    let mut fixture = Fixture::new();
    let entity = fixture.targets[0];
    fixture.app.update();

    let world = fixture.app.world_mut();
    let mut scroll = ScrollPosition::default();
    world.get_mut::<TimelineViewInput>(entity).unwrap().project_rows(&mut scroll, 0);
    // ScrollbarPlugin 直接写这个偏移，公共输入应在鼠标已经离开轨道时继续采用它。
    scroll.y = 4.7 * ROW_HEIGHT;
    world.entity_mut(entity).insert(scroll);
    let track = world.spawn((ChildOf(entity), Scrollbar::new(entity, bevy::ui_widgets::ControlOrientation::Vertical, 24.0))).id();
    let thumb = world.spawn((ChildOf(track), ScrollbarDragState::default())).id();
    world.get_mut::<ScrollbarDragState>(thumb).unwrap().dragging = true;
    fixture.app.update();
    let view = fixture.view(0);
    assert_eq!((view.page, view.page_size, view.start, view.span), (5, 2, 0.0, 2.0));
    assert!(!fixture.app.world().get::<TimelineViewInput>(entity).unwrap().wheel_owned);
    assert_eq!(fixture.view(1).page, 0);

    let world = fixture.app.world_mut();
    world.get_mut::<TimelineViewInput>(entity).unwrap().identity += 1;
    world.get_mut::<ScrollPosition>(entity).unwrap().y = 200.0;
    fixture.app.update();
    assert_eq!(fixture.view(0).page, 5);
    assert!(!fixture.app.world().get::<ScrollbarDragState>(thumb).unwrap().dragging);
}
