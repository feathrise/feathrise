//! 固定几何的遮挡/约束与真实 ECS 输入、草稿隔离、确认和取消回归。

use feathrise_editor_mesh::OPERATIONS;
use feathrise_editor_ui::UiInteraction;
use super::{mesh_geometry::*, input::handle_input, resources::MeshEditState, selection::MeshSelection, types::*};
use crate::{
    authoring::{EditorAuthoringSession, EditorCommand},
    resources::SceneEditorState,
    viewport::{
        modes::{ViewportMode, ViewportModeState},
        placement_move::interaction_tests as fixture,
    },
};
use bevy::prelude::*;
use feathrise_scene_content::{ScenePlacementAssetTarget, ScenePlacementRecord};

pub(super) fn record() -> ScenePlacementRecord {
    let mut record = fixture::record();
    record.asset_path.clear();
    record.asset_target = ScenePlacementAssetTarget::DEFAULT_CUBOID;
    record.yaw_degrees = 0.0;
    record.scale = [1.0; 3];
    record
}

#[path = "document_fixture.rs"]
mod document_fixture;
pub(super) use document_fixture::{app, app_with_record, base_app, mesh, preview_mesh, assert_committed, step_until_ready};
use std::sync::Arc;

pub(super) fn current(app: &App) -> &ScenePlacementRecord {
    &app.world()
        .resource::<EditorAuthoringSession>()
        .draft
        .as_ref()
        .unwrap()
        .placements
        .placements[0]
}

fn press(app: &mut App, key: KeyCode) {
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(key);
}

fn request(app: &mut App, action: MeshEditAction) {
    app.world_mut().resource_mut::<MeshEditState>().request = Some(action);
}

pub(super) fn enter_empty(app: &mut App, node: Entity) {
    press(app, KeyCode::Tab);
    step_until_ready(app, node, Vec2::ZERO);
    let state = app.world().resource::<MeshEditState>();
    assert!(state.active(), "进入网格编辑失败，{}", app.world().resource::<SceneEditorState>().status);
    assert_eq!(state.kind, MeshElementKind::Vertex);
    assert_eq!(state.selected_count(), 0);
    fixture::step(app, node, Vec2::ZERO); // 归还进入时的点击，等待正式投影。
}

pub(super) fn enter(app: &mut App, node: Entity) {
    enter_empty(app, node);
    request(app, MeshEditAction::SelectAll);
    fixture::step(app, node, Vec2::ZERO);
}

#[test]
fn folding_inspector_keeps_mesh_selection_and_discards_simultaneous_input() {
    use crate::{resources::SceneEditorLayoutState, types::EditorLayoutAction};
    let (mut app, _, node) = app();
    enter(&mut app, node);
    let selected = app.world().resource::<MeshEditState>().selected.clone();
    app.world_mut().resource_mut::<SceneEditorLayoutState>().toggle(EditorLayoutAction::Inspector);
    request(&mut app, MeshEditAction::Kind(MeshElementKind::Face));
    fixture::step(&mut app, node, Vec2::ZERO);
    app.world_mut().resource_mut::<SceneEditorLayoutState>().owns_mouse_this_frame = false;
    fixture::step(&mut app, node, Vec2::ZERO);
    let state = app.world().resource::<MeshEditState>();
    assert!(state.active() && state.selected.same_snapshot(&selected));
    assert_eq!(state.kind, MeshElementKind::Vertex);
}

#[test]
fn symmetry_toolbar_pairs_extrusion_faces_only_for_the_current_edit_session() {
    let (mut app, _, node) = app();
    enter_empty(&mut app, node);
    request(&mut app, MeshEditAction::ToggleSymmetry);
    fixture::step(&mut app, node, Vec2::ZERO);
    let cube = current(&app).asset_target.editable_geometry().unwrap();
    let right = cube.faces().iter().position(|face| face.indices().iter()
        .all(|&v| cube.vertices()[v as usize][0] > 0)).unwrap();
    app.world_mut().resource_mut::<MeshEditState>().select_for_test(MeshElementKind::Face, 1 << right);
    press(&mut app, KeyCode::KeyE);
    fixture::step(&mut app, node, Vec2::ZERO);
    let state = app.world().resource::<MeshEditState>();
    let movement = state.movement.as_ref().unwrap();
    let paired = feathrise_editor_mesh::symmetry::extrusion_selection(&movement.before.source.preview_source(None), &movement.gesture, state.world_mesh.as_ref().unwrap(), &Default::default()).unwrap();
    assert_eq!(paired.len(), 2);
    assert!(paired.contains(right));
    request(&mut app, MeshEditAction::Cancel);
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(app.world().resource::<MeshEditState>().symmetry_x);
    request(&mut app, MeshEditAction::Toggle);
    fixture::step(&mut app, node, Vec2::ZERO);
    let state = app.world().resource::<MeshEditState>();
    assert!(!state.active() && !state.symmetry_x);
}

#[test]
fn invalid_shape_hotkey_or_closed_boundary_returns_to_the_same_selection() {
    use std::time::{Duration, Instant};
    let (mut app, _, node) = app();
    enter_empty(&mut app, node);
    let before = current(&app).clone();
    app.world_mut().resource_mut::<MeshEditState>().select_for_test(MeshElementKind::Vertex, 1);
    press(&mut app, KeyCode::KeyM);
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(app.world().resource::<SceneEditorState>().status.contains("至少两个顶点"));
    assert!(!app.world().resource::<MeshEditState>().moving());
    app.world_mut().resource_mut::<MeshEditState>().select_for_test(MeshElementKind::Edge, 7);
    press(&mut app, KeyCode::KeyF);
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(app.world().resource::<MeshEditState>().moving());
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.world().resource::<MeshEditState>().moving() {
        fixture::step(&mut app, node, Vec2::ZERO);
        assert!(Instant::now() < deadline, "{}", app.world().resource::<SceneEditorState>().status);
        std::thread::yield_now();
    }
    assert!(app.world().resource::<SceneEditorState>().status.contains("开口边界"));
    assert_eq!(app.world().resource::<MeshEditState>().selected_count(), 3);
    assert_eq!(current(&app), &before);
    assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
}

#[test]
fn subdivision_surface_previews_whole_mesh_and_commits_once_without_a_selection() {
    let (mut app, _, node) = app();
    enter_empty(&mut app, node);
    let before = current(&app).clone();
    preview_shape(&mut app, node, ShapeEdit::SubdivisionSurface);
    assert_eq!(current(&app), &before);
    let expected = preview_mesh(&app);
    request(&mut app, MeshEditAction::Confirm);
    step_until_ready(&mut app, node, Vec2::ZERO);
    assert_committed(&app, &before, &expected);
    assert_eq!((expected.vertices.len(), expected.faces().len()), (26, 24));
    assert_eq!(app.world().resource::<MeshEditState>().selected_count(), 26);
    assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 1);
}

/// 等待当前菜单命令提交的后台票据。参数无效也是完整结果，不能只等 valid。
pub(super) fn run_mesh_action(app: &mut App, node: Entity, command: MeshEditAction) {
    request(app, command);
    step_until_ready(app, node, Vec2::ZERO);
}

pub(super) fn preview_shape(app: &mut App, node: Entity, edit: ShapeEdit) {
    use std::time::{Duration, Instant};
    request(app, MeshEditAction::Shape(edit));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        fixture::step(app, node, Vec2::ZERO);
        if app.world().resource::<MeshEditState>().movement.as_ref().is_some_and(|m| m.gesture.valid) { break; }
        assert!(Instant::now() < deadline, "{}", app.world().resource::<SceneEditorState>().status);
        std::thread::yield_now();
    }
}

#[test]
fn join_triangles_preview_recomputes_from_the_original_and_commits_once() {
    use feathrise_scene_content::{EditableMeshGeometry, MeshFace};
    use std::time::{Duration, Instant};
    let mut before = record();
    before.asset_target = ScenePlacementAssetTarget::EditableMesh {
        geometry: EditableMeshGeometry::from_open_surface(
            vec![[0,0,0], [2000,0,0], [0,2000,0], [2000,2000,1000]],
            vec![MeshFace::new(&[0,1,2]).unwrap(), MeshFace::new(&[2,1,3]).unwrap()],
        ).unwrap(),
        color_srgb: [160;3], roughness_milli: 700, collision: true,
    };
    let (mut app, _, node) = app_with_record(before.clone());
    app.add_plugins(bevy::ui_widgets::SliderPlugin);
    enter_empty(&mut app, node);
    run_mesh_action(&mut app, node, MeshEditAction::Kind(MeshElementKind::Face));
    run_mesh_action(&mut app, node, MeshEditAction::SelectAll);
    // 配方生成平面法线，折角处天然是硬边。先经真实平滑着色消除属性分界，只留下角度条件。
    assert!(!mesh(&app).can_join_edge(0, 1));
    preview_shape(&mut app, node, ShapeEdit::ShadeSmooth);
    run_mesh_action(&mut app, node, MeshEditAction::Confirm);
    assert!(mesh(&app).can_join_edge(0, 1), "{}", app.world().resource::<SceneEditorState>().status);
    let before = current(&app).clone();
    let preview = |app: &mut App, action, degrees, quads| {
        request(app, action);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            fixture::step(app, node, Vec2::ZERO);
            let state = app.world().resource::<MeshEditState>();
            if let Some(QuadPreview { degrees: actual, counts: Some(counts) }) = state.quad_preview() {
                assert_eq!(actual, degrees);
                assert_eq!(counts, JoinCounts { triangles: 2, quads });
                assert_eq!(state.movement.as_ref().unwrap().gesture.valid, quads > 0);
                break;
            }
            assert!(Instant::now() < deadline, "{}", app.world().resource::<SceneEditorState>().status);
            std::thread::yield_now();
        }
        assert_eq!(current(app), &before);
        assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 1);
    };
    preview(&mut app, MeshEditAction::JoinTriangles, 15, 0);
    assert_eq!(crate::viewport::modes::quick_angle_drag(&mut app), Some(MeshEditAction::JoinAngle(90)));
    preview(&mut app, MeshEditAction::JoinAngle(45), 45, 1);
    preview(&mut app, MeshEditAction::JoinAngle(10), 10, 0);
    request(&mut app, MeshEditAction::Cancel);
    fixture::step(&mut app, node, Vec2::ZERO);
    assert_eq!(app.world().resource::<MeshEditState>().selected_count(), 2);
    preview(&mut app, MeshEditAction::JoinTriangles, 15, 0);
    preview(&mut app, MeshEditAction::JoinAngle(45), 45, 1);
    let expected = preview_mesh(&app);
    request(&mut app, MeshEditAction::Confirm);
    step_until_ready(&mut app, node, Vec2::ZERO);
    assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 2);
    assert_eq!(current(&app), &before);
    assert_eq!(mesh(&app).faces(), expected.faces());
    assert_eq!((expected.vertices.len(), expected.faces().len()), (4, 1));
    assert_eq!(app.world().resource::<MeshEditState>().selected_count(), 1);
}

#[test]
fn delete_and_fill_share_modal_preview_cancellation_and_history() {
    let (mut app, _, node) = app();
    enter_empty(&mut app, node);
    let before = current(&app).clone();
    app.world_mut().resource_mut::<MeshEditState>().select_for_test(MeshElementKind::Face, 1);
    preview_shape(&mut app, node, ShapeEdit::Delete);
    request(&mut app, MeshEditAction::Cancel);
    fixture::step(&mut app, node, Vec2::ZERO);
    assert_eq!(current(&app), &before);
    assert_eq!(app.world().resource::<MeshEditState>().selected_count(), 1);
    assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
    preview_shape(&mut app, node, ShapeEdit::Delete);
    request(&mut app, MeshEditAction::Confirm);
    step_until_ready(&mut app, node, Vec2::ZERO);
    let opened = current(&app).clone();
    assert_eq!(app.world().resource::<MeshEditState>().selected_count(), 0);
    assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 1);
    let mesh = mesh(&app);
    assert_eq!(mesh.faces().len(), 5);
    let edges = (0..mesh.edges().len()).filter(|&i| mesh.edge_faces(i).count() == 1)
        .fold(0u128, |mask, i| mask | 1 << i);
    app.world_mut().resource_mut::<MeshEditState>().select_for_test(MeshElementKind::Edge, edges);
    preview_shape(&mut app, node, ShapeEdit::Fill);
    assert_eq!(current(&app), &opened);
    request(&mut app, MeshEditAction::Confirm);
    step_until_ready(&mut app, node, Vec2::ZERO);
    let closed = document_fixture::mesh(&app);
    assert_eq!(closed.faces().len(), 6, "{}", app.world().resource::<SceneEditorState>().status);
    assert!((0..closed.edges().len()).all(|i| closed.edge_faces(i).count() == 2));
    let history = &app.world().resource::<EditorAuthoringSession>().undo;
    assert_eq!(history.len(), 2);
    assert!(matches!(&history[1], EditorCommand::SourceGlbsChanged { .. }));
}

#[test]
fn blender_handoff_waits_for_the_active_builtin_mesh_gesture_and_leaves_other_glbs_editable() {
    use crate::ui::file_manager::{BLENDER_FILE_BLOCKER, reserve_blender};
    let (mut app, _, node) = app();
    let root = feathrise_editor_core::workspace_asset_root();
    enter(&mut app, node);
    let main = root.join(app.world().resource::<EditorAuthoringSession>().draft.as_ref().unwrap().placements_path());
    press(&mut app, KeyCode::KeyG);
    fixture::step(&mut app, node, Vec2::ZERO);
    let _other = reserve_blender(app.world_mut(), &root.join("models/other.glb")).unwrap();
    assert!(reserve_blender(app.world_mut(), &main).unwrap_err().contains("网格编辑"));
    assert!(app.world().resource::<MeshEditState>().moving());

    press(&mut app, KeyCode::Escape);
    fixture::step(&mut app, node, Vec2::ZERO);
    let owner = reserve_blender(app.world_mut(), &main).unwrap();
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(!app.world().resource::<MeshEditState>().active());
    request(&mut app, MeshEditAction::Toggle);
    fixture::step(&mut app, node, Vec2::ZERO);
    assert_eq!(app.world().resource::<SceneEditorState>().status, BLENDER_FILE_BLOCKER);
    assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
    drop(owner);
    request(&mut app, MeshEditAction::Toggle);
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(app.world().resource::<MeshEditState>().active());
}

#[test]
fn entering_scene_mesh_edit_stops_animation_in_the_same_frame() {
    use crate::ui::asset_preview::morph_author::install_base_mesh_sync;
    use feathrise_editor_animation_model::{host::AnimationHost, resources::AnimationEditorState};

    let (mut app, _, node) = app();
    app.init_resource::<AnimationHost>().init_resource::<AnimationEditorState>();
    install_base_mesh_sync(&mut app);
    app.world_mut().resource_mut::<AnimationEditorState>().playing = true;

    press(&mut app, KeyCode::Tab);
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(app.world().resource::<MeshEditState>().active());
    assert!(app.world().resource::<AnimationHost>().geometry_owns_viewport);
    assert!(!app.world().resource::<AnimationEditorState>().playing);

    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::Tab);
    fixture::step(&mut app, node, Vec2::ZERO);
    press(&mut app, KeyCode::Tab);
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(!app.world().resource::<MeshEditState>().active());
    assert!(!app.world().resource::<AnimationHost>().geometry_owns_viewport);
    assert!(!app.world().resource::<AnimationEditorState>().playing);
}

#[test]
fn pending_scene_entry_preserves_initial_tool_until_switch_or_escape() {
    use crate::{authoring::source_glbs::SourceGlbTarget,
        ui::scene_context_menu::{SceneObjectKey, SceneObjectTarget}};
    use super::native_source::SceneNativeEntry;

    let (mut app, root, node) = app();
    let entry = {
        let session = app.world().resource::<EditorAuthoringSession>();
        let draft = session.draft.as_ref().unwrap();
        SceneNativeEntry {
            object: SceneObjectTarget { scene_id: draft.scene_id.clone(), revision: session.revision,
                key: SceneObjectKey::Placement { index: 0, id: current(&app).id.clone(), mesh: None },
                name: "网格".into(), hidden: false, locked: false, copyable: true },
            source: SourceGlbTarget { path: "model.glb".into(), node: None, world: Mat4::IDENTITY },
            edits: draft.source_glb_edits.clone(), hash: "frozen".into(),
            root, node: 0, entity: root, world: Mat4::IDENTITY,
        }
    };
    app.world_mut().resource_mut::<ViewportModeState>().mode = ViewportMode::Move;
    app.world_mut().resource_mut::<MeshEditState>().pending_entry = Some((EntrySource::Scene(entry.clone()), ViewportMode::Move));
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(app.world().resource::<MeshEditState>().pending_scene_entry().is_some());
    assert_eq!(app.world().resource::<ViewportModeState>().mode, ViewportMode::Move);

    app.world_mut().resource_mut::<ViewportModeState>().mode = ViewportMode::Rotate;
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(app.world().resource::<MeshEditState>().pending_scene_entry().is_none());

    app.world_mut().resource_mut::<ViewportModeState>().mode = ViewportMode::Move;
    app.world_mut().resource_mut::<MeshEditState>().pending_entry = Some((EntrySource::Scene(entry.clone()), ViewportMode::Move));
    press(&mut app, KeyCode::Escape);
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(app.world().resource::<MeshEditState>().pending_scene_entry().is_none());
    assert_eq!(app.world().resource::<ViewportModeState>().mode, ViewportMode::Move);

    // 场景暂时没有可见节点也要核对作者修订，不能在旧请求上等待到另一版对象。
    app.world_mut().resource_mut::<MeshEditState>().pending_entry = Some((EntrySource::Scene(entry), ViewportMode::Move));
    app.world_mut().resource_mut::<EditorAuthoringSession>().revision += 1;
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(!app.world().resource::<MeshEditState>().entering());
}

#[test]
fn shared_vertex_masks_and_kind_conversion_preserve_real_topology() {
    let (mut app, _, node) = app();
    enter_empty(&mut app, node);
    let mesh = mesh(&app);
    let face = MeshSelection::single(1);
    let points = mesh.convert_selection(MeshElementKind::Face, MeshElementKind::Vertex, &face, &Default::default()).unwrap();
    assert_eq!(points.len(), 4);
    assert_eq!(mesh.convert_selection(MeshElementKind::Vertex, MeshElementKind::Face, &points, &Default::default()).unwrap(), face);
    let edges = mesh.convert_selection(MeshElementKind::Vertex, MeshElementKind::Edge, &points, &Default::default()).unwrap();
    let mut pair = MeshSelection::default();
    let first = edges.iter().next().unwrap();
    pair.insert(first);
    pair.insert(edges.iter().find(|&i| mesh.edges()[i].iter().all(|v| !mesh.edges()[first].contains(v))).unwrap());
    let mut state = app.world_mut().resource_mut::<MeshEditState>();
    state.kind = MeshElementKind::Edge;
    state.selected = pair.clone();
    press(&mut app, KeyCode::Digit2);
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(app.world().resource::<MeshEditState>().selected.same_snapshot(&pair));
}

#[test]
fn world_delta_uses_inverse_root_transform_and_zero_delta_keeps_parametric_form() {
    let mut before = record();
    before.yaw_degrees = 90.0;
    before.scale = [2.0, 3.0, 4.0];
    use feathrise_editor_mesh_model::ElementTransform;
    let (mut app, _, node) = app_with_record(before.clone());
    enter_empty(&mut app, node);
    let mesh = mesh(&app);
    let state = app.world().resource::<MeshEditState>();
    let source = state.target.as_ref().unwrap().draft().source;
    let move_by = |delta| {
        let (points, transforms) = (OPERATIONS.transform)(&source.primitives, &mesh, &MeshSelection::single(7), source.world,
            ElementTransform::Move(delta), &[], &Default::default()).unwrap();
        source.position_change(points, transforms).unwrap().edit_document(
            &state.scene_document.as_ref().unwrap().document, source.node, source.mesh,
            &std::sync::atomic::AtomicBool::new(false)).unwrap()
    };
    assert!(move_by(Vec3::ZERO).is_none());
    let delta = Vec3::new(0.25, 0.5, -0.75);
    let after = move_by(delta).unwrap();
    let (_, moved) = super::native_source::NativeSource::from_document(&after, source.origin.clone(),
        source.node, source.world, &std::sync::atomic::AtomicBool::new(false)).unwrap();
    assert!((moved.vertices[7] - mesh.vertices[7] - delta).length() < 0.00001);
    assert_eq!(&moved.vertices[..7], &mesh.vertices[..7]);
    assert_eq!(current(&app), &before);
}

#[test]
fn back_vertices_and_edges_are_occluded_by_nearest_real_face() {
    let (mut app, _, node) = app();
    enter_empty(&mut app, node);
    let camera = fixture::camera(&app);
    let mesh = mesh(&app);
    let center = camera.project(Vec3::from_array(record().translation)).unwrap();
    let (face, distance) = mesh.nearest_face(camera.ray(center).unwrap()).unwrap();
    assert!(distance > 0.0);
    assert_eq!(mesh.vertices.iter().filter(|&&p| mesh.visible(*camera, p)).count(), 4);
    assert_eq!((OPERATIONS.input.pick)(&mesh, MeshElementKind::Face, *camera, center, None), Some(face));
}

#[test]
fn true_input_preview_keeps_draft_and_commit_writes_one_complete_history() {
    let (mut app, _, node) = app();
    enter(&mut app, node);
    let before = current(&app).clone();
    request(&mut app, MeshEditAction::Kind(MeshElementKind::Face));
    fixture::step(&mut app, node, Vec2::ZERO);
    app.world_mut().resource_mut::<MeshEditState>().selected = (1 << 1).into();
    press(&mut app, KeyCode::KeyG);
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(app.world().resource::<MeshEditState>().moving());
    press(&mut app, KeyCode::KeyX);
    fixture::step(&mut app, node, Vec2::new(0.025, 0.0));
    assert_eq!(current(&app), &before);
    assert!(
        app.world()
            .resource::<EditorAuthoringSession>()
            .undo
            .is_empty()
    );
    let candidate = preview_mesh(&app);
    assert_ne!(candidate.vertices, mesh(&app).vertices);
    press(&mut app, KeyCode::Enter);
    step_until_ready(&mut app, node, Vec2::new(0.025, 0.0));
    assert_committed(&app, &before, &candidate);
    assert!(app.world().resource::<SceneEditorState>().dirty);
    fixture::step(&mut app, node, Vec2::new(0.025, 0.0));
    assert_eq!(
        app.world().resource::<EditorAuthoringSession>().undo.len(),
        1
    );
    assert!(app.world().resource::<MeshEditState>().active());
    assert!(!app.world().resource::<MeshEditState>().moving());
}

#[test]
fn cancel_and_stale_author_identity_do_not_publish_candidate_or_history() {
    for stale in [false, true] {
        let (mut app, _, node) = app();
        enter(&mut app, node);
        let before = current(&app).clone();
        request(&mut app, MeshEditAction::Move);
        fixture::step(&mut app, node, Vec2::ZERO);
        fixture::step(&mut app, node, Vec2::new(0.04, 0.01));
        if stale {
            app.world_mut()
                .resource_mut::<EditorAuthoringSession>()
                .revision += 1;
        } else {
            press(&mut app, KeyCode::Escape);
        }
        fixture::step(&mut app, node, Vec2::new(0.04, 0.01));
        assert_eq!(current(&app), &before);
        assert!(
            app.world()
                .resource::<EditorAuthoringSession>()
                .undo
                .is_empty()
        );
        assert!(!app.world().resource::<MeshEditState>().moving());
        assert_eq!(app.world().resource::<MeshEditState>().active(), !stale);
        assert!(!app.world().resource::<SceneEditorState>().dirty);
    }
}

#[test]
fn mesh_box_uses_the_document_rectangle_and_live_selection_color() {
    use crate::viewport::{multi_select::{self, MultiSelectionRectangle, PlacementSelectionSet}, selection_outline::outline_color};
    use feathrise_editor_core::{EditorSelectionColor, EditorSettings};
    let (mut app, _, node) = app();
    app.init_asset::<Font>().init_resource::<PlacementSelectionSet>()
        .init_resource::<feathrise_editor_scene_model::selection::multi::SelectionPresentation>()
        .add_systems(Update, feathrise_editor_selection::multi::setup_multi_selection_ui)
        .add_systems(PostUpdate, (multi_select::sync_multi_selection_ui, feathrise_editor_selection::multi::present).chain());
    enter_empty(&mut app, node);
    request(&mut app, MeshEditAction::BoxSelect);
    fixture::step(&mut app, node, Vec2::ZERO);
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
    fixture::step(&mut app, node, Vec2::splat(-0.25));
    let mut rectangle = app.world_mut().query_filtered::<(&ChildOf, &Node, &BackgroundColor), With<MultiSelectionRectangle>>();
    for color in [EditorSelectionColor::Green, EditorSelectionColor::Violet] {
        app.world_mut().resource_mut::<EditorSettings>().editor_selection_color = color;
        fixture::step(&mut app, node, Vec2::splat(0.25));
        let (owner, region, fill) = rectangle.single(app.world()).unwrap();
        assert_eq!(owner.parent(), node);
        assert_eq!((region.display, region.width, region.height), (Display::Flex, percent(50), percent(50)));
        assert_eq!(fill.0, Color::from(outline_color(color)).with_alpha(0.08));
    }
    press(&mut app, KeyCode::Escape);
    fixture::step(&mut app, node, Vec2::ZERO);
    assert_eq!(rectangle.single(app.world()).unwrap().1.display, Display::None);
}

#[test]
fn alt_tab_cancels_mesh_gestures_and_keeps_edit_selection() {
    for (kind, action) in [
        (MeshElementKind::Face, MeshEditAction::Move),
        (MeshElementKind::Edge, MeshEditAction::BoxSelect),
    ] {
        let (mut app, _, node) = app();
        let window = app.world_mut().spawn((
            Window { focused: true, ..default() },
            bevy::window::PrimaryWindow,
        )).id();
        enter(&mut app, node);
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::Tab);
        let before = current(&app).clone();
        request(&mut app, MeshEditAction::Kind(kind));
        fixture::step(&mut app, node, Vec2::ZERO);
        let selected = MeshSelection::single(0);
        app.world_mut().resource_mut::<MeshEditState>().selected = selected.clone();
        request(&mut app, action);
        fixture::step(&mut app, node, Vec2::ZERO);
        if action == MeshEditAction::BoxSelect {
            app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
        }
        let cursor = Vec2::new(0.04, 0.01);
        fixture::step(&mut app, node, cursor);
        let state = app.world().resource::<MeshEditState>();
        assert!(state.moving());
        if let Some(movement) = &state.movement {
            assert!(movement.preview.change.is_some());
        }

        // 失焦会释放 Bevy 缓存的按键，失焦同帧的确认和鼠标松手仍不能采用手势。
        app.world_mut().get_mut::<Window>(window).unwrap().focused = false;
        press(&mut app, KeyCode::AltLeft);
        press(&mut app, KeyCode::Tab);
        press(&mut app, KeyCode::Enter);
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release_all();
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
        fixture::step(&mut app, node, cursor);
        let state = app.world().resource::<MeshEditState>();
        assert!(state.active());
        assert!(!state.moving());
        assert_eq!(state.kind, kind);
        assert_eq!(state.selected, selected);
        assert_eq!(current(&app), &before);
        assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
        assert!(!app.world().resource::<SceneEditorState>().dirty);

        app.world_mut().get_mut::<Window>(window).unwrap().focused = true;
        fixture::step(&mut app, node, cursor);
        assert!(app.world().resource::<MeshEditState>().active());
        press(&mut app, KeyCode::Tab);
        fixture::step(&mut app, node, cursor);
        assert!(!app.world().resource::<MeshEditState>().active());
    }
}

#[test]
fn a_stale_mesh_target_exits_even_while_unfocused() {
    let (mut app, _, node) = app();
    let window = app.world_mut().spawn((
        Window { focused: true, ..default() },
        bevy::window::PrimaryWindow,
    )).id();
    enter(&mut app, node);
    app.world_mut().get_mut::<Window>(window).unwrap().focused = false;
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(app.world().resource::<MeshEditState>().active());
    app.world_mut().resource_mut::<EditorAuthoringSession>().revision += 1;
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(!app.world().resource::<MeshEditState>().active());
}

#[test]
fn modal_document_change_and_f12_exit_cancel_before_existing_close_flow() {
    for close in [false, true] {
        let (mut app, _, node) = app();
        enter(&mut app, node);
        let before = current(&app).clone();
        request(&mut app, MeshEditAction::Move);
        fixture::step(&mut app, node, Vec2::ZERO);
        fixture::step(&mut app, node, Vec2::new(0.04, 0.01));
        if close {
            press(&mut app, KeyCode::F12);
        } else {
            app.world_mut()
                .resource_mut::<SceneEditorState>()
                .new_scene_dialog_open = true;
        }
        fixture::step(&mut app, node, Vec2::new(0.04, 0.01));
        assert!(!app.world().resource::<MeshEditState>().active());
        assert_eq!(current(&app), &before);
        assert!(
            app.world()
                .resource::<EditorAuthoringSession>()
                .undo
                .is_empty()
        );
        if close {
            assert!(app.world().resource::<SceneEditorState>().close_requested);
        }
    }
}

#[test]
fn real_asset_menu_owner_blocks_mesh_shortcuts_without_locking_its_closed_state() {
    use crate::{
        components::{AssetRowBinding, SceneEditorAssetRow, SceneEditorRoot},
        resources::EditorAssetCatalog,
        types::EditorAssetEntry,
        ui::{
            asset_context_menu::{self, AssetContextMenuState},
            external_files::{ExternalEditors, OpenExternalFile},
            sidebars::{EditorNavigatorTab, SceneEditorSidebarState},
        },
    };
    let (mut app, _, node) = app();
    app.init_resource::<AssetContextMenuState>()
        .init_resource::<EditorAssetCatalog>()
        .init_resource::<SceneEditorSidebarState>()
        .insert_resource(ExternalEditors::for_tests(&[]))
        .add_message::<asset_context_menu::CopyAssetPath>()
        .add_message::<OpenExternalFile>();
    app.world_mut().resource_mut::<SceneEditorSidebarState>().navigator = EditorNavigatorTab::Assets;
    {
        let mut catalog = app.world_mut().resource_mut::<EditorAssetCatalog>();
        // 连续目录只接受已采用且位于可见窗口的行；仅填entries仍属于尚未显示的目录夹具。
        catalog.requested_revision = 7;
        catalog.applied_revision = 7;
        catalog.visible_count = 1;
        catalog.entries.push(EditorAssetEntry {
            asset_path: "gltf/menu-owner.glb".into(), display_name: "菜单目标".into(),
            is_directory: false, kind: feathrise_scene_content::SceneAssetKind::Scene,
            metadata: Default::default(),
        });
    }
    let mut window = Window { focused: true, ..default() };
    window.set_physical_cursor_position(Some(Vec2::new(100.0, 100.0).as_dvec2()));
    app.world_mut().spawn((window, bevy::window::PrimaryWindow));
    app.world_mut().spawn((
        SceneEditorRoot,
        ComputedNode { size: Vec2::new(800.0, 600.0), inverse_scale_factor: 1.0, ..default() },
        UiGlobalTransform::from_xy(400.0, 300.0),
    ));
    app.world_mut().spawn((
        SceneEditorAssetRow { slot: 0, entry_index: Some(0) }, UiInteraction::Hovered, Node::default(),
        AssetRowBinding { revision: 7, viewport_revision: 0, index: Some(0) },
    ));
    assert!(!app.world().resource::<AssetContextMenuState>().owns_mouse());
    enter(&mut app, node); // 已安装但关闭的外部菜单不能阻止正常 Tab 进入。
    let before = current(&app).clone();

    // 通过正式右键菜单输入冻结真实行，不依赖私有字段或伪造公共 guard。
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Right);
    asset_context_menu::control_menu_for_tests(app.world_mut());
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Right);
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().clear();
    asset_context_menu::control_menu_for_tests(app.world_mut());
    assert!(app.world().resource::<AssetContextMenuState>().owns_mouse());
    press(&mut app, KeyCode::KeyG);
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(!app.world().resource::<MeshEditState>().active(), "外部菜单接管时安全退出网格会话");
    assert!(!app.world().resource::<MeshEditState>().moving(), "菜单中的 G 不能开始元素移动");
    assert_eq!(current(&app), &before);
    assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
    assert!(!app.world().resource::<SceneEditorState>().dirty);

    fixture::step(&mut app, node, Vec2::ZERO); // 清除本域退出的释放门，单独验证外部菜单门。
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::Tab);
    press(&mut app, KeyCode::Tab);
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(!app.world().resource::<MeshEditState>().active(), "活动菜单中的 Tab 不能进入编辑");
}

#[test]
fn real_animation_timeline_blocks_mesh_shortcuts_on_first_press_and_release() {
    use feathrise_editor_core::{PresetWorkspaceTab, PresetWorkspaceState};
    use crate::{
        resources::SceneEditorNumericScrubMouseGuard,
        ui::{
            asset_preview::AnimationEditorState,
        },
    };

    for already_editing in [false, true] {
        let (mut app, _, node) = app();
        let lane = crate::ui::asset_preview::animation::tests::install_timeline_input_for_tests(&mut app);
        if already_editing {
            enter(&mut app, node);
        }
        assert!(!app.world().resource::<SceneEditorNumericScrubMouseGuard>().blocked(),
            "空闲网格会话已走完真实静默帧，不应伪造公共门来制造交互路径");
        let before = current(&app).clone();
        assert_eq!(app.world().resource::<PresetWorkspaceState>().active_tab, PresetWorkspaceTab::Scene,
            "右侧动画属性与中央场景页可同时可见");
        app.world_mut().get_mut::<bevy::ui::RelativeCursorPosition>(node).unwrap().cursor_over = false;

        // 正式动画系统先处理真实轨道按下；同帧Tab不能进入网格，已有会话中的G也不能开始移动。
        feathrise_editor_animation::test_support::pointer_button(&mut app, lane, true);
        press(&mut app, if already_editing { KeyCode::KeyG } else { KeyCode::Tab });
        fixture::step(&mut app, node, Vec2::ZERO);
        assert!(app.world().resource::<AnimationEditorState>().owns_mouse());
        assert!(!app.world().resource::<MeshEditState>().active());
        assert!(!app.world().resource::<MeshEditState>().moving());
        assert!(app.world().resource::<SceneEditorNumericScrubMouseGuard>().blocked());

        feathrise_editor_animation::test_support::pointer_button(&mut app, lane, false);
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::Tab);
        press(&mut app, KeyCode::Tab);
        fixture::step(&mut app, node, Vec2::ZERO);
        assert!(app.world().resource::<AnimationEditorState>().owns_mouse(), "释放帧仍属于时间轴");
        assert!(!app.world().resource::<MeshEditState>().active());

        fixture::step(&mut app, node, Vec2::ZERO);
        assert!(!app.world().resource::<AnimationEditorState>().owns_mouse());
        assert!(!app.world().resource::<SceneEditorNumericScrubMouseGuard>().blocked());
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::Tab);
        press(&mut app, KeyCode::Tab);
        fixture::step(&mut app, node, Vec2::ZERO);
        assert!(app.world().resource::<MeshEditState>().active(), "完整静默帧后可正常重新进入编辑");
        assert_eq!(current(&app), &before);
        assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
        assert!(!app.world().resource::<SceneEditorState>().dirty);
    }
}

#[test]
fn real_element_click_and_shift_click_select_shared_vertices_without_object_history() {
    let (mut app, _, node) = app();
    enter_empty(&mut app, node);
    let camera = fixture::camera(&app);
    let mesh = mesh(&app);
    let vertices = &mesh.vertices;
    let visible = (0..vertices.len())
        .filter(|&i| mesh.visible(*camera, vertices[i]))
        .collect::<Vec<_>>();
    assert!(visible.len() >= 2);
    for (ordinal, &index) in visible.iter().take(2).enumerate() {
        if ordinal == 1 {
            press(&mut app, KeyCode::ShiftLeft);
        }
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        fixture::step(&mut app, node, camera.project(vertices[index]).unwrap());
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Left);
        fixture::step(&mut app, node, camera.project(vertices[index]).unwrap());
    }
    let state = app.world().resource::<MeshEditState>();
    assert_eq!(state.selected, (1 << visible[0]) | (1 << visible[1]));
    assert!(
        app.world()
            .resource::<EditorAuthoringSession>()
            .undo
            .is_empty()
    );
    assert!(!app.world().resource::<SceneEditorState>().dirty);
}

fn select_wall(app: &mut App, surface: Option<feathrise_scene_content::SceneBoundarySurface>)
    -> feathrise_scene_content::SceneBoundaryPath {
    use crate::{
        authoring::{BoundaryEditState, boundary::draw_scene_boundaries},
        viewport::{LayerCandidateState, LayerTarget, SceneEditorBrushGizmos, selection_outline::WallOutline},
    };
    use feathrise_scene_content::{SceneBoundariesAsset, SceneBoundaryPath, SceneBoundaryRole, SCENE_SCHEMA_VERSION};

    app.init_resource::<Assets<bevy::gizmos::GizmoAsset>>()
        .init_resource::<bevy::gizmos::config::GizmoConfigStore>()
        .init_gizmo_group::<SceneEditorBrushGizmos>()
        .init_resource::<BoundaryEditState>()
        .init_resource::<WallOutline>()
        .add_plugins(feathrise_editor_boundary::BoundaryPlugin)
        .add_systems(Update, draw_scene_boundaries.after(super::MeshEditInput));
    let path = SceneBoundaryPath {
        id: "wall".into(), label: "空气墙".into(), role: SceneBoundaryRole::Internal,
        enabled: true, visible: true, closed: false,
        points: if surface.is_some() { Vec::new() } else { vec![[4.0, 5.0], [6.0, 5.0]] },
        bottom_y: 3.0, top_y: 5.0, surface,
    };
    {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        let scene_id = session.draft.as_ref().unwrap().scene_id.clone();
        session.selected_boundary_path = Some((scene_id.clone(), path.id.clone()));
        session.draft.as_mut().unwrap().boundaries = Some(SceneBoundariesAsset {
            schema_version: SCENE_SCHEMA_VERSION, scene_id, paths: vec![path.clone()],
        });
        let mut selected = app.world_mut().resource_mut::<LayerCandidateState>();
        selected.selected = Some(LayerTarget::Boundary(path.id.clone()));
        selected.selected_author_index = Some(0);
    }
    path
}

#[test]
fn wall_sculpt_checks_orientation_after_half_millimeter_rounding() {
    use feathrise_scene_content::{EditableMeshGeometry, MeshFace, SceneBoundarySurface};
    let (mut app, _, node) = app();
    app.world_mut().resource_mut::<SceneEditorState>().orthographic = true;
    let origin = Vec3::new(5., 3.5, 5.);
    let before = select_wall(&mut app, Some(SceneBoundarySurface {
        origin, yaw_degrees: 0., scale: Vec3::ONE,
        geometry: EditableMeshGeometry::from_open_surface(
            vec![[0, 0, 0], [1000, 500, 0], [0, 1000, 0]], vec![MeshFace::new(&[0, 1, 2]).unwrap()],
        ).unwrap(),
    }));
    enter_empty(&mut app, node);
    let camera = fixture::camera(&app);
    let vertex = mesh(&app).vertices[2];
    // 在顶点内侧按下，避免把测试结果交给射线恰好擦边的舍入误差。
    let start = camera.project(vertex + Vec3::new(0.001, -0.001, 0.)).unwrap();
    app.world_mut().resource_mut::<MeshEditState>().selected = MeshSelection::single(2);
    for action in [SculptAction::Tip(SculptTip::Grab), SculptAction::Mask] {
        request(&mut app, MeshEditAction::Sculpt(action));
        fixture::step(&mut app, node, start);
    }
    let power = f32::from(app.world().resource::<MeshEditState>().sculpt.strength) * 0.01;
    // 按半毫米计，两次浮点落点都在 y=x/2 上方。取整到 (401,200) 时翻面，(401,201) 仍合法。
    for (y, valid) in [(200.4, false), (200.7, true)] {
        let target = origin + Vec3::new(400.6, y, 0.) * 0.0005;
        let end = start + (camera.project(target).unwrap() - camera.project(vertex).unwrap()) / power;
        fixture::step(&mut app, node, start);
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
        fixture::step(&mut app, node, start);
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
        step_until_ready(&mut app, node, end);
        let session = app.world().resource::<EditorAuthoringSession>();
        let wall = &session.draft.as_ref().unwrap().boundaries.as_ref().unwrap().paths[0];
        let status = &app.world().resource::<SceneEditorState>().status;
        assert_eq!(session.undo.len(), usize::from(valid), "{status}");
        if valid {
            assert_eq!(wall.surface.as_ref().unwrap().geometry.vertices()[2], [401, 201, 0]);
        } else {
            assert!(status.contains("翻转"), "{status}");
            assert_eq!(wall, &before);
        }
    }
}

#[test]
fn wall_gesture_reuses_the_boundary_draw_pool_without_touching_placement_or_collision() {
    let (mut app, root, node) = app();
    let before = current(&app).clone();
    let path = select_wall(&mut app, None);
    enter(&mut app, node);
    request(&mut app, MeshEditAction::Move);
    fixture::step(&mut app, node, Vec2::ZERO);
    fixture::step(&mut app, node, Vec2::new(0.03, 0.01));
    let handle = app.world().resource::<MeshEditState>().wall_preview.as_ref()
        .unwrap_or_else(|| panic!("未采用墙面候选，{}", app.world().resource::<SceneEditorState>().status)).0.id();
    let entity = app.world_mut().query::<(Entity, &Mesh3d)>()
        .iter(app.world()).find(|(_, mesh)| mesh.0.id() == handle).unwrap().0;
    let material = &app.world().get::<MeshMaterial3d<StandardMaterial>>(entity).unwrap().0;
    let material = app.world().resource::<Assets<StandardMaterial>>().get(material).unwrap();
    assert!(material.double_sided && material.alpha_mode == AlphaMode::Blend);
    assert!(app.world().get::<avian3d::prelude::Collider>(entity).is_none());
    assert!(app.world().get::<feathrise_scene::ScenePlacementInstance>(entity).is_none());
    assert_eq!(app.world().get::<Visibility>(root), Some(&Visibility::Inherited));
    fixture::step(&mut app, node, Vec2::new(0.04, 0.02));
    assert_eq!(app.world().get::<Visibility>(entity), Some(&Visibility::Inherited));
    assert_eq!(app.world().get::<Mesh3d>(entity).unwrap().0.id(), handle);
    assert_eq!(app.world_mut().query::<&Mesh3d>().iter(app.world())
        .filter(|mesh| mesh.0.id() == handle).count(), 1, "连续移动必须复用同一墙面实体");
    request(&mut app, MeshEditAction::Cancel);
    fixture::step(&mut app, node, Vec2::new(0.04, 0.02));
    assert!(app.world().resource::<MeshEditState>().wall_preview.is_none());
    assert_ne!(app.world().get::<Mesh3d>(entity).unwrap().0.id(), handle);
    assert_eq!(current(&app), &before);
    let session = app.world().resource::<EditorAuthoringSession>();
    assert_eq!(session.draft.as_ref().unwrap().boundaries.as_ref().unwrap().paths, [path]);
    assert!(session.undo.is_empty());

    // 空气墙直接接手预览网格，确认当帧的手柄也应留在量化后的落点。
    request(&mut app, MeshEditAction::Move);
    fixture::step(&mut app, node, Vec2::ZERO);
    let end = Vec2::new(0.03, 0.01);
    fixture::step(&mut app, node, end);
    let state = app.world().resource::<MeshEditState>();
    let landing = state.display_origin(state.display_mesh().unwrap()).unwrap();
    request(&mut app, MeshEditAction::Confirm);
    fixture::step(&mut app, node, end);
    let state = app.world().resource::<MeshEditState>();
    assert!(state.input_ready());
    assert_eq!(state.cached_origin(state.world_mesh.as_ref().unwrap()), Some(landing));
    assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 1);
}

#[test]
fn configured_save_discards_only_unconfirmed_preview_and_uses_existing_save_request() {
    for rebound in [false, true] {
        let (mut app, _, node) = app();
        if rebound {
            app.world_mut()
                .resource_mut::<feathrise_editor_core::EditorSettings>()
                .editor_keybindings
                .assign(
                    feathrise_editor_core::EditorShortcutAction::Save,
                    Some(feathrise_editor_core::EditorKeyBinding {
                        control: true,
                        ..feathrise_editor_core::EditorKeyBinding::plain(KeyCode::KeyK)
                    }),
                )
                .unwrap();
        }
        enter(&mut app, node);
        let before = current(&app).clone();
        request(&mut app, MeshEditAction::Move);
        fixture::step(&mut app, node, Vec2::ZERO);
        fixture::step(&mut app, node, Vec2::new(0.04, 0.01));
        press(&mut app, KeyCode::ControlLeft);
        press(&mut app, KeyCode::KeyS);
        fixture::step(&mut app, node, Vec2::new(0.04, 0.01));
        if rebound {
            assert!(app.world().resource::<MeshEditState>().moving());
            assert!(!app.world().resource::<SceneEditorState>().save_requested);
            app.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .release(KeyCode::KeyS);
            press(&mut app, KeyCode::KeyK);
            fixture::step(&mut app, node, Vec2::new(0.04, 0.01));
        }
        let state = app.world().resource::<MeshEditState>();
        assert!(state.active() && !state.moving() && !state.selected.is_empty());
        assert!(app.world().resource::<SceneEditorState>().save_requested);
        assert_eq!(current(&app), &before);
        assert!(
            app.world()
                .resource::<EditorAuthoringSession>()
                .undo
                .is_empty()
        );
    }
    let (mut app, _, node) = app();
    app.world_mut()
        .resource_mut::<feathrise_editor_core::EditorSettings>()
        .editor_keybindings
        .assign(
            feathrise_editor_core::EditorShortcutAction::Save,
            Some(feathrise_editor_core::EditorKeyBinding::plain(KeyCode::KeyG)),
        )
        .unwrap();
    enter(&mut app, node);
    press(&mut app, KeyCode::KeyG);
    app.update(); // 不清除边沿，验证原保存系统仍能在同帧接收与元素 G 键重叠的合法重绑。
    assert!(app.world().resource::<MeshEditState>().active());
    assert!(!app.world().resource::<MeshEditState>().moving());
    assert!(
        app.world()
            .resource::<ButtonInput<KeyCode>>()
            .just_pressed(KeyCode::KeyG)
    );
}

#[test]
fn save_cancels_stale_scene_glb_gesture_without_consuming_the_shortcut() {
    use std::sync::Arc;
    use crate::{authoring::source_glbs::{SourceGlbEdits, SourceGlbTarget},
        ui::scene_context_menu::{SceneObjectKey, SceneObjectTarget}};
    use super::native_source::{NativeOrigin, NativeSource};
    let (mut app, root, node) = app();
    enter(&mut app, node);
    request(&mut app, MeshEditAction::Move);
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(app.world().resource::<MeshEditState>().moving());
    let scene_id = app.world().resource::<EditorAuthoringSession>().draft.as_ref().unwrap().scene_id.clone();
    let origin = NativeOrigin::Scene {
        object: SceneObjectTarget { scene_id, revision: 1,
            key: SceneObjectKey::Placement { index: 0, id: "source".into(), mesh: None },
            name: "源模型".into(), hidden: false, locked: false, copyable: true },
        source: SourceGlbTarget { path: "gltf/source.glb".into(), node: None, world: Mat4::IDENTITY },
        edits: SourceGlbEdits::default(), hash: "frozen".into(),
    };
    let source = Arc::new(NativeSource { node: 0, mesh: 0, world: Mat4::IDENTITY,
        editing: Default::default(),
        origin: origin.clone(), primitives: Arc::new(Vec::new()), morph_offsets: None });
    let preview = MeshDraft::new(source.clone(), None);
    {
        let mut state = app.world_mut().resource_mut::<MeshEditState>();
        let movement = state.movement.as_mut().unwrap();
        movement.before = preview.clone();
        movement.preview = preview;
        state.target = Some(EditTarget::Native(NativeTarget { origin, root, node: 0, entity: root,
            world: Mat4::IDENTITY, source: Some(source), pending_commit: None }));
    }
    let before = current(&app).clone();
    press(&mut app, KeyCode::ControlLeft);
    press(&mut app, KeyCode::KeyS);
    app.update(); // 不存在对应的场景源节点画面，保存键必须交回原系统。
    assert!(!app.world().resource::<MeshEditState>().active());
    assert!(!app.world().resource::<SceneEditorState>().save_requested);
    assert!(app.world().resource::<ButtonInput<KeyCode>>().just_pressed(KeyCode::KeyS));
    assert_eq!(current(&app), &before);
}

#[test]
fn toolbar_confirm_uses_last_viewport_preview_and_toolbar_move_binds_first_real_pointer() {
    let (mut app, _, node) = app();
    enter(&mut app, node);
    let before = current(&app).clone();
    // 交互读取本帧工具栏区域。模式栏缓存晚一帧刷新，故意保留上一帧值以检查首次按下。
    let toolbar = app.world_mut().spawn((
        crate::viewport::modes::MeshEditToolbarRoot,
        bevy::ui::RelativeCursorPosition { cursor_over: true, normalized: Some(Vec2::ZERO) },
    )).id();
    request(&mut app, MeshEditAction::Move);
    fixture::step(&mut app, node, Vec2::new(-0.4, -0.4));
    assert!(
        app.world()
            .resource::<MeshEditState>()
            .movement
            .as_ref()
            .unwrap()
            .gesture.start_cursor
            .is_none()
    );
    fixture::step(&mut app, node, Vec2::new(-0.3, -0.3));
    assert!(app.world().resource::<MeshEditState>().movement.as_ref().unwrap().preview.change.is_none());
    app.world_mut().get_mut::<bevy::ui::RelativeCursorPosition>(toolbar).unwrap().cursor_over = false;
    app.world_mut().resource_mut::<ViewportModeState>().pointer_over_controls = true;
    fixture::step(&mut app, node, Vec2::ZERO);
    assert!(app.world().resource::<MeshEditState>().movement.as_ref().unwrap().preview.change.is_none());
    fixture::step(&mut app, node, Vec2::new(0.03, 0.01));
    let preview = preview_mesh(&app);
    assert_ne!(preview.vertices, mesh(&app).vertices);
    app.world_mut().get_mut::<bevy::ui::RelativeCursorPosition>(toolbar).unwrap().cursor_over = true;
    app.world_mut().resource_mut::<ViewportModeState>().pointer_over_controls = false;
    fixture::step(&mut app, node, Vec2::new(-0.4, -0.4));
    assert_eq!(preview_mesh(&app).vertices, preview.vertices);
    request(&mut app, MeshEditAction::Confirm);
    step_until_ready(&mut app, node, Vec2::new(-0.4, -0.4));
    assert_committed(&app, &before, &preview);
}

#[test]
fn moving_edges_and_faces_can_continue_past_a_collapsed_position() {
    for kind in [MeshElementKind::Edge, MeshElementKind::Face] {
        let (mut app, _, node) = app();
        app.world_mut().resource_mut::<SceneEditorState>().orthographic = true;
        enter(&mut app, node);
        let before = current(&app).clone();
        request(&mut app, MeshEditAction::Kind(kind));
        fixture::step(&mut app, node, Vec2::ZERO);
        let mesh = mesh(&app);
        // 原生图元按面角出现顺序编号。选择右上棱或右侧面，避免依赖创建参数的八点顺序。
        let center = Vec3::from_array(before.translation);
        let index = (0..mesh.count(kind)).find(|&index| {
            let points = mesh.selected_vertices(kind, &MeshSelection::single(index));
            points.iter().all(|p| mesh.vertices[p].x > center.x &&
                (kind == MeshElementKind::Face || mesh.vertices[p].y > center.y))
        }).unwrap();
        app.world_mut().resource_mut::<MeshEditState>().selected = MeshSelection::single(index);
        let camera = fixture::camera(&app);
        let selected = mesh.selected_vertices(kind, &MeshSelection::single(index));
        let origin = selection_center(&mesh.vertices, &selected).unwrap();
        let at = |distance| camera.project(origin - Vec3::X * distance).unwrap();
        request(&mut app, MeshEditAction::Move);
        fixture::step(&mut app, node, at(0.0));

        // 原生浮点网格不量化坐标。用真实轴约束和临时吸附确保恰好落在对边上。
        press(&mut app, KeyCode::KeyX);
        press(&mut app, KeyCode::ControlLeft);
        fixture::step(&mut app, node, at(1.0));
        fixture::step(&mut app, node, at(2.0));
        assert!(!app.world().resource::<MeshEditState>().movement.as_ref().unwrap().gesture.valid);
        request(&mut app, MeshEditAction::Confirm);
        fixture::step(&mut app, node, at(2.0));
        assert!(app.world().resource::<MeshEditState>().moving());
        assert_eq!(current(&app), &before);
        assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());

        // 同一手势穿过对面后，允许提交有向体积相消或为负的网格。
        fixture::step(&mut app, node, at(4.0));
        let expected = preview_mesh(&app);
        for index in selected.iter() {
            assert!((expected.vertices[index] - mesh.vertices[index] + Vec3::X * 4.).length() < 0.001);
        }
        request(&mut app, MeshEditAction::Confirm);
        step_until_ready(&mut app, node, at(4.0));
        assert_committed(&app, &before, &expected);
    }
}

#[test]
fn zero_motion_confirm_keeps_parametric_record_revision_and_redo_chain() {
    let (mut app, _, node) = app();
    enter(&mut app, node);
    let before = current(&app).clone();
    let revision = app.world().resource::<EditorAuthoringSession>().revision;
    app.world_mut()
        .resource_mut::<EditorAuthoringSession>()
        .redo
        .push(EditorCommand::PlacementChanged {
            record_index: 0,
            before: before.clone(),
            after: before.clone(),
        });
    request(&mut app, MeshEditAction::Move);
    fixture::step(&mut app, node, Vec2::ZERO);
    request(&mut app, MeshEditAction::Confirm);
    fixture::step(&mut app, node, Vec2::ZERO);
    assert_eq!(current(&app), &before);
    let session = app.world().resource::<EditorAuthoringSession>();
    assert_eq!(session.revision, revision);
    assert!(session.undo.is_empty());
    assert_eq!(session.redo.len(), 1);
    assert!(!app.world().resource::<SceneEditorState>().dirty);
}

#[test]
fn cancelled_mouse_gesture_owns_final_release_until_one_complete_quiet_frame() {
    let (mut app, _, node) = app();
    enter(&mut app, node);
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .press(MouseButton::Right);
    fixture::step(&mut app, node, Vec2::new(0.01, 0.01));
    assert_eq!(app.world().resource::<MeshEditState>().selected_count(), 8);
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .release(MouseButton::Right);
    fixture::step(&mut app, node, Vec2::ZERO);
    request(&mut app, MeshEditAction::Move);
    fixture::step(&mut app, node, Vec2::ZERO);
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .press(MouseButton::Right);
    fixture::step(&mut app, node, Vec2::new(0.03, 0.01));
    assert!(app.world().resource::<MeshEditState>().releasing_mouse());
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .release(MouseButton::Right);
    fixture::step(&mut app, node, Vec2::new(0.03, 0.01));
    assert!(app.world().resource::<MeshEditState>().releasing_mouse());
    fixture::step(&mut app, node, Vec2::new(0.03, 0.01));
    assert!(!app.world().resource::<MeshEditState>().releasing_mouse());
}

#[path = "tool_tests.rs"]
mod tools;

#[path = "workflow_tests.rs"]
mod workflows;

#[path = "interaction_safety_tests.rs"]
mod interaction_safety;

#[path = "text_focus_tests.rs"]
mod text_focus;

#[path = "numeric_release_tests.rs"]
mod numeric_release;

#[path = "precision_tests.rs"]
mod precision;

#[path = "face_pick_clip_tests.rs"]
mod face_pick_clip;

#[path = "preview_ownership_tests.rs"]
mod preview_ownership;

#[test]
fn first_move_checks_the_builtin_asset_before_the_first_candidate() {
    for change in [false, true] {
        let (mut app, root, node) = app();
        enter(&mut app, node);
        let before = current(&app).clone();
        request(&mut app, MeshEditAction::Kind(MeshElementKind::Face));
        fixture::step(&mut app, node, Vec2::ZERO);
        app.world_mut().resource_mut::<MeshEditState>().selected = (1 << 1).into();
        press(&mut app, KeyCode::KeyG);
        fixture::step(&mut app, node, Vec2::ZERO);
        assert!(app.world().resource::<MeshEditState>().moving());
        let primitive = app.world().get::<Children>(root).unwrap().iter().find(|&e|
            app.world().get::<feathrise_scene::ScenePlacementPrimitiveVisual>(e).is_some()).unwrap();
        let handle = app.world().get::<Mesh3d>(primitive).unwrap().0.clone();
        {
            let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
            let mut mesh = meshes.get_mut(&handle).unwrap();
            let Some(bevy::mesh::VertexAttributeValues::Float32x3(points)) =
                mesh.attribute_mut(Mesh::ATTRIBUTE_POSITION) else { panic!() };
            points[0][0] += if change { 5.0 } else { 0.0 };
        }
        let cursor = Vec2::new(0.025, 0.0);
        press(&mut app, KeyCode::KeyX);
        fixture::step(&mut app, node, cursor);
        assert_eq!(current(&app), &before);
        press(&mut app, KeyCode::Enter);
        step_until_ready(&mut app, node, cursor);
        assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), usize::from(!change),
            "原值重写应允许确认，真实改动必须拒收。{}", app.world().resource::<SceneEditorState>().status);
        if change { assert_eq!(current(&app), &before); }
    }
}
