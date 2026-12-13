//! 同时创建场景和 GLB 面板，用原始指针消息验证同帧顺序、跨轨框选及切换片段撤销捕获。

use super::*;
use crate::animation_timeline::panel::{PanelKeys, PanelRow};
use bevy::{
    app::{HierarchyPropagatePlugin, PropagateSet}, camera::RenderTarget,
    ui::{UiStack, update::propagate_ui_target_cameras}, window::WindowRef,
};
use feathrise_editor_core::animation_timeline::Viewport;
use std::sync::Arc;

struct Keys(&'static [f32], Option<usize>);
impl PanelKeys for Keys {
    fn len(&self) -> usize { self.0.len() }
    fn time(&self, i: usize) -> f32 { self.0[i] }
    fn selected(&self, index: usize) -> bool { self.1 == Some(index) }
}

struct Fixture {
    app: App,
    window: Entity,
    roots: [Entity; 2],
    hosts: [Host; 2],
}

const HOSTS: [Host; 2] = [Host::Animation, Host::Cinematic];
const RULER_Y: f32 = ROW_HEIGHT * 0.5;
const GROUP_LOWER_Y: f32 = ROW_HEIGHT * 1.8;
const FIRST_TRACK_Y: f32 = ROW_HEIGHT * 2.5;
const SECOND_TRACK_START_Y: f32 = ROW_HEIGHT * 3.0 + 1.0;
const SECOND_TRACK_Y: f32 = ROW_HEIGHT * 3.5;

impl Fixture {
    fn new() -> Self { Self::for_hosts(HOSTS) }

    // 验证动画面板和演出面板以不同顺序挂载时都只响应各自的输入。
    fn animation_at(index: usize) -> Self {
        let mut hosts = HOSTS;
        hosts.swap(index, 0);
        Self::for_hosts(hosts)
    }

    fn for_hosts(hosts: [Host; 2]) -> Self {
        let mut app = App::new();
        app.add_plugins(HierarchyPropagatePlugin::<ComputedUiTargetCamera>::new(PostUpdate))
            .add_message::<PointerInput>().add_message::<PanelInput>()
            .init_resource::<UiScale>().init_resource::<ButtonInput<KeyCode>>().init_resource::<TimelineDockPointer>()
            .init_resource::<SceneEditorNumericScrubMouseGuard>()
            .configure_sets(PostUpdate, PropagateSet::<ComputedUiTargetCamera>::default().after(propagate_ui_target_cameras))
            .add_systems(PostUpdate, propagate_ui_target_cameras).add_systems(Update, interact);
        let window = app.world_mut().spawn((Window { focused: true, ..default() }, PrimaryWindow)).id();
        let camera = app.world_mut().spawn((Camera::default(), RenderTarget::Window(WindowRef::Entity(window)))).id();
        let mut stack = Vec::new();
        let roots = std::array::from_fn(|index| {
            let host = hosts[index];
            let identity = Some(index as u64 + 1);
            let rows = [(RowId::Group(0), None), (RowId::Track(0), Some(&[0.5, 1.0][..])),
                (RowId::Track(1), Some(&[0.75][..]))].map(|(id, keys)| PanelRow {
                id, label: String::new(), nested: false, expanded: matches!(id, RowId::Group(_)).then_some(true),
                selected: false, selectable: true, keys: keys.map(|times| Arc::new(Keys(times, None)) as Arc<dyn PanelKeys>),
            });
            let bindings = [None, Some(rows[0].id), Some(rows[1].id), Some(rows[2].id)];
            let state = PanelState { identity, viewport: Viewport::new(2.0, 30), duration: 2.0,
                row_count: rows.len(), rows: rows.into(), can_start: true, editable: true, allow_shortcuts: true,
                controls: vec![(Action::InsertKey, true), (Action::DeleteKeys, true)], ..default() };
            let root = app.world_mut().spawn((host, state, DragPreview::default(), Node::default(),
                InheritedVisibility::VISIBLE, UiTargetCamera(camera))).id();
            for (line, row) in bindings.into_iter().enumerate() {
                let lane = app.world_mut().spawn((host, Lane(line.checked_sub(1)), Target { identity, row },
                    Node::default(), ChildOf(root), InheritedVisibility::VISIBLE,
                    ComputedNode { size: Vec2::new(200.0, ROW_HEIGHT), inverse_scale_factor: 1.0, ..default() },
                    UiGlobalTransform::from_xy(100.0 + index as f32 * 300.0, RULER_Y + line as f32 * ROW_HEIGHT))).id();
                stack.push(lane);
            }
            root
        });
        app.insert_resource(UiStack { partition: vec![0..stack.len()], uinodes: stack });
        app.update(); // 由 Bevy 传播真实的目标相机。
        Self { app, window, roots, hosts }
    }

    fn event(&mut self, index: usize, x: f32, y: f32, action: PointerAction) {
        let target = RenderTarget::Window(WindowRef::Entity(self.window)).normalize(Some(self.window)).unwrap();
        self.app.world_mut().write_message(PointerInput::new(PointerId::Mouse,
            Location { target, position: Vec2::new(x + index as f32 * 300.0, y) }, action));
    }

    fn press(&mut self, index: usize, x: f32, y: f32) { self.event(index, x, y, PointerAction::Press(PointerButton::Primary)); }
    fn release(&mut self, index: usize, x: f32, y: f32) { self.event(index, x, y, PointerAction::Release(PointerButton::Primary)); }
    fn movement(&mut self, index: usize, x: f32, y: f32) { self.event(index, x, y, PointerAction::Move { delta: Vec2::ZERO }); }

    fn update(&mut self, index: usize) -> Vec<Command> {
        self.app.world_mut().resource_mut::<TimelineDockPointer>().owned_this_frame = false;
        self.app.update();
        self.app.world_mut().resource_mut::<Messages<PanelInput>>().drain().map(|msg| {
            assert_eq!((msg.host, msg.identity), (self.hosts[index], index as u64 + 1));
            msg.command
        }).collect()
    }
}

#[test]
fn cinematic_keeps_fractional_seconds_and_cancels_uncommitted_preview() {
    let mut f = Fixture::for_hosts([Host::Cinematic, Host::Animation]);
    f.press(0, 50.0, 72.0);
    f.movement(0, 75.5, 72.0);
    let events = f.update(0);
    assert!(matches!(events.as_slice(), [
        Command::PickKey { index: 0, .. }, Command::PreviewMove(Some(delta))
    ] if (*delta - 0.255).abs() < 0.0001));

    f.app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape);
    f.release(0, 90.0, 72.0);
    assert_eq!(f.update(0), [Command::PreviewMove(None)]);
    assert!(!f.app.world().get::<DragPreview>(f.roots[0]).unwrap().holding);

    let mut f = Fixture::for_hosts([Host::Cinematic, Host::Animation]);
    f.press(0, 23.5, 72.0);
    f.release(0, 23.5, 72.0);
    assert!(matches!(f.update(0).as_slice(), [Command::Seek(start), Command::Seek(end)]
        if (*start - 0.235).abs() < 0.0001 && start == end));
}

#[test]
fn press_picks_the_key_and_only_release_commits_the_delta() {
    for host in 0..2 {
        let mut f = Fixture::animation_at(host);
        f.press(host, 50., FIRST_TRACK_Y);
        f.movement(host, 84., FIRST_TRACK_Y);
        f.release(host, 100., FIRST_TRACK_Y);
        f.movement(host, 160., FIRST_TRACK_Y);
        assert_eq!(f.update(host), [Command::PickKey { row: RowId::Track(0), index: 0, time: 0.5, additive: false },
            Command::MoveKeys(0.5)]);
        assert!(f.app.world().resource::<TimelineDockPointer>().owned_this_frame);
        assert!(!f.app.world().get::<DragPreview>(f.roots[host]).unwrap().holding);
    }
}

#[test]
fn control_box_spans_the_actual_rows_and_keeps_the_selection_additive() {
    for host in 0..2 {
        let mut f = Fixture::animation_at(host);
        f.app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ControlLeft);
        f.press(host, 175., GROUP_LOWER_Y);
        f.movement(host, 25., SECOND_TRACK_START_Y);
        assert!(f.update(host).is_empty());
        let preview = f.app.world().get::<DragPreview>(f.roots[host]).unwrap();
        assert!(preview.holding);
        assert_eq!(preview.area, Some((0, 2, 0.25, 1.75)));
        f.release(host, 25., SECOND_TRACK_START_Y);
        assert_eq!(f.update(host), [Command::SelectRange {
            rows: vec![RowId::Track(0), RowId::Track(1)], start: 0.25, end: 1.75, additive: true }]);
    }
}

#[test]
fn holding_the_mouse_across_frames_retains_the_box_until_release() {
    let mut f = Fixture::new();
    f.app.init_resource::<ButtonInput<MouseButton>>();
    f.app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
    f.press(0, 25.0, FIRST_TRACK_Y);
    assert!(f.update(0).is_empty());
    f.movement(0, 90.0, SECOND_TRACK_Y);
    assert!(f.update(0).is_empty());
    assert!(f.app.world().get::<DragPreview>(f.roots[0]).unwrap().holding);
    f.app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
    f.release(0, 90.0, SECOND_TRACK_Y);
    let result = f.update(0);
    assert!(matches!(result.as_slice(), [Command::SelectRange { rows, .. }]
        if rows == &[RowId::Track(0), RowId::Track(1)]));
}

#[test]
fn source_rebinding_or_busy_state_discards_drag_and_late_release_over_the_other_host() {
    for host in 0..2 {
        for rebind in [true, false] {
            let mut f = Fixture::animation_at(host);
            f.press(host, 50., FIRST_TRACK_Y);
            assert!(matches!(f.update(host).as_slice(), [Command::PickKey { .. }]));
            f.movement(host, 100., FIRST_TRACK_Y);
            assert!(f.update(host).is_empty());
            assert_eq!(f.app.world().get::<DragPreview>(f.roots[host]).unwrap().delta, 0.5);
            let mut panel = f.app.world_mut().get_mut::<PanelState>(f.roots[host]).unwrap();
            if rebind { panel.identity = Some(42); } else { panel.can_start = false; }
            f.release(1 - host, 130., FIRST_TRACK_Y);
            assert!(f.update(host).is_empty());
            assert!(f.app.world().resource::<TimelineDockPointer>().owned_this_frame);
            assert!(!f.app.world().get::<DragPreview>(f.roots[host]).unwrap().holding);
        }
    }
}

#[test]
fn locked_keys_cannot_start_a_move_or_join_a_cross_track_selection() {
    let mut f = Fixture::new();
    f.app.world_mut().get_mut::<PanelState>(f.roots[0]).unwrap().rows[1].selectable = false;
    f.press(0, 50., FIRST_TRACK_Y);
    f.release(0, 100., FIRST_TRACK_Y);
    assert!(f.update(0).is_empty());
    f.press(0, 175., GROUP_LOWER_Y);
    f.release(0, 25., SECOND_TRACK_START_Y);
    assert_eq!(f.update(0), [Command::SelectRange {
        rows: vec![RowId::Track(1)], start: 0.25, end: 1.75, additive: false }]);
}

#[test]
fn dragging_a_control_deselected_key_preserves_the_remaining_keys() {
    for host in 0..2 {
        let mut f = Fixture::animation_at(host);
        f.app.world_mut().get_mut::<PanelState>(f.roots[host]).unwrap().rows[1].keys =
            Some(Arc::new(Keys(&[0.5, 1.0], Some(0))));
        f.app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ControlLeft);
        f.press(host, 50., FIRST_TRACK_Y);
        f.release(host, 135., FIRST_TRACK_Y);
        assert_eq!(f.update(host), [Command::PickKey {
            row: RowId::Track(0), index: 0, time: 0.5, additive: true }]);
        assert!(f.app.world().resource::<TimelineDockPointer>().owned_this_frame);
    }
}

#[test]
fn keyboard_focus_consumes_busy_shortcuts_and_insert_does_not_steal_a_ruler_click() {
    for host in 0..2 {
        let mut f = Fixture::animation_at(host);
        f.app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Delete);
        assert!(f.update(host).is_empty());
        assert!(f.app.world().resource::<ButtonInput<KeyCode>>().just_pressed(KeyCode::Delete));
        let mut panel = f.app.world_mut().get_mut::<PanelState>(f.roots[host]).unwrap();
        panel.wheel_owned = true; // 导航在帧尺、通道名称区和轨道内发布的已有悬停回执。
        panel.can_start = false;
        assert!(f.update(host).is_empty());
        assert!(!f.app.world().resource::<ButtonInput<KeyCode>>().just_pressed(KeyCode::Delete));
        f.app.world_mut().get_mut::<PanelState>(f.roots[host]).unwrap().can_start = true;
        f.app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::KeyI);
        f.press(host, 50., RULER_Y);
        f.release(host, 100., RULER_Y);
        assert_eq!(f.update(host), [Command::Action(Action::InsertKey), Command::Seek(0.5), Command::Seek(1.0)]);
    }
}

#[test]
fn rebound_row_rejects_an_old_release_but_the_current_disclosure_opens_its_group() {
    for host in 0..2 {
        let mut f = Fixture::animation_at(host);
        let entity = f.app.world_mut().spawn((f.hosts[host], Target { identity: Some(5), row: Some(RowId::Group(0)) },
            RowButton { slot: 0, row: Some(RowId::Group(0)), disclosure: true }, EditorButtonClick::triggered())).id();
        assert!(f.update(host).is_empty());
        f.app.world_mut().get_mut::<Target>(entity).unwrap().identity = Some(host as u64 + 1);
        f.app.world_mut().entity_mut(entity).insert(EditorButtonClick::triggered());
        assert_eq!(f.update(host), [Command::SelectRow { row: RowId::Group(0), disclosure: true, additive: false }]);
    }
}
