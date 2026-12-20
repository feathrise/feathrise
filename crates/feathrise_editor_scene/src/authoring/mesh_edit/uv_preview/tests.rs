//! 退化源三角、真实四边面、共享边、拖动预览与过期请求的定向回归。

use super::*;
use feathrise_editor_mesh::test_support::{build, draw, select};
use feathrise_editor_animation_model::data::{EditFace, MeshEditingData};

fn fixture() -> (WorldMesh, Layout, Request) {
    let uv = vec![Vec2::new(0.1, 0.1), Vec2::new(0.5, 0.1), Vec2::new(0.5, 0.9),
        Vec2::new(0.1, 0.9), Vec2::new(0.9, 0.5)];
    let parts = vec![(uv.iter().map(|v| v.extend(0.)).collect(), vec![0, 0, 1, 0, 1, 2, 0, 2, 3, 1, 4, 2])];
    let editing = MeshEditingData {
        faces: vec![EditFace { primitive: 0, boundary: vec![3, 4, 5, 8], triangles: vec![1, 2] }],
        seams: vec![(0, 3)], ..default()
    };
    let mesh = super::super::mesh_geometry::native_edit_mesh(&parts, None, Mat4::IDENTITY, Arc::new(editing)).unwrap();
    let layout = build(&mesh, vec![Some(uv)], vec![vec![(0, 0)], vec![(0, 1), (0, 2), (0, 3)]],
        &AtomicBool::new(false)).unwrap();
    let input = Request { selected: default(), edges: default(), mode: UvMode::Island, camera: None,
        offset: Vec2::ZERO, marquee: None, pick: None, gesture: None, size: 128, radius: 0.025, checking: false, graph: default() };
    (mesh, layout, input)
}

#[test]
fn pick_uses_source_corners_skips_diagonal_and_toggles_whole_islands() {
    let (mesh, layout, mut input) = fixture();
    assert_eq!(layout.count, 1);
    let pick = |input: &Request, mode, a, b, extend| {
        let mut view = UvViewport::default();
        view.mode = mode;
        view.bind(layout.fitted, layout.count);
        view.pick(layout.fitted.project(a).as_vec2(), layout.fitted.project(b).as_vec2(), extend);
        select(&layout, &mesh, layout.fitted, input, view.pending().unwrap(), &AtomicBool::new(false)).unwrap()
    };
    let center = Vec2::new(0.3, 0.5);
    assert!(pick(&input, UvMode::Edge, center, center, false).is_empty());
    let seam = Vec2::new(0.3, 0.1);
    assert_eq!(pick(&input, UvMode::Edge, seam, seam, false), layout.seams);
    for point in [Vec2::new(0.4, 0.25), Vec2::new(0.2, 0.8)] {
        assert_eq!(pick(&input, UvMode::Face, point, point, false), MeshSelection::single(0));
    }
    let (min, max) = (Vec2::new(0.64, 0.45), Vec2::new(0.74, 0.55));
    assert_eq!(pick(&input, UvMode::Face, min, max, false), MeshSelection::single(1));
    input.selected = MeshSelection::single(0);
    input.selected = pick(&input, UvMode::Island, min, max, true);
    assert_eq!(input.selected, MeshSelection::all(2));
    assert!(pick(&input, UvMode::Island, center, center, true).is_empty());
}

#[test]
fn zoom_keeps_anchor_pan_and_drag_use_the_same_uv_scale() {
    let mut view = UvViewport::default();
    let fit = Projection { center: DVec2::splat(0.5), scale: 0.8 };
    view.bind(fit, 2);
    let anchor = Vec2::new(0.25, 0.625);
    let point = fit.project(anchor).as_vec2();
    view.zoom(point, 2.);
    assert!(view.camera.unwrap().project(anchor).as_vec2().distance(point) < 1e-6);
    let delta = Vec2::new(0.2, -0.4);
    assert!(view.uv_delta(delta).distance(Vec2::new(0.125, -0.25)) < 1e-6);
    view.pan(delta);
    assert!(view.camera.unwrap().project(anchor).as_vec2().distance(point + delta) < 1e-6);
    view.fit();
    assert!(view.camera.is_none());
    assert!(view.uv_delta(delta).distance(Vec2::new(0.25, -0.5)) < 1e-6);
}

#[test]
fn offset_affects_only_selected_faces_and_extreme_zoom_stays_in_bounds() {
    let (mesh, layout, mut input) = fixture();
    input.selected = MeshSelection::single(0);
    let render = |input: &Request, camera| draw(&layout, &mesh, camera, input, None, &AtomicBool::new(false))
        .unwrap().data.unwrap();
    let before = render(&input, layout.fitted);
    input.offset = Vec2::new(-0.45, 0.);
    let shifted = render(&input, layout.fitted);
    let pixel = |x: usize, y: usize| 4 * (y * 128 + x);
    assert_ne!(before[pixel(40, 64)], shifted[pixel(40, 64)]);
    assert_eq!(before[pixel(85, 64)], shifted[pixel(85, 64)]);
    let magnified = render(&input, Projection { center: DVec2::splat(0.5), scale: 1e30 });
    assert_eq!(magnified.len(), 128 * 128 * 4);
    assert!(magnified.chunks_exact(4).all(|p| p[3] == 255));
    assert!(draw(&layout, &mesh, layout.fitted, &input, None, &AtomicBool::new(true)).is_err());
}

#[test]
fn older_ticket_and_changed_three_dimensional_selection_reject_pick() {
    let (_, layout, mut input) = fixture();
    let mut state = MeshEditState::default();
    state.surface.view.bind(layout.fitted, layout.count);
    state.surface.view.pick(Vec2::X, Vec2::X, false);
    input.pick = state.surface.view.pending();
    let mut cache = Cache { request: Some(input.clone()), ..default() };
    let mut images = Assets::<Image>::default();
    let frame = || Ok(Frame { image: Image::default(), report: None, layout: None,
        rendered: Request { selected: MeshSelection::single(0), pick: None, ..input.clone() } });
    state.surface.view.pick(Vec2::X, Vec2::X, false);
    let newer = Request { pick: state.surface.view.pending(), ..input.clone() };
    cache.adopt(&mut state, &mut images, &newer, frame());
    assert!(state.surface.view.picking());
    assert!(state.selected.is_empty());
    cache.request = Some(newer.clone());
    state.selected = MeshSelection::single(1);
    let changed = Request { selected: state.selected.clone(), ..newer.clone() };
    cache.waiting_pick = Some(newer.clone());
    assert!(!cache.prepare_input(&changed));
    cache.adopt(&mut state, &mut images, &changed, frame());
    assert!(!state.surface.view.picking());
    assert_eq!(state.selected, MeshSelection::single(1));
    assert_eq!(cache.image, Handle::default());
}

#[test]
fn changing_check_or_graph_retires_the_old_render_even_if_the_view_switches_back() {
    let (_, layout, input) = fixture();
    let checking = Request { checking: true, ..input.clone() };
    let graph = Arc::<Graph>::default();
    let next = Arc::<Graph>::default();
    let nodes = Request { graph: Arc::downgrade(&graph), ..input.clone() };
    let changed = Request { graph: Arc::downgrade(&next), ..input.clone() };
    for (before, after) in [(checking, input), (nodes, changed)] {
        let mut cache = Cache { request: Some(before.clone()), ..default() };
        cache.prepare_input(&Request { selected: MeshSelection::single(0), ..before.clone() });
        assert!(!cache.cancel.load(Ordering::Acquire));
        cache.prepare_input(&after);
        assert!(cache.cancel.load(Ordering::Acquire));
        let mut state = MeshEditState::default();
        state.surface.view.bind(layout.fitted, layout.count);
        cache.prepare_input(&before);
        cache.adopt(&mut state, &mut Assets::<Image>::default(), &before, Err("已取消的旧任务".into()));
        assert!(state.surface.view.ready());
        assert!(state.surface.inspection.published.is_none());
    }
}

#[test]
fn cancellation_and_failure_never_claim_a_ready_image() {
    let (_, layout, input) = fixture();
    let mut state = MeshEditState::default();
    state.surface.view.bind(layout.fitted, layout.count);
    state.surface.view.pick(Vec2::X, Vec2::X, false);
    state.surface.view.cancel_pick();
    assert!(!state.surface.view.picking());
    let mut cache = Cache { request: Some(input.clone()), ..default() };
    cache.adopt(&mut state, &mut Assets::<Image>::default(), &input, Err("无效面角".into()));
    assert!(!state.surface.view.ready());
    assert!(state.surface.view.error().unwrap().contains("无效面角"));
    cache.bind(&mut state.surface.view, default(), default());
    assert!(state.surface.view.error().is_none());
}

#[test]
fn continuous_preview_advances_only_for_the_current_gesture_and_selection() {
    let (_, _, mut input) = fixture();
    input.offset = Vec2::X * 0.1;
    let mut next = Request { offset: Vec2::X * 0.2, ..input.clone() };
    assert!(!input.same(&next));
    assert!(input.can_display(&next));
    next.offset = Vec2::ZERO;
    assert!(!input.can_display(&next));
    next.offset = input.offset;
    next.selected = MeshSelection::single(1);
    assert!(!input.can_display(&next));
}

#[test]
fn restarted_drag_rejects_a_late_image_of_the_cancelled_gesture() {
    let (mesh, layout, mut old) = fixture();
    let mut state = MeshEditState::default();
    let view = &mut state.surface.view;
    view.bind(layout.fitted, layout.count);
    view.begin_drag();
    old.mode = UvMode::Move;
    old.selected = MeshSelection::single(0);
    old.offset = Vec2::X * 0.1;
    old.gesture = Some(view.ticket);
    let mut cache = Cache { request: Some(old.clone()), ..default() };
    assert!(cache.prepare_input(&Request { offset: Vec2::ZERO, gesture: None, ..old.clone() }));
    view.begin_drag();
    let next = Request { gesture: Some(view.ticket), offset: -Vec2::X * 0.2, ..old.clone() };
    assert!(cache.prepare_input(&next));
    let image = draw(&layout, &mesh, layout.fitted, &old, None, &AtomicBool::new(false)).unwrap();
    let mut images = Assets::<Image>::default();
    cache.adopt(&mut state, &mut images, &next, Ok(Frame { image, layout: None, report: None, rendered: old }));
    assert_eq!(cache.image, Handle::default());
    assert!(images.is_empty());
}
