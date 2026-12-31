//! 真实菜单、主场景目录和历史的联合回归。保存候选由生产写入器生成，再用 SDK 重读。
use super::*;
use crate::authoring::save::batch::{MainGlbDraft, prepare_main_glb_write};
use crate::ui::gltf_browser::EditorGltfBrowserState;
use crate::ui::asset_preview::AssetPreviewState;
use crate::ui::mesh_display::Projection;
use feathrise_scene_glb::read_scene_placements;
use MeshEditAction::Object;

#[path = "object_menu_tests.rs"]
mod menu;

fn records(app: &App) -> &[ScenePlacementRecord] {
    &app.world().resource::<EditorAuthoringSession>().draft.as_ref().unwrap().placements.placements
}

fn check_save(app: &App) {
    let session = app.world().resource::<EditorAuthoringSession>();
    let draft = session.draft.as_ref().unwrap();
    let relative = draft.placements_path();
    let root = app.world().resource::<crate::ui::asset_preview::DocumentState>().asset_root();
    let path = root.join(&relative);
    let original = std::fs::read(&path).unwrap();
    let (_, _, _, adopted, bytes) = prepare_main_glb_write(&path, &original, MainGlbDraft {
        deleted: &Default::default(),
        display_name: &draft.manifest.display_name, relative: &relative, expected: draft.placement_glb_hash.as_ref().unwrap(), placements: &draft.placements,
        folders: &draft.object_folders, motion: &draft.motion, edits: &draft.source_glb_edits,
    }).unwrap();
    let saved = read_scene_placements(&bytes.unwrap(), &relative).unwrap();
    let expected = &adopted.as_ref().unwrap_or(&draft.placements).placements;
    assert_eq!(saved.placements.len(), expected.len());
    for (mut parsed, source) in saved.placements.into_iter().zip(expected) {
        // GLB 从旋转后的基向量还原缩放，逐轴允许一次浮点分解舍入，其他字段仍逐一精确核对。
        for (value, scale) in parsed.scale.iter().zip(source.scale) {
            assert!((*value - scale).abs() <= 2. * f32::EPSILON * scale.abs());
        }
        parsed.scale = source.scale;
        assert_eq!(&parsed, source);
    }
    assert_eq!(std::fs::read(path).unwrap(), original, "生成保存候选不应提前落盘");
}

fn replay(app: &mut App, node: Entity, undo: bool) {
    let mut editor = app.world_mut().resource_mut::<SceneEditorState>();
    editor.undo_requested = undo;
    editor.redo_requested = !undo;
    crate::authoring::drive_undo_redo_to_completion(app);
    step_until_ready(app, node, Vec2::ZERO);
}

#[test]
fn origin_on_rotated_scaled_selection_keeps_world_vertices_through_history_and_save() {
    use feathrise_editor_mesh_model::precision::Action;
    let mut item = record();
    item.yaw_degrees = 37.;
    item.scale = [1.5, 1., 0.75];
    let (mut app, _, node) = app_with_record(item);
    install_history(&mut app);
    enter_empty(&mut app, node);
    let before = current(&app).clone();
    let snapshot = mesh(&app);
    let target = snapshot.vertices[0];
    selection(&mut app, node, MeshElementKind::Vertex, 1);
    run_mesh_action(&mut app, node, MeshEditAction::Precision(Action::Toggle));
    run_mesh_action(&mut app, node, MeshEditAction::Precision(Action::OriginSelection));
    let after = current(&app).clone();
    assert!(Vec3::from_array(after.translation).abs_diff_eq(target, 2e-5),
        "{:?} {target:?} {}", after.translation, app.world().resource::<SceneEditorState>().status);
    assert_eq!(after.scale, before.scale);
    assert_eq!(after.rotation(), before.rotation());
    assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 1);
    let unchanged = |app: &App| {
        let result = mesh(app);
        assert_eq!(snapshot.vertices.len(), result.vertices.len());
        for point in &snapshot.vertices {
            assert!(result.vertices.iter().any(|p| p.abs_diff_eq(*point, 2e-5)), "{point:?} {:?}", result.vertices);
        }
    };
    unchanged(&app);
    check_save(&app);
    replay(&mut app, node, true);
    assert_eq!(current(&app), &before);
    unchanged(&app);
    replay(&mut app, node, false);
    assert_eq!(current(&app), &after);
    unchanged(&app);
}

#[test]
fn setting_origin_after_conversion_preserves_an_already_moved_mesh() {
    use feathrise_editor_mesh_model::precision::{Action, Mode};
    let (mut app, _, node) = app();
    install_history(&mut app);
    enter(&mut app, node);
    let before = current(&app).clone();
    let command = |app: &mut App, action| run_mesh_action(app, node, MeshEditAction::Precision(action));
    command(&mut app, Action::Toggle);
    app.world_mut().resource_mut::<MeshEditState>().precision.set_values(Vec3::Y).unwrap();
    command(&mut app, Action::Apply);
    assert!(!current(&app).asset_target.is_builtin_mesh());
    // 先经一次原生节点上的纯几何变换，再设置原点。撤销第二笔时摆放记录不变，几何必须换代。
    let converted = mesh(&app);
    command(&mut app, Action::Apply);
    let shifted = mesh(&app);
    assert_ne!(converted.vertices, shifted.vertices);
    command(&mut app, Action::Mode(Mode::Coordinates));
    command(&mut app, Action::ReadSelection);
    let center = app.world().resource::<MeshEditState>().precision.coordinates;
    assert!(center.abs_diff_eq(Vec3::from_array(before.translation) + 2. * Vec3::Y, 1e-5));
    command(&mut app, Action::OriginCoordinates);
    assert_eq!(Vec3::from_array(current(&app).translation), center);
    assert_eq!(shifted.vertices, mesh(&app).vertices);
    check_save(&app);
    replay(&mut app, node, true);
    assert_eq!(current(&app).translation, before.translation);
    assert_eq!(shifted.vertices, mesh(&app).vertices);
    replay(&mut app, node, true);
    assert_eq!(converted.vertices, mesh(&app).vertices);
    replay(&mut app, node, false);
    assert_eq!(shifted.vertices, mesh(&app).vertices);
    replay(&mut app, node, false);
    assert_eq!(Vec3::from_array(current(&app).translation), center);
    assert_eq!(shifted.vertices, mesh(&app).vertices);
}

#[test]
fn separate_face_tracks_both_placements_in_one_undo_and_save() {
    let (mut app, _, node) = app();
    install_history(&mut app);
    enter_empty(&mut app, node);
    let original = current(&app).clone();
    selection(&mut app, node, MeshElementKind::Face, 1);
    run_mesh_action(&mut app, node, Object(ObjectAction::Separate));
    assert_eq!(records(&app).len(), 2, "{}", app.world().resource::<SceneEditorState>().status);
    assert_eq!(mesh(&app).faces().len(), 5);
    let after = records(&app).to_vec();
    assert_ne!(after[0].id, after[1].id);
    assert_eq!(after[1].translation, original.translation);
    assert!(app.world().resource::<EditorAuthoringSession>().placement_previews.contains_key(&after[1].id));
    assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 1);
    check_save(&app);
    replay(&mut app, node, true);
    assert_eq!(records(&app), [original]);
    assert_eq!(mesh(&app).faces().len(), 6);
    replay(&mut app, node, false);
    assert_eq!(records(&app), after);
    assert_eq!(mesh(&app).faces().len(), 5);
}

fn select(app: &mut App, node: Entity, index: usize) {
    let id = records(app)[index].id.clone();
    let revision = app.world().resource::<EditorAuthoringSession>().placement_structure_revision;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        fixture::step(app, node, Vec2::ZERO);
        let mut browser = app.world_mut().resource_mut::<EditorGltfBrowserState>();
        if browser.placement_record_index(&id, revision) == Some(index) {
            assert!(browser.select_primitive_placement_from_viewport(id));
            break;
        }
        assert!(std::time::Instant::now() < deadline, "场景目录未恢复");
    }
    fixture::step(app, node, Vec2::ZERO);
    run_mesh_action(app, node, MeshEditAction::Toggle);
    assert!(app.world().resource::<MeshEditState>().active(), "{index} {}", app.world().resource::<SceneEditorState>().status);
    wait_for_surface(app, node, index, deadline);
}

fn projection(state: &MeshEditState, preview: &AssetPreviewState) -> Projection {
    let base = state.projection_base().expect("当前实例应有投影来源");
    Projection::surface(Some(preview), &base.document, base.node, base.entity, base.world, true, true)
}

fn wait_for_surface(app: &mut App, node: Entity, index: usize, deadline: std::time::Instant) {
    // 内置对象的工作网格可能先于画面就绪。与正式菜单输入一样，等待所选实例的同版表面。
    loop {
        match projection(app.world().resource(), app.world().resource()) {
            Projection::Ready => break,
            Projection::Failed(error) => panic!("对象 {index} 投影失败：{error}"),
            _ => assert!(std::time::Instant::now() < deadline, "对象 {index} 的表面投影未就绪"),
        }
        fixture::step(app, node, Vec2::ZERO);
    }
}

/// 两个新建的立方体都未落盘，独立展开时节点号相同。B 排在 A 之前，消费后 A 的下标会改变。
fn pair_scene() -> (App, Entity) {
    let (mut app, _, node) = app();
    install_history(&mut app);
    let map = app.world().resource::<EditorAuthoringSession>().draft.as_ref().unwrap().scene_id.clone();
    for (id, offset) in [("other", 0.375), ("active", 0.)] {
        let mut item = record();
        item.id = id.into();
        item.translation[0] += offset;
        let pose = Transform::from_translation(Vec3::from_array(item.translation));
        let entity = app.world_mut().spawn((pose, GlobalTransform::from(pose), Visibility::Inherited,
            feathrise_scene::ScenePlacementInstance::new(&map, &item))).id();
        document_fixture::attach_visual(&mut app, entity, &item);
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        session.placement_previews.insert(item.id.clone(), entity);
        session.draft.as_mut().unwrap().placements.placements.push(item);
    }
    app.world_mut().resource_mut::<EditorAuthoringSession>().placement_structure_revision += 1;
    (app, node)
}

fn pair() -> (App, Entity) {
    let (mut app, node) = pair_scene();
    select(&mut app, node, 1);
    run_mesh_action(&mut app, node, Object(ObjectAction::MarkOperand));
    assert!(app.world().resource::<MeshEditState>().object_action_available(ObjectAction::ClearOperand),
        "未能标记 B：{}", app.world().resource::<SceneEditorState>().status);
    assert!(!app.world().resource::<MeshEditState>().object_action_available(ObjectAction::Join));
    run_mesh_action(&mut app, node, MeshEditAction::Toggle);
    assert!(!app.world().resource::<MeshEditState>().active());
    select(&mut app, node, 2);
    assert!(app.world().resource::<MeshEditState>().object_action_available(ObjectAction::Join));
    (app, node)
}

#[test]
fn join_and_boolean_use_both_unsaved_meshes_and_restore_b_before_a() {
    use BooleanOperation::*;
    for operation in [ObjectAction::Join, ObjectAction::Boolean(Union), ObjectAction::Boolean(Difference),
        ObjectAction::Boolean(Intersection)] {
        let (mut app, node) = pair();
        let before = records(&app).to_vec();
        let x_span = |mesh: &WorldMesh| mesh.vertices.iter().fold((f32::MAX, f32::MIN),
            |(min, max), v| (min.min(v.x), max.max(v.x)));
        let (lo, hi) = x_span(&mesh(&app));
        let dx = before[1].translation[0] - before[2].translation[0];
        run_mesh_action(&mut app, node, Object(operation));
        assert_eq!(records(&app).len(), 2, "{operation:?} {}", app.world().resource::<SceneEditorState>().status);
        let after = records(&app).to_vec();
        assert_eq!(after[0], before[0]);
        assert_eq!(after[1].id, "active");
        assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 1);
        assert!(!app.world().resource::<EditorAuthoringSession>().placement_previews.contains_key("other"));
        let result = mesh(&app);
        assert!(!result.faces().is_empty());
        let expected = match operation {
            ObjectAction::Join | ObjectAction::Boolean(Union) => (lo, hi + dx),
            ObjectAction::Boolean(Difference) => (lo, lo + dx),
            ObjectAction::Boolean(Intersection) => (lo + dx, hi),
            _ => unreachable!(),
        };
        let actual = x_span(&result);
        assert!((expected.0 - actual.0).abs() < 1e-5 && (expected.1 - actual.1).abs() < 1e-5,
            "{operation:?}: {actual:?} 与 {expected:?} 不符");
        if operation == ObjectAction::Join { assert_eq!(result.faces().len(), 12); }
        assert!(app.world().resource::<MeshEditState>().operand.is_none());
        check_save(&app);
        replay(&mut app, node, true);
        assert_eq!(records(&app), before);
        assert_eq!(mesh(&app).faces().len(), 6);
        replay(&mut app, node, false);
        assert_eq!(records(&app), after);
        assert_eq!(mesh(&app).faces().len(), result.faces().len());
    }
}

#[test]
fn cancel_or_clear_operand_keeps_both_meshes_and_history() {
    let (mut app, node) = pair();
    let before = records(&app).to_vec();
    request(&mut app, Object(ObjectAction::Join));
    fixture::step(&mut app, node, Vec2::ZERO);
    press(&mut app, KeyCode::Escape);
    step_until_ready(&mut app, node, Vec2::ZERO);
    run_mesh_action(&mut app, node, Object(ObjectAction::ClearOperand));
    assert!(!app.world().resource::<MeshEditState>().object_action_available(ObjectAction::Join));
    assert_eq!(records(&app), before);
    assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
}
