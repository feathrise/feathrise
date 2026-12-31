//! 新建模入口走正式输入、幽灵预览与单次历史；测试不伪造内部movement或直接调用拓扑算法。

use super::*;
use bevy::ui::RelativeCursorPosition;

#[path = "modeling_workflow_tests.rs"]
mod modeling;
#[path = "object_workflow_tests.rs"]
mod objects;

fn ortho_app() -> (App, Entity, Entity) {
    let (mut app,root,node) = app(); app.world_mut().resource_mut::<SceneEditorState>().orthographic = true;
    (app,root,node)
}

fn mouse(app: &mut App, down: bool) {
    let mut input = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
    if down { input.press(MouseButton::Left); } else { input.release(MouseButton::Left); }
}

fn selection(app: &mut App, node: Entity, kind: MeshElementKind, selected: u128) {
    request(app,MeshEditAction::Kind(kind)); fixture::step(app,node,Vec2::ZERO);
    app.world_mut().resource_mut::<MeshEditState>().selected = (selected).into();
}

// 用已有文档作重做栈哨兵，验证未生效的工具不会清空历史。
pub(super) fn seed_redo(app: &mut App) {
    let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
    let edits = session.draft.as_ref().unwrap().source_glb_edits.clone();
    session.redo.push(EditorCommand::SourceGlbsChanged {
        before: edits.clone(), after: edits, bytes: 0, sources: default(),
    });
}

fn outer_face(app: &App, axis: Vec3) -> usize {
    let mesh = mesh(app);
    let offset = |i| mesh.center(MeshElementKind::Face, i).dot(axis);
    (0..mesh.faces().len()).max_by(|&a, &b| offset(a).total_cmp(&offset(b))).unwrap()
}

#[test]
fn new_edit_replaces_redo_before_and_after_scene_conversion() {
    for steps in [1, 2] {
        let (mut app, _, node) = app();
        enter(&mut app, node);
        let translate = |app: &mut App, offset| {
            app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
            run_mesh_action(app, node, MeshEditAction::SelectAll);
            let end = Vec2::new(offset, 0.);
            for (key, cursor) in [(KeyCode::KeyG, Vec2::ZERO), (KeyCode::KeyX, end), (KeyCode::Enter, end)] {
                press(app, key);
                fixture::step(app, node, cursor);
            }
            step_until_ready(app, node, end);
            app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
        };
        for n in 1..=steps {
            translate(&mut app, 0.025 * n as f32);
            assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), n);
        }
        // 一笔退回内置配方，两笔则仍是原生场景节点。之后的空移动必须保留真正的重做记录。
        install_history(&mut app);
        app.world_mut().resource_mut::<SceneEditorState>().undo_requested = true;
        crate::authoring::drive_undo_redo_to_completion(&mut app);
        step_until_ready(&mut app, node, Vec2::ZERO);
        assert_eq!(app.world().resource::<EditorAuthoringSession>().redo.len(), 1);
        translate(&mut app, 0.);
        assert_eq!(app.world().resource::<EditorAuthoringSession>().redo.len(), 1, "空操作不能截断历史");
        translate(&mut app, -0.04);
        let session = app.world().resource::<EditorAuthoringSession>();
        assert_eq!(session.undo.len(), steps, "{}", app.world().resource::<SceneEditorState>().status);
        assert!(session.redo.is_empty(), "第 {steps} 笔采用了新分支，旧重做不能再覆盖它");
    }
}

#[test]
fn selected_quad_retopology_preserves_the_boundary_and_commits_once() {
    let (mut app, _, node) = ortho_app();
    enter(&mut app, node);
    selection(&mut app, node, MeshElementKind::Face, 1);
    let before = current(&app).clone();
    let original = mesh(&app);
    preview_shape(&mut app, node, ShapeEdit::Retopologize);
    let draft = preview_mesh(&app);
    assert_eq!((draft.vertices.len(), draft.faces().len()), (10, 11));
    assert!(original.vertices.iter().all(|p| draft.vertices.contains(p)), "重拓扑应保留全部原边界点");
    run_mesh_action(&mut app, node, MeshEditAction::Confirm);
    assert_committed(&app, &before, &draft);
}

#[test]
fn surface_tools_check_the_final_triangles_without_blocking_free_movement() {
    let (mut app, _, node) = ortho_app();
    enter_empty(&mut app, node);
    let original = mesh(&app);
    let corner = super::tools::select_corner(&mut app);
    let pivot = original.vertices[corner];
    let camera = fixture::camera(&app);
    request(&mut app, MeshEditAction::Move);
    fixture::step(&mut app, node, camera.project(pivot).unwrap());
    // 同一顶点在普通变换中可以穿过对端，依赖当前表面方向的雕刻和滑移不能沿翻转的面继续。
    for (distance, valid) in [(-0.25, true), (-2.5, false)] {
        let target = pivot + Vec3::X * distance;
        step_until_ready(&mut app, node, camera.project(target).unwrap());
        let result = preview_mesh(&app);
        assert!(result.vertices[corner].abs_diff_eq(target, 0.001));
        let validate = feathrise_editor_mesh::OPERATIONS.brush.validate_displacement;
        assert_eq!(validate(&original, &result, &Default::default()).is_ok(), valid);
    }
}

#[test]
fn sculpt_drag_uses_visible_mask_cancels_and_commits_once_on_release() {
    use std::time::{Instant, Duration};
    let (mut app, _, node) = ortho_app();
    enter(&mut app, node);
    let before = current(&app).clone();
    let original = mesh(&app);
    let points = &original.vertices;
    let camera = fixture::camera(&app);
    let chosen = points.iter().position(|&p| original.visible(*camera, p)).unwrap();
    let start = camera.project(points[chosen]).unwrap() * 0.95;
    selection(&mut app, node, MeshElementKind::Vertex, 1 << chosen);
    for action in [SculptAction::Toggle, SculptAction::Mask, SculptAction::Radius(true), SculptAction::Strength(true)] {
        request(&mut app, MeshEditAction::Sculpt(action));
        fixture::step(&mut app, node, start);
    }
    for cancel in [true, false] {
        fixture::step(&mut app, node, start);
        mouse(&mut app, true);
        fixture::step(&mut app, node, start);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            fixture::step(&mut app, node, start);
            if app.world().resource::<MeshEditState>().movement.as_ref().is_some_and(|m| m.gesture.valid) { break; }
            assert!(Instant::now() < deadline, "{}", app.world().resource::<SceneEditorState>().status);
            std::thread::yield_now();
        }
        let draft = preview_mesh(&app);
        for (i, point) in points.iter().enumerate() {
            assert_eq!(*point != draft.vertices[i], i == chosen);
        }
        assert_eq!(current(&app), &before);
        if cancel { request(&mut app, MeshEditAction::Cancel); }
        mouse(&mut app, false);
        step_until_ready(&mut app, node, start);
        if cancel {
            assert_eq!(current(&app), &before);
            assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
        } else {
            assert_committed(&app, &before, &draft);
            assert_eq!(app.world().resource::<MeshEditState>().selected_count(), 1);
        }
    }
}

#[test]
fn sculpt_grab_commits_the_release_point_even_if_a_segment_is_still_running() {
    let (mut app, _, node) = ortho_app();
    enter(&mut app, node);
    let before = current(&app).clone();
    let original = mesh(&app);
    let points = &original.vertices;
    let camera = fixture::camera(&app);
    let index = points.iter().position(|&p| original.visible(*camera, p)).unwrap();
    let projected = camera.project(points[index]).unwrap();
    let start = projected * 0.95;
    let delta = Vec2::new(3.0, 0.0) / (camera.size * camera.inverse_scale);
    selection(&mut app, node, MeshElementKind::Vertex, 1 << index);
    for action in [SculptAction::Toggle, SculptAction::Mask, SculptAction::Tip(SculptTip::Grab)] {
        request(&mut app, MeshEditAction::Sculpt(action));
        fixture::step(&mut app, node, start);
    }
    fixture::step(&mut app, node, start);
    mouse(&mut app, true);
    fixture::step(&mut app, node, start);
    fixture::step(&mut app, node, start - delta);
    mouse(&mut app, false);
    fixture::step(&mut app, node, start + delta);
    // 松手后继续向反方向移动。迟到的指针不能替换释放时冻结的终点。
    step_until_ready(&mut app, node, start - 2.0 * delta);
    let after = mesh(&app);
    assert_committed(&app, &before, &after);
    let point = camera.project(after.vertices[index]).unwrap();
    assert!((point - projected).dot(delta) > 0.0, "必须采用释放时的正向位移");
}

#[test]
fn modal_s_scales_only_selected_shared_points_and_cancel_then_commit_has_one_history() {
    let (mut app,_,node) = ortho_app(); enter(&mut app,node);
    let original = mesh(&app);
    let face = outer_face(&app, Vec3::Y);
    selection(&mut app, node, MeshElementKind::Face, 1 << face);
    let before = current(&app).clone();
    let mask = original.selected_vertices(MeshElementKind::Face, &MeshSelection::single(face));
    assert_eq!(mask.len(), 4);
    let pivot = original.center(MeshElementKind::Face, face);
    let camera = fixture::camera(&app);
    let start = camera.project(pivot+Vec3::X*0.7).unwrap();
    let end = camera.project(pivot+Vec3::X*0.85).unwrap();
    press(&mut app,KeyCode::KeyS);
    fixture::step(&mut app,node,start);
    step_until_ready(&mut app,node,end);
    let candidate = preview_mesh(&app);
    for (i, point) in original.vertices.iter().enumerate() {
        if mask.contains(i) { assert!(candidate.vertices[i].distance(*point) > 0.01); }
        else { assert_eq!(candidate.vertices[i], *point); }
    }
    assert_eq!(current(&app),&before); assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
    request(&mut app,MeshEditAction::Cancel); step_until_ready(&mut app,node,end);
    assert_eq!(current(&app),&before); assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
    request(&mut app,MeshEditAction::Scale); fixture::step(&mut app,node,start); step_until_ready(&mut app,node,end);
    assert_eq!(preview_mesh(&app).vertices, candidate.vertices);
    request(&mut app,MeshEditAction::Confirm); step_until_ready(&mut app,node,end);
    assert_committed(&app,&before,&candidate); fixture::step(&mut app,node,end);
    assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(),1);
}

#[test]
fn point_mode_rejects_scale_tool_and_shortcut_without_history() {
    let (mut app,_,node) = ortho_app(); enter(&mut app,node);
    request(&mut app, MeshEditAction::SelectAll);
    fixture::step(&mut app, node, Vec2::ZERO);
    let before = current(&app).clone(); let revision = app.world().resource::<EditorAuthoringSession>().revision;
    seed_redo(&mut app);
    let origin = mesh(&app).vertices[7]; let camera = fixture::camera(&app);
    let start = camera.project(origin+Vec3::X*0.5).unwrap(); let end = camera.project(origin+Vec3::X*0.8).unwrap();
    use crate::viewport::modes::ViewportMode;
    for action in [MeshEditAction::Tool(ViewportMode::Scale), MeshEditAction::Scale] {
        request(&mut app, action);
        fixture::step(&mut app, node, start);
        assert!(!app.world().resource::<MeshEditState>().moving());
        assert_eq!(app.world().resource::<MeshEditState>().tool, ViewportMode::Select);
    }
    press(&mut app, KeyCode::KeyS);
    fixture::step(&mut app, node, end);
    assert!(!app.world().resource::<MeshEditState>().moving());
    assert_eq!(current(&app),&before); let session = app.world().resource::<EditorAuthoringSession>();
    assert_eq!(session.revision,revision); assert!(session.undo.is_empty()); assert_eq!(session.redo.len(),1);
    assert!(matches!(current(&app).asset_target,ScenePlacementAssetTarget::Cuboid{..}));
}

#[test]
fn b_box_selects_visible_elements_without_history_and_escape_or_outside_release_restores_selection() {
    for ending in 0..3 {
        let (mut app,_,node) = ortho_app(); enter(&mut app,node);
        let before = current(&app).clone(); app.world_mut().resource_mut::<MeshEditState>().selected = (1<<7).into();
        let camera = fixture::camera(&app);
        let original = mesh(&app);
        let vertices = &original.vertices;
        let projected = vertices.iter().map(|point| camera.project(*point).unwrap()).collect::<Vec<_>>();
        let start = projected.iter().copied().fold(Vec2::splat(f32::INFINITY),Vec2::min)-Vec2::splat(0.01);
        let end = projected.iter().copied().fold(Vec2::splat(f32::NEG_INFINITY),Vec2::max)+Vec2::splat(0.01);
        press(&mut app,KeyCode::KeyB); fixture::step(&mut app,node,start);
        assert!(app.world().resource::<MeshEditState>().boxing()); mouse(&mut app,true); fixture::step(&mut app,node,start);
        fixture::step(&mut app,node,end); assert_eq!(current(&app),&before);
        if ending == 1 { request(&mut app,MeshEditAction::Cancel); }
        if ending == 2 { app.world_mut().entity_mut(node).get_mut::<RelativeCursorPosition>().unwrap().cursor_over = false; }
        mouse(&mut app,false); step_until_ready(&mut app,node,end);
        let state = app.world().resource::<MeshEditState>(); assert!(!state.boxing());
        if ending == 0 {
            let expected: MeshSelection = vertices.iter().enumerate()
                .filter_map(|(i,&point)| original.visible(*camera, point).then_some(i)).collect();
            assert_eq!(state.selected,expected); assert_eq!(state.selected.len(),4);
        } else { assert_eq!(state.selected,1<<7); }
        assert_eq!(current(&app),&before); assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
        assert!(!app.world().resource::<SceneEditorState>().dirty);
    }
}

pub(super) fn install_history(app: &mut App) {
    use crate::authoring::*;
    app.insert_resource(EditorPreviewAssets {
        portal_base_mesh:default(),portal_arrow_head_mesh:default(),portal_arrow_shaft_mesh:default(),
        portal_edge_beam_mesh:default(),portal_edge_ring_mesh:default(),portal_base_material:default(),
        portal_arrow_material:default(),portal_edge_beam_material:default(),portal_edge_ring_material:default(),portal_label_font:default(),
    }).init_resource::<courtyards::CourtyardAuthoringState>()
        .init_resource::<GlobalEnvironmentAuthoringState>().init_resource::<WaterMaskMaterializeTask>()
        .init_resource::<crate::authoring::surface_layer_edit::SurfaceLayerEditTask>()
        .init_resource::<SurfaceBrushStroke>().init_resource::<WaterBrushStroke>()
        .init_resource::<crate::ui::placement_instances::PlacementInstanceIndex>().init_resource::<WaterFileHandoff>();
}

#[test]
fn e_extrusion_preview_isolated_then_commits_serializes_and_real_undo_restores_original() {
    let (mut app, _, node) = ortho_app();
    enter(&mut app, node);
    let face = outer_face(&app, Vec3::X);
    selection(&mut app, node, MeshElementKind::Face, 1 << face);
    let before = current(&app).clone();
    let origin = mesh(&app).center(MeshElementKind::Face, face);
    let camera = fixture::camera(&app);
    let start = camera.project(origin).unwrap(); let end = camera.project(origin+Vec3::X*0.25).unwrap();
    press(&mut app,KeyCode::KeyE); fixture::step(&mut app,node,start); step_until_ready(&mut app,node,end);
    let candidate = preview_mesh(&app);
    assert_eq!((candidate.vertices.len(),candidate.faces().len()),(12,10)); assert_eq!(current(&app),&before);
    assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
    request(&mut app,MeshEditAction::Confirm);
    step_until_ready(&mut app,node,end);
    assert_committed(&app,&before,&candidate);
    let decoded: ScenePlacementRecord = serde_json::from_str(&serde_json::to_string(current(&app)).unwrap()).unwrap();
    assert_eq!(&decoded, current(&app));
    install_history(&mut app);
    app.world_mut().resource_mut::<SceneEditorState>().undo_requested = true;
    crate::authoring::drive_undo_redo_to_completion(&mut app);
    // 此处只撤销了作者记录，尚未运行下一帧的实例解析，禁止用记录中的局部姿态派发读取。
    let edit = app.world().resource::<MeshEditState>();
    assert!(matches!(&edit.target, Some(EditTarget::Scene(SceneTarget { binding: SceneBinding::Builtin(None), .. }))));
    assert!(edit.world_mesh.is_none() && edit.jobs.waiting().is_none());
    step_until_ready(&mut app, node, end);
    let edit = app.world().resource::<MeshEditState>();
    assert!(edit.input_ready());
    let root = edit.placement_surface_root().unwrap();
    assert_eq!(edit.projection_base().unwrap().world, app.world().get::<GlobalTransform>(root).unwrap().to_matrix());
    assert_eq!(edit.kind, MeshElementKind::Face);
    assert!(edit.selected.is_empty(), "拓扑已变时不能套用挤出后的顶面编号");
    assert_eq!(edit.mesh_counts(), Some([8, 12, 6]));
    assert_eq!(current(&app),&before); assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
    assert_eq!(app.world().resource::<EditorAuthoringSession>().redo.len(),1);
}

#[test]
fn knife_missing_the_cube_preserves_the_seed_edge_and_history() {
    let (mut app, _, node) = ortho_app();
    enter(&mut app, node);
    selection(&mut app, node, MeshElementKind::Edge, 1);
    let before = current(&app).clone();
    let camera = fixture::camera(&app);
    let outside = Vec3::from_array(before.translation) + Vec3::X * 1.5;
    request(&mut app, MeshEditAction::Knife);
    fixture::step(&mut app, node, camera.project(outside - Vec3::Y).unwrap());
    let end = camera.project(outside + Vec3::Y).unwrap();
    step_until_ready(&mut app, node, end);
    let candidate = preview_mesh(&app);
    assert_eq!(candidate.vertices, mesh(&app).vertices);
    assert_eq!(candidate.faces(), mesh(&app).faces());
    request(&mut app, MeshEditAction::Confirm);
    step_until_ready(&mut app, node, end);
    let state = app.world().resource::<MeshEditState>();
    assert!(!state.moving());
    assert_eq!((state.kind, &state.selected), (MeshElementKind::Edge, &MeshSelection::single(0)));
    assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
}

#[test]
fn repairing_an_inside_out_mesh_in_edge_mode_keeps_the_same_endpoints() {
    let (mut app, _, node) = ortho_app();
    enter(&mut app, node);
    selection(&mut app, node, MeshElementKind::Face, (1 << 6) - 1);
    preview_shape(&mut app, node, ShapeEdit::FlipNormals);
    run_mesh_action(&mut app, node, MeshEditAction::Confirm);
    selection(&mut app, node, MeshElementKind::Edge, 1);
    let edge = |app: &App| {
        let state = app.world().resource::<MeshEditState>();
        assert_eq!(state.selected_count(), 1);
        let current = mesh(app);
        let pair = current.edges()[state.selected.iter().next().unwrap()];
        pair.map(|i| current.vertices[i])
    };
    let before = edge(&app);
    preview_shape(&mut app, node, ShapeEdit::RecalculateNormals);
    run_mesh_action(&mut app, node, MeshEditAction::Confirm);
    let after = edge(&app);
    assert!(before == after || before == [after[1], after[0]]);
    assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 2);
}

#[test]
fn mirrored_faces_can_exchange_positions_in_one_move() {
    let (mut app, _, node) = ortho_app();
    enter(&mut app, node);
    let original = mesh(&app);
    let face = outer_face(&app, Vec3::X);
    selection(&mut app, node, MeshElementKind::Face, 1 << face);
    run_mesh_action(&mut app, node, MeshEditAction::ToggleSymmetry);
    let before = current(&app).clone();
    let center = Vec3::from_array(before.translation);
    let camera = fixture::camera(&app);
    request(&mut app, MeshEditAction::Move);
    fixture::step(&mut app, node, camera.project(center + Vec3::X).unwrap());
    let end = camera.project(center - Vec3::X).unwrap();
    step_until_ready(&mut app, node, end);
    let candidate = preview_mesh(&app);
    for (&old, new) in original.vertices.iter().zip(&candidate.vertices) {
        let expected = Vec3::new(center.x * 2.0 - old.x, old.y, old.z);
        assert!(new.abs_diff_eq(expected, 1e-5));
    }
    request(&mut app, MeshEditAction::Confirm);
    step_until_ready(&mut app, node, end);
    assert_committed(&app, &before, &candidate);
}

#[test]
fn each_modeling_action_uses_real_preview_confirm_and_one_history() {
    for (action,kind,mask) in [
        (MeshEditAction::Inset,MeshElementKind::Face,1<<3),
        (MeshEditAction::Bevel,MeshElementKind::Edge,1),
        (MeshEditAction::LoopCut,MeshElementKind::Edge,1),
        (MeshEditAction::Knife,MeshElementKind::Face,1<<4),
        (MeshEditAction::Subdivide,MeshElementKind::Face,(1<<6)-1),
    ] {
        let (mut app,_,node) = ortho_app(); enter(&mut app,node); selection(&mut app,node,kind,mask);
        let before = current(&app).clone(); let center = Vec3::from_array(before.translation); let camera = fixture::camera(&app);
        let start = camera.project(center-Vec3::Y*1.5).unwrap();
        let end = if action == MeshEditAction::Knife { camera.project(center+Vec3::Y*1.5).unwrap() } else {start};
        let original = mesh(&app);
        request(&mut app,action); fixture::step(&mut app,node,start); step_until_ready(&mut app,node,end);
        let candidate = preview_mesh(&app);
        assert!(candidate.faces() != original.faces() || candidate.vertices != original.vertices, "{action:?}必须生成实际拓扑");
        assert_eq!(current(&app),&before); assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
        let state = app.world().resource::<MeshEditState>();
        let (result_kind, selected) = state.display_selection();
        let selected = selected.clone();
        assert_eq!(state.selected_count(), selected.len(), "{action:?} 选区数量应与视口一致");
        let expected_kind = if matches!(action, MeshEditAction::Bevel | MeshEditAction::Knife) { MeshElementKind::Face } else { kind };
        assert_eq!(state.display_kind(), expected_kind);
        if action == MeshEditAction::Inset { assert_eq!(selected, mask); }
        request(&mut app,MeshEditAction::Confirm);
        step_until_ready(&mut app,node,end);
        assert_committed(&app,&before,&candidate);
        let state = app.world().resource::<MeshEditState>();
        assert_eq!((state.kind, &state.selected), (result_kind, &selected), "{action:?} 确认应采用预览高亮的元素");
    }
}
