//! 清理后的保存、撤销和重做必须按各自发起时的场景重新检查。用实际场景游标检查回执。
use super::*;
use crate::{
    authoring::{EditorCommand, test_heightfield_draft},
    resources::SceneEditorState,
    ui::scene_documents::SceneDocumentSnapshot,
    viewport::placement_move::interaction_tests::record,
};
use feathrise_editor_preset_workspace::references::CHECKS_PER_FRAME;

fn host(session: EditorAuthoringSession) -> App {
    let mut app = App::new();
    app.init_resource::<SceneDocuments>().insert_resource(session).add_systems(Update, check);
    app
}

fn request(app: &mut App) -> Arc<CleanupImpact> {
    // 删除原 0 号网格和材质，原 1 号前移到 0。重排前后的两个编号都不能沿用旧许可。
    let impact = Arc::new(CleanupImpact {
        source: record().asset_path, first_mesh: Some(0), first_material: Some(0),
    });
    app.insert_resource(CleanupReferences { review: Arc::downgrade(&impact), ..default() });
    app.update();
    impact
}

fn result(app: &App) -> &Option<Result<(), String>> {
    &app.world().resource::<CleanupReferences>().result
}

fn blocked(app: &App, expected: &[&str]) {
    let error = result(app).as_ref().expect("检查尚未结束").as_ref().unwrap_err();
    for part in expected { assert!(error.contains(part), "{error}"); }
}

#[test]
fn cleanup_save_checks_the_newly_opened_scene_for_a_pre_cleanup_primitive() {
    let mut app = host(EditorAuthoringSession::default());
    let _confirmation = request(&mut app);
    assert_eq!(result(&app), &Some(Ok(())));

    // 新场景修订号和旧会话相同，只有场景身份及实际摆放不同。
    let mut draft = test_heightfield_draft(vec![0; 121].into());
    let mut usage = record();
    usage.id = "old-primitive".into();
    usage.asset_target = ScenePlacementAssetTarget::Primitive {
        mesh: 1, primitive: 0, material: Some(1), collision: false,
    };
    draft.placements.placements.push(usage);
    app.insert_resource(EditorAuthoringSession { draft: Some(draft), ..default() });
    app.update();
    blocked(&app, &["场景"]);
    let _save = request(&mut app);
    blocked(&app, &["old-primitive", "meshes[1]"]);
}

#[test]
fn cleanup_history_checks_a_new_mesh_binding_and_its_parked_redo_record() {
    let draft = test_heightfield_draft(vec![0; 121].into());
    let scene = draft.scene_id.clone();
    let mut app = host(EditorAuthoringSession { draft: Some(draft), ..default() });
    let _save = request(&mut app);
    assert_eq!(result(&app), &Some(Ok(())));

    let mut usage = record();
    usage.id = "current-mesh".into();
    usage.asset_target = ScenePlacementAssetTarget::Mesh {
        mesh: 0, materials: vec![Some(0)].into(), collision: false,
    };
    let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
    session.draft.as_mut().unwrap().placements.placements.push(usage);
    session.mark_placement_structure_changed(&mut SceneEditorState::default());
    app.update();
    blocked(&app, &["场景"]);
    let _undo = request(&mut app);
    blocked(&app, &["current-mesh", "meshes[0]"]);

    // 摆放本身已经撤销，但停放标签仍可重做。用整帧的安全前缀验证不能先放行。
    let mut parked = app.world_mut().remove_resource::<EditorAuthoringSession>().unwrap();
    let placements = &mut parked.draft.as_mut().unwrap().placements.placements;
    let removed = placements.pop().unwrap();
    for index in 0..CHECKS_PER_FRAME {
        let mut safe = record();
        safe.id = format!("scene-root-{index}");
        safe.asset_target = ScenePlacementAssetTarget::Scene0;
        placements.push(safe);
    }
    parked.redo.push(EditorCommand::PlacementAdded(removed));
    app.world_mut().resource_mut::<SceneDocuments>().parked.insert(
        scene, SceneDocumentSnapshot::with_test_session(parked),
    );
    app.init_resource::<EditorAuthoringSession>();
    let _redo = request(&mut app);
    assert!(result(&app).is_none());
    app.update();
    blocked(&app, &["历史", "current-mesh", "meshes[0]"]);
}
