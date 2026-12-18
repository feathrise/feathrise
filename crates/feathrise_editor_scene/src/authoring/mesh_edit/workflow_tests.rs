//! 新建模入口走正式输入、幽灵预览与单次历史；测试不伪造内部movement或直接调用拓扑算法。

use super::*;
use bevy::{ecs::system::RunSystemOnce, ui::RelativeCursorPosition};

#[path = "modeling_workflow_tests.rs"]
mod modeling;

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

fn preview(app: &App) -> ScenePlacementRecord {
    let movement = app.world().resource::<MeshEditState>().movement.as_ref().expect("正式动作应进入预览");
    assert!(movement.valid,"{}",app.world().resource::<SceneEditorState>().status);
    movement.preview.scene().unwrap().clone()
}

fn assert_one_commit(app: &App, before: &ScenePlacementRecord, after: &ScenePlacementRecord) {
    assert_eq!(current(app),after); let session = app.world().resource::<EditorAuthoringSession>();
    assert_eq!(session.undo.len(),1);
    assert!(matches!(&session.undo[0],EditorCommand::PlacementChanged { before:old,after:new,.. } if old==before && new==after));
    let mut restored = after.clone(); restored.asset_target = before.asset_target.clone();
    assert_eq!(&restored,before,"元素操作只改本地几何，实例姿态及其他作者字段保持");
    assert!(!app.world().resource::<MeshEditState>().moving());
}

#[test]
fn selected_quad_retopology_preserves_the_boundary_and_commits_once() {
    let (mut app, _, node) = ortho_app();
    enter(&mut app, node);
    selection(&mut app, node, MeshElementKind::Face, 1);
    let before = current(&app).clone();
    preview_shape(&mut app, node, ShapeEdit::Retopologize);
    let draft = preview(&app);
    let geometry = draft.asset_target.editable_geometry().unwrap();
    assert_eq!((geometry.vertex_count(), geometry.face_count()), (10, 11));
    assert_eq!(&geometry.vertices()[..8], before.asset_target.editable_geometry().unwrap().vertices());
    request(&mut app, MeshEditAction::Confirm);
    fixture::step(&mut app, node, Vec2::ZERO);
    assert_one_commit(&app, &before, &draft);
}

#[test]
fn surface_tools_check_the_final_triangles_without_blocking_free_movement() {
    let (app, _, _) = ortho_app();
    let before = current(&app);
    let original = world_mesh(before).unwrap();
    // 同一顶点在普通变换中可以穿过对端，依赖当前表面方向的雕刻和滑移不能沿翻转的面继续。
    for (distance, valid) in [(-0.25, true), (-2.5, false)] {
        let record = translated_record(before, &MeshSelection::single(7), Vec3::X * distance).unwrap();
        let result = world_mesh(&record).unwrap();
        assert_eq!(super::super::sculpt::validate_displacement(&original, &result).is_ok(), valid);
    }
}

#[test]
fn sculpt_drag_uses_visible_mask_cancels_and_commits_once_on_release() {
    use std::time::{Instant, Duration};
    let (mut app, _, node) = ortho_app();
    enter(&mut app, node);
    let before = current(&app).clone();
    let points = world_vertices(&before).unwrap();
    let camera = fixture::camera(&app);
    let chosen = points.iter().position(|&p| visible_point(camera, p, &points)).unwrap();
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
            if app.world().resource::<MeshEditState>().movement.as_ref().is_some_and(|m| m.valid) { break; }
            assert!(Instant::now() < deadline, "{}", app.world().resource::<SceneEditorState>().status);
            std::thread::yield_now();
        }
        let draft = preview(&app);
        let changed = world_vertices(&draft).unwrap();
        for i in 0..8 { assert_eq!(points[i] != changed[i], i == chosen); }
        assert_eq!(current(&app), &before);
        if cancel { request(&mut app, MeshEditAction::Cancel); }
        mouse(&mut app, false);
        fixture::step(&mut app, node, start);
        if cancel {
            assert_eq!(current(&app), &before);
            assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
        } else {
            assert_one_commit(&app, &before, &draft);
            assert_eq!(app.world().resource::<MeshEditState>().selected_count(), 1);
        }
    }
}

#[test]
fn sculpt_grab_commits_the_release_point_even_if_a_segment_is_still_running() {
    use std::time::{Duration, Instant};
    let (mut app, _, node) = ortho_app();
    enter(&mut app, node);
    let before = current(&app).clone();
    let points = world_vertices(&before).unwrap();
    let camera = fixture::camera(&app);
    let index = points.iter().position(|&p| visible_point(camera, p, &points)).unwrap();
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
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.world().resource::<MeshEditState>().moving() {
        // 松手后继续向反方向移动。迟到的指针不能替换释放时冻结的终点。
        fixture::step(&mut app, node, start - 2.0 * delta);
        assert!(Instant::now() < deadline, "{}", app.world().resource::<SceneEditorState>().status);
        std::thread::yield_now();
    }
    let after = current(&app);
    assert_one_commit(&app, &before, after);
    let point = camera.project(world_vertices(after).unwrap()[index]).unwrap();
    assert!((point - projected).dot(delta) > 0.0, "必须采用释放时的正向位移");
}

#[test]
fn modal_s_scales_only_selected_shared_points_and_cancel_then_commit_has_one_history() {
    let (mut app,_,node) = ortho_app(); enter(&mut app,node);
    let face = (0..6).find(|&i| element_vertices(MeshElementKind::Face, i) == 0b11001100).unwrap();
    selection(&mut app, node, MeshElementKind::Face, 1 << face);
    let before = current(&app).clone(); let old = world_vertices(&before).unwrap();
    let pivot = selection_center(&old,&0b11001100.into()).unwrap(); let camera = fixture::camera(&app);
    let start = camera.project(pivot+Vec3::X*0.7).unwrap(); let end = camera.project(pivot+Vec3::X*0.85).unwrap();
    press(&mut app,KeyCode::KeyS); fixture::step(&mut app,node,start); fixture::step(&mut app,node,end);
    let candidate = preview(&app); assert_ne!(candidate.asset_target,before.asset_target);
    let scaled = world_vertices(&candidate).unwrap();
    for index in [0,1,4,5] { assert_eq!(scaled[index],old[index]); }
    for index in [2,3,6,7] { assert!(scaled[index].distance(old[index])>0.01); }
    assert_eq!(current(&app),&before); assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
    request(&mut app,MeshEditAction::Cancel); fixture::step(&mut app,node,end);
    assert_eq!(current(&app),&before); assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
    request(&mut app,MeshEditAction::Scale); fixture::step(&mut app,node,start); fixture::step(&mut app,node,end);
    let candidate = preview(&app); request(&mut app,MeshEditAction::Confirm); fixture::step(&mut app,node,end);
    assert_one_commit(&app,&before,&candidate); fixture::step(&mut app,node,end);
    assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(),1);
}

#[test]
fn point_mode_rejects_scale_tool_and_shortcut_without_history() {
    let (mut app,_,node) = ortho_app(); enter(&mut app,node);
    request(&mut app, MeshEditAction::SelectAll);
    fixture::step(&mut app, node, Vec2::ZERO);
    let before = current(&app).clone(); let revision = app.world().resource::<EditorAuthoringSession>().revision;
    app.world_mut().resource_mut::<EditorAuthoringSession>().redo.push(EditorCommand::PlacementChanged {record_index:0,before:before.clone(),after:before.clone()});
    let origin = world_vertices(&before).unwrap()[7]; let camera = fixture::camera(&app);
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
        let camera = fixture::camera(&app); let vertices = world_vertices(&before).unwrap();
        let projected = vertices.iter().map(|point| camera.project(*point).unwrap()).collect::<Vec<_>>();
        let start = projected.iter().copied().fold(Vec2::splat(f32::INFINITY),Vec2::min)-Vec2::splat(0.01);
        let end = projected.iter().copied().fold(Vec2::splat(f32::NEG_INFINITY),Vec2::max)+Vec2::splat(0.01);
        press(&mut app,KeyCode::KeyB); fixture::step(&mut app,node,start);
        assert!(app.world().resource::<MeshEditState>().boxing()); mouse(&mut app,true); fixture::step(&mut app,node,start);
        fixture::step(&mut app,node,end); assert_eq!(current(&app),&before);
        if ending == 1 { request(&mut app,MeshEditAction::Cancel); }
        if ending == 2 { app.world_mut().entity_mut(node).get_mut::<RelativeCursorPosition>().unwrap().cursor_over = false; }
        mouse(&mut app,false); fixture::step(&mut app,node,end);
        let state = app.world().resource::<MeshEditState>(); assert!(!state.boxing());
        if ending == 0 {
            let expected = vertices.iter().enumerate().filter(|(_,point)| visible_point(camera,**point,&vertices)).fold(0u128,|mask,(index,_)|mask|(1<<index));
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
        .init_resource::<crate::ui::placement_water::PlacementInstanceIndex>().init_resource::<WaterFileHandoff>();
}

#[test]
fn e_extrusion_preview_isolated_then_commits_serializes_and_real_undo_restores_original() {
    let (mut app,_,node) = ortho_app(); enter(&mut app,node); selection(&mut app,node,MeshElementKind::Face,1<<1);
    let before = current(&app).clone(); let vertices = world_vertices(&before).unwrap();
    let origin = selection_center(&vertices,&u128::from(element_vertices(MeshElementKind::Face,1)).into()).unwrap(); let camera = fixture::camera(&app);
    let start = camera.project(origin).unwrap(); let end = camera.project(origin+Vec3::X*0.25).unwrap();
    press(&mut app,KeyCode::KeyE); fixture::step(&mut app,node,start); fixture::step(&mut app,node,end);
    let candidate = preview(&app); let geometry = candidate.asset_target.editable_geometry().unwrap();
    assert_eq!((geometry.vertex_count(),geometry.face_count()),(12,10)); assert_eq!(current(&app),&before);
    assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
    request(&mut app,MeshEditAction::Confirm); fixture::step(&mut app,node,end); assert_one_commit(&app,&before,&candidate);
    let decoded: ScenePlacementRecord = serde_json::from_str(&serde_json::to_string(current(&app)).unwrap()).unwrap(); assert_eq!(decoded,candidate);
    install_history(&mut app);
    app.world_mut().resource_mut::<SceneEditorState>().undo_requested = true;
    app.world_mut().run_system_once(crate::authoring::apply_undo_redo).unwrap();
    step_until_ready(&mut app, node, end);
    let edit = app.world().resource::<MeshEditState>();
    assert!(edit.input_ready());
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
    fixture::step(&mut app, node, end);
    assert_eq!(preview(&app), before);
    request(&mut app, MeshEditAction::Confirm);
    fixture::step(&mut app, node, end);
    let state = app.world().resource::<MeshEditState>();
    assert!(!state.moving());
    assert_eq!((state.kind, &state.selected), (MeshElementKind::Edge, &MeshSelection::single(0)));
    assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
}

#[test]
fn repairing_an_inside_out_recipe_in_edge_mode_keeps_the_same_endpoints() {
    let (mut app, _, node) = ortho_app();
    enter(&mut app, node);
    selection(&mut app, node, MeshElementKind::Face, (1 << 6) - 1);
    preview_shape(&mut app, node, ShapeEdit::FlipNormals);
    run_mesh_action(&mut app, node, MeshEditAction::Confirm);
    selection(&mut app, node, MeshElementKind::Edge, 1);
    let edge = |app: &App| {
        let state = app.world().resource::<MeshEditState>();
        assert_eq!(state.selected_count(), 1);
        let mut pair = state.world_mesh.as_ref().unwrap().edges()[state.selected.iter().next().unwrap()];
        pair.sort_unstable();
        pair
    };
    let before = edge(&app);
    preview_shape(&mut app, node, ShapeEdit::RecalculateNormals);
    run_mesh_action(&mut app, node, MeshEditAction::Confirm);
    assert_eq!(edge(&app), before);
    assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 2);
}

#[test]
fn mirrored_faces_can_exchange_positions_in_one_move() {
    let (mut app, _, node) = ortho_app();
    enter(&mut app, node);
    selection(&mut app, node, MeshElementKind::Face, 1 << 1);
    run_mesh_action(&mut app, node, MeshEditAction::ToggleSymmetry);
    let before = current(&app).clone();
    let center = Vec3::from_array(before.translation);
    let camera = fixture::camera(&app);
    request(&mut app, MeshEditAction::Move);
    fixture::step(&mut app, node, camera.project(center + Vec3::X).unwrap());
    let end = camera.project(center - Vec3::X).unwrap();
    step_until_ready(&mut app, node, end);
    let candidate = preview(&app);
    let expected = before.asset_target.editable_vertices_half_mm().unwrap().map(|[x, y, z]| [-x, y, z]);
    assert_eq!(candidate.asset_target.editable_vertices_half_mm(), Some(expected));
    request(&mut app, MeshEditAction::Confirm);
    fixture::step(&mut app, node, end);
    assert_one_commit(&app, &before, &candidate);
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
        request(&mut app,action); fixture::step(&mut app,node,start); fixture::step(&mut app,node,end);
        let candidate = preview(&app); assert_ne!(candidate,before,"{action:?}必须生成实际拓扑");
        assert_eq!(current(&app),&before); assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
        let state = app.world().resource::<MeshEditState>();
        let (result_kind, selected) = state.display_selection();
        let selected = selected.clone();
        assert_eq!(state.selected_count(), selected.len(), "{action:?} 选区数量应与视口一致");
        let expected_kind = if matches!(action, MeshEditAction::Bevel | MeshEditAction::Knife) { MeshElementKind::Face } else { kind };
        assert_eq!(state.display_kind(), expected_kind);
        if action == MeshEditAction::Inset { assert_eq!(selected, mask); }
        candidate.asset_target.validate().unwrap(); request(&mut app,MeshEditAction::Confirm); fixture::step(&mut app,node,end);
        assert_one_commit(&app,&before,&candidate);
        let state = app.world().resource::<MeshEditState>();
        assert_eq!((state.kind, &state.selected), (result_kind, &selected), "{action:?} 确认应采用预览高亮的元素");
    }
}
