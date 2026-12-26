//! 核对共享面板的真实键命中、像素抽样和各宿主的标记投影。

use super::*;

struct Times(Vec<f32>);

#[test]
fn channel_titles_prioritize_the_selected_property_across_documents() {
    use crate::{animation_timeline::active_channel_labels, localization::EditorLocale::*};
    assert_eq!(active_channel_labels("手臂 / 扭转", ["rotation"], Chinese),
        Some(("旋转 / 手臂 / 扭转".into(), "插入旋转键".into())));
    assert_eq!(active_channel_labels("玻璃", ["baseColorFactor", "roughnessFactor"], Chinese),
        Some(("材质颜色、材质粗糙度 / 玻璃".into(), "插入关键帧".into())));
    assert_eq!(active_channel_labels("玻璃", ["roughnessFactor"], English),
        Some(("Material Roughness / 玻璃".into(), "Insert Material Roughness Key".into())));
    assert_eq!(active_channel_labels("mixamorig:RightArm", ["rotation"], Chinese),
        Some(("旋转 / RightArm".into(), "插入旋转键".into())));
    assert_eq!(active_channel_labels("玻璃", [], Chinese), None);
}

#[test]
fn expanding_the_footer_keeps_the_selected_track_visible_without_pinning_scroll() {
    use super::super::TimelineViewInput;
    let mut app = App::new();
    app.add_systems(Update, presentation::prepare_navigation);
    let panel = app.world_mut().spawn((Host::Animation, PanelState {
        identity: Some(1), row_count: 10, viewport: Viewport { page: 2, page_size: 5, ..Viewport::new(1.0, 30) },
        rows: (2..7).map(|id| PanelRow { id: RowId::Track(id), selected: id == 6, label: String::new(),
            nested: false, selectable: true, expanded: None, keys: None }).collect(), ..default()
    })).id();
    let list = app.world_mut().spawn((Host::Animation, TimelineViewInput::default(), ComputedNode {
        size: Vec2::new(500.0, 116.0), inverse_scale_factor: 1.0, ..default()
    })).id();
    app.update();
    let measured = app.world().get::<TimelineViewInput>(list).unwrap().viewport;
    assert_eq!((measured.page, measured.page_size), (3, 4));
    app.world_mut().get_mut::<PanelState>(panel).unwrap().viewport = Viewport { page: 1, ..measured };
    app.update();
    assert_eq!(app.world().get::<TimelineViewInput>(list).unwrap().viewport.page, 1);
}

#[test]
fn a_switched_document_keeps_its_page_until_its_own_layout_is_measured() {
    use super::super::TimelineViewInput;
    let mut app = App::new();
    app.add_systems(Update, presentation::prepare_navigation);
    let view = Viewport { start: 0.2, span: 1.0, page: 5, page_size: 3 };
    let panel = app.world_mut().spawn((Host::Animation, DragPreview::default(), PanelState {
        identity: Some(2), row_count: 8, viewport: view, ..default()
    })).id();
    let list = app.world_mut().spawn((Host::Animation, TimelineViewInput::default(), ComputedNode {
        size: Vec2::new(500.0, 145.0), inverse_scale_factor: 1.0, ..default()
    })).id();
    app.update();
    app.world_mut().get_mut::<PanelState>(panel).unwrap().identity = Some(3);
    app.update();
    assert_eq!(app.world().get::<TimelineViewInput>(list).unwrap().viewport, view);
    app.world_mut().get_mut::<ComputedNode>(list).unwrap().size.y = 116.0;
    app.update();
    let measured = app.world().get::<TimelineViewInput>(list).unwrap().viewport;
    assert_eq!((measured.page, measured.page_size), (4, 4));
}

#[test]
fn ruler_labels_each_integer_frame_once_at_its_clickable_position() {
    let ticks = |start, span| {
        let view = Viewport { start, span, page: 0, page_size: 1 };
        (0..=8).step_by(2).filter_map(|slot| presentation::ruler_tick(view, 30, slot)).collect::<Vec<_>>()
    };
    assert_eq!(ticks(0.0, 2.0 / 30.0), [(0.0, 0.0), (1.0, 0.5), (2.0, 1.0)]);
    let panned = ticks(1.5 / 30.0, 3.0 / 30.0);
    assert_eq!(panned.iter().map(|&(frame, _)| frame).collect::<Vec<_>>(), [2.0, 3.0, 4.0]);
    for (frame, position) in panned { assert!((1.5 + position * 3.0 - frame).abs() < 0.00001); }
}

impl PanelKeys for Times {
    fn len(&self) -> usize { self.0.len() }
    fn time(&self, index: usize) -> f32 { self.0[index] }
    fn selected(&self, index: usize) -> bool { index == 1 }
}

#[test]
fn searches_the_complete_sorted_track_and_includes_both_window_edges() {
    let track = Times((0..1000).map(|n| n as f32 / 2.0).collect());
    assert_eq!(track.visible(10.0, 11.0), 20..23);
    assert_eq!(track.nearest(307.49, 0.1), Some(615));
    assert_eq!(track.nearest(307.2, 0.1), None);
    assert_eq!(Times(vec![]).nearest(0.0, 1.0), None);
}

#[test]
fn key_navigation_uses_the_playhead_across_active_tracks_even_outside_the_page() {
    let mut viewport = Viewport { start: 2.0, span: 1.0, page: 5, page_size: 4 };
    let tracks = [(0, &[1.0, 2.5, 9.0][..]), (1, &[2.0, 4.0][..])];
    assert_eq!(step_to_key(false, 2.5, &mut viewport, tracks, |time| *time), Some((1, 0, 2.0)));
    assert_eq!(viewport.start, 2.0);
    assert_eq!(step_to_key(true, 2.5, &mut viewport, tracks, |time| *time), Some((1, 1, 4.0)));
    assert_eq!(viewport.start, 3.5);
    assert_eq!(step_to_key(true, 9.0, &mut viewport, tracks, |time| *time), None);
    assert_eq!(viewport.page, 5);
}

#[test]
fn navigation_uses_the_current_documents_fps_and_last_page() {
    use Action::*;
    let mut state = PanelState { duration: 4.0, position: 0.49, fps: 30,
        viewport: Viewport { start: 0.4, span: 0.6, page: 3, page_size: 5 }, row_count: 11,
        controls: vec![(PreviousFrame, true), (NextFrame, true), (NextPage, true), (Fit, true), (Fps, true), (Speed, true)],
        ..default() };
    assert_eq!(state.action_command(PreviousFrame), Some(Command::Seek(14.0 / 30.0)));
    assert_eq!(state.action_command(NextFrame), Some(Command::Seek(16.0 / 30.0)));
    assert_eq!(state.action_command(NextPage), Some(Command::SetViewport(Viewport { page: 6, ..state.viewport })));
    assert_eq!(state.action_command(Fit), Some(Command::SetViewport(Viewport { start: 0.0, span: 4.0, ..state.viewport })));
    assert_eq!(state.action_command(Fps), Some(Command::SetFps(60)));
    state.fps = 60;
    assert_eq!(state.action_command(Fps), Some(Command::SetFps(30)));
    assert_eq!(state.action_command(NextFrame), Some(Command::Seek(30.0 / 60.0)));
    for (current, next) in [(0.5, 1.0), (1.0, 2.0), (2.0, 0.5)] {
        state.speed = current;
        assert_eq!(state.action_command(Speed), Some(Command::SetSpeed(next)));
    }
    state.can_seek = false;
    assert_eq!(state.action_command(NextFrame), None);
    assert_eq!(state.action_command(InsertKey), None);
}

#[test]
fn both_hosts_change_marker_width_only_when_density_changes() {
    let mut app = App::new();
    app.add_systems(Update, presentation::markers);
    let mut tracks = Vec::new();
    for host in [Host::Animation, Host::Cinematic] {
        let track = Times(vec![0.0, 1.0, 2.0]);
        app.world_mut().spawn((host, PanelState {
            identity: Some(7), viewport: Viewport::new(2.0, 30), rows: vec![PanelRow {
                id: RowId::Track(4), label: String::from("位置"), nested: false, expanded: None, selected: true, selectable: true,
                keys: Some(Arc::new(track)),
            }], ..default()
        }));
        let lane = app.world_mut().spawn((host, Lane(Some(0)), ComputedNode {
            size: Vec2::new(400.0, 24.0), inverse_scale_factor: 1.0, ..default()
        })).id();
        let marker = app.world_mut().spawn((host, Marker { row: 0, row_id: None, slot: 0, time: None, index: None },
            Node::default(), children![(super::super::MarkerVisual, Node::default(), BackgroundColor::default())])).id();
        tracks.push((lane, marker));
    }
    let geometry = |app: &App, id: Entity| {
        let node = app.world().entity(id).get_ref::<Node>().unwrap();
        (node.width, node.last_changed())
    };
    app.update();
    let wide: Vec<_> = tracks.iter().map(|&(_, id)| geometry(&app, id)).collect();
    assert!(wide.iter().all(|g| g.0 == px(14)));
    app.update();
    for (&(_, id), &expected) in tracks.iter().zip(&wide) { assert_eq!(geometry(&app, id), expected); }
    let (lane, id) = tracks[0];
    app.world_mut().get_mut::<ComputedNode>(lane).unwrap().size.x = 14.0;
    app.update();
    let dense = geometry(&app, id);
    assert_eq!(dense.0, px(5));
    assert_ne!(dense.1, wide[0].1);
    assert_eq!(geometry(&app, tracks[1].1), wide[1]);
    app.update();
    assert_eq!(geometry(&app, id), dense);
}

#[test]
fn a_dense_burst_leaves_the_isolated_keys_visible_at_their_own_times() {
    let mut app = App::new();
    app.add_systems(Update, presentation::markers);
    let host = Host::Animation;
    let mut times: Vec<_> = (0..1000).map(|n| n as f32 / 100_000.0).collect();
    times.extend([1.4, 2.0]);
    app.world_mut().spawn((host, PanelState {
        identity: Some(1), viewport: Viewport::new(2.0, 30),
        rows: vec![PanelRow { id: RowId::Track(0), label: String::new(), nested: false, selected: false, selectable: true, expanded: None,
            keys: Some(Arc::new(Times(times))) }], ..default()
    }));
    app.world_mut().spawn((host, Lane(Some(0)), ComputedNode {
        size: Vec2::new(140.0, 24.0), inverse_scale_factor: 1.0, ..default()
    }));
    let markers: Vec<_> = (0..4).map(|slot| app.world_mut().spawn((host,
        Marker { row: 0, row_id: None, slot, index: None, time: None }, Node::default(),
        children![(super::super::MarkerVisual, Node::default(), BackgroundColor::default())]
    )).id()).collect();
    app.update();
    let times: Vec<_> = markers.iter().map(|&id| app.world().get::<Marker>(id).unwrap().time).collect();
    assert_eq!(times, [Some(0.0), Some(1.4), Some(2.0), None]);
    // 首末键的中心与帧尺共用百分比位置，密集键也不会向轨道内偏移半宽。
    assert_eq!(app.world().get::<Node>(markers[0]).unwrap().left, percent(0));
    assert_eq!(app.world().get::<Node>(markers[2]).unwrap().left, percent(100));
}

#[test]
fn event_lane_and_each_mix_layer_have_span_labels_in_the_real_marker_pool() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default(), bevy::text::TextPlugin, bevy::scene::ScenePlugin));
    let world = app.world_mut();
    for row in 0..3 { world.spawn_scene(layout::row(Host::Animation, row)).unwrap(); }
    world.flush();
    let mut slots = [0; 3];
    for (marker, children) in world.query::<(&Marker, &Children)>().iter(world) {
        let has_label = children.iter().any(|child| world.get::<Text>(child).is_some());
        assert_eq!(has_label, marker.row == 0 || marker.slot == 0);
        slots[marker.row] += usize::from(has_label);
    }
    assert_eq!(slots, [super::super::KEY_SLOTS, 1, 1]);
}

#[test]
fn cinematic_span_clips_at_the_viewport_and_reuses_the_slot_for_a_diamond() {
    use super::super::MarkerVisual;

    struct Clip;
    impl PanelKeys for Clip {
        fn len(&self) -> usize { 1 }
        fn time(&self, _: usize) -> f32 { 0.5 }
        fn end(&self, _: usize) -> f32 { 2.0 }
        fn selected(&self, _: usize) -> bool { false }
        fn overlapping(&self, time: f32) -> Option<usize> { (0.5..2.0).contains(&time).then_some(0) }
        fn style(&self, _: usize) -> Option<KeyStyle<'_>> {
            Some(KeyStyle { label: "播放".into(), color: Color::WHITE, width: 14.0 })
        }
    }

    let mut app = App::new();
    app.add_systems(Update, presentation::markers);
    let host = Host::Cinematic;
    let panel = app.world_mut().spawn((host, PanelState {
        identity: Some(1), viewport: Viewport { start: 1.0, span: 2.0, page: 0, page_size: 1 },
        rows: vec![PanelRow { id: RowId::Track(4), label: String::new(), nested: false, selected: false, selectable: true,
            expanded: None, keys: Some(Arc::new(Clip)) }], ..default()
    })).id();
    app.world_mut().spawn((host, Lane(Some(0)), ComputedNode {
        size: Vec2::new(140.0, 24.0), inverse_scale_factor: 1.0, ..default()
    }));
    let marker = app.world_mut().spawn((host, Marker { row: 0, row_id: None, slot: 0, index: None, time: None },
        Node::default(), children![
            (MarkerVisual, Node::default(), BackgroundColor::default()),
            (MarkerVisual, Node::default(), BackgroundColor::default(), Text::default()),
        ])).id();
    let children = app.world().get::<Children>(marker).unwrap();
    let (diamond, label) = (children[0], children[1]);

    app.update();
    let world = app.world();
    assert_eq!(world.get::<Marker>(marker).unwrap().row_id, Some(RowId::Track(4)));
    assert_eq!(world.get::<Node>(marker).unwrap().left, percent(0));
    assert_eq!(world.get::<Node>(marker).unwrap().width, px(70));
    assert_eq!(world.get::<Node>(diamond).unwrap().display, Display::None);
    assert_eq!(world.get::<Text>(label).unwrap().0, "播放");
    assert_eq!(world.get::<Node>(label).unwrap().display, Display::Flex);

    let mut state = app.world_mut().get_mut::<PanelState>(panel).unwrap();
    state.rows[0].id = RowId::Track(2);
    state.rows[0].keys = Some(Arc::new(Times(vec![1.0])));
    app.update();
    let world = app.world();
    assert_eq!(world.get::<Marker>(marker).unwrap().row_id, Some(RowId::Track(2)));
    assert_eq!(world.get::<Node>(marker).unwrap().left, percent(0));
    assert_eq!(world.get::<Node>(marker).unwrap().margin.left, px(-7));
    assert_eq!(world.get::<Node>(diamond).unwrap().display, Display::Flex);
    assert_eq!(world.get::<Node>(label).unwrap().display, Display::None);
}
