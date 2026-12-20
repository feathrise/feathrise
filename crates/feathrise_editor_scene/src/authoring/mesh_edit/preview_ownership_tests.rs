//! 手势不接管场景根显隐。只有正式作者版本和删除事务能够遮蔽旧实例。

use super::*;
use feathrise_scene_content::SceneId;
use feathrise_scene::ScenePlacementInstance;

#[derive(Clone, Copy, Debug)]
enum StaleAddress {
    Dead,
    OtherScene,
    OtherId,
    MissingIdentity,
}

/// 父子和姿态由外部拥有；显隐隔离不能顺便改写它们或回收整棵树。
struct RootSnapshot {
    transform: Transform,
    parent: Entity,
    child: Entity,
}

fn attach_hierarchy(app: &mut App, root: Entity) -> RootSnapshot {
    let transform = *app.world().get::<Transform>(root).unwrap();
    let parent = app.world_mut().spawn((Transform::IDENTITY, Visibility::Inherited)).id();
    app.world_mut().entity_mut(root).insert(ChildOf(parent));
    let child = app.world_mut().spawn((
        Transform::from_xyz(0.25, 0.5, 0.75), Visibility::Inherited, ChildOf(root),
    )).id();
    RootSnapshot { transform, parent, child }
}

fn assert_root_untouched(app: &App, root: Entity, snapshot: &RootSnapshot, visibility: Visibility) {
    assert_eq!(app.world().get::<Transform>(root), Some(&snapshot.transform));
    assert_eq!(app.world().get::<Visibility>(root), Some(&visibility));
    assert_eq!(app.world().get::<ChildOf>(root).unwrap().parent(), snapshot.parent);
    assert_eq!(app.world().get::<ChildOf>(snapshot.child).unwrap().parent(), root);
    assert_eq!(app.world().get::<Visibility>(snapshot.child), Some(&Visibility::Inherited));
}

fn assert_no_author_change(app: &App, before: &ScenePlacementRecord, revision: u64) {
    assert_eq!(current(app), before);
    let session = app.world().resource::<EditorAuthoringSession>();
    assert_eq!(session.revision, revision);
    assert!(session.undo.is_empty());
    assert!(session.redo.is_empty());
    assert!(!app.world().resource::<SceneEditorState>().dirty);
}

fn tracked_app() -> (App, Entity, Entity) {
    let (mut app, root, node) = app();
    crate::ui::scene_objects::install_visibility_observers_for_tests(&mut app);
    let instance = app.world().get::<ScenePlacementInstance>(root).unwrap().clone();
    app.world_mut().entity_mut(root).remove::<ScenePlacementInstance>();
    app.world_mut().entity_mut(root).insert(instance); // 真实Remove/Add登记票据，不向资源私有表塞测试值。
    (app, root, node)
}

fn begin_preview(app: &mut App, node: Entity) {
    enter(app, node);
    request(app, MeshEditAction::Move);
    fixture::step(app, node, Vec2::ZERO);
    fixture::step(app, node, Vec2::new(0.03, 0.01));
    let state = app.world().resource::<MeshEditState>();
    let movement = state.movement.as_ref().expect("实际Move输入必须持有元素手势");
    assert!(movement.gesture.valid);
    assert!(movement.preview.change.is_some());
    assert!(movement.visual_mesh.is_some());
    assert!(state.wall_preview.is_none(), "普通网格不能走空气墙的临时显示");
}

fn cancel_preview(app: &mut App, node: Entity) {
    request(app, MeshEditAction::Cancel);
    fixture::step(app, node, Vec2::new(0.03, 0.01));
    assert!(!app.world().resource::<MeshEditState>().moving());
}

fn replace_address_owner(app: &mut App, root: Entity, stale: StaleAddress, map: &SceneId, before: &ScenePlacementRecord) {
    match stale {
        StaleAddress::Dead => { app.world_mut().despawn(root); }
        StaleAddress::OtherScene => {
            let other_scene = SceneId::parse("MAP-mesh-preview-other-owner").unwrap();
            app.world_mut().entity_mut(root).insert(ScenePlacementInstance::new(&other_scene, before));
        }
        StaleAddress::OtherId => {
            let mut other = before.clone();
            other.id = "mesh-preview-other-owner".into();
            app.world_mut().entity_mut(root).insert(ScenePlacementInstance::new(map, &other));
        }
        StaleAddress::MissingIdentity => {
            app.world_mut().entity_mut(root).remove::<ScenePlacementInstance>();
        }
    }
}

fn cancel_preserves_reassigned_root(stale: StaleAddress) {
    let (mut app, root, node) = app();
    let before = current(&app).clone();
    let (map, revision) = {
        let session = app.world().resource::<EditorAuthoringSession>();
        (session.draft.as_ref().unwrap().scene_id.clone(), session.revision)
    };
    let mut external = attach_hierarchy(&mut app, root);
    begin_preview(&mut app, node);
    assert_eq!(app.world().get::<Visibility>(root), Some(&Visibility::Inherited));
    // 预览期间外部可接管根，取消不能复活已退役对象，也不能改写新所有者的显隐。
    replace_address_owner(&mut app, root, stale, &map, &before);
    if !matches!(stale, StaleAddress::Dead) {
        external.transform = Transform::from_xyz(91.0, -8.0, 53.0)
            .with_rotation(Quat::from_rotation_z(0.3)).with_scale(Vec3::new(3.0, 2.0, 1.0));
        app.world_mut().entity_mut(root).insert((external.transform, Visibility::Hidden));
    }
    cancel_preview(&mut app, node);
    if matches!(stale, StaleAddress::Dead) {
        assert!(app.world().get_entity(root).is_err());
    } else {
        assert_root_untouched(&app, root, &external, Visibility::Hidden);
    }
    assert_no_author_change(&app, &before, revision);
}

#[test]
fn builtin_instance_or_pose_change_cannot_inherit_a_gesture_or_its_save() {
    for replace in [true, false] {
        let (mut app, root, node) = app();
        let before = current(&app).clone();
        let revision = app.world().resource::<EditorAuthoringSession>().revision;
        begin_preview(&mut app, node);
        let state = app.world().resource::<MeshEditState>();
        assert_eq!(state.native_surface_candidate().unwrap().entity, root);
        let selected = state.selected_count();
        let mut pose = *app.world().get::<Transform>(root).unwrap();
        let next = if replace {
            // 同一个作者对象和同一份配方，只有显示实例换代。通过正式观察器解除并重新登记。
            let instance = app.world_mut().entity_mut(root).take::<ScenePlacementInstance>().unwrap();
            let new_root = app.world_mut().spawn((instance, pose, GlobalTransform::from(pose), Visibility::Inherited)).id();
            document_fixture::attach_visual(&mut app, new_root, &before);
            new_root
        } else {
            pose.translation.x += 0.1;
            app.world_mut().entity_mut(root).insert((pose, GlobalTransform::from(pose)));
            root
        };
        request(&mut app, MeshEditAction::Confirm);
        press(&mut app, KeyCode::ControlLeft);
        press(&mut app, KeyCode::KeyS);
        fixture::step(&mut app, node, Vec2::new(0.03, 0.01));
        let state = app.world().resource::<MeshEditState>();
        assert!(state.movement.is_none() && state.native_surface_candidate().is_none());
        assert!(state.after_confirmation.is_none());
        step_until_ready(&mut app, node, Vec2::ZERO);
        let state = app.world().resource::<MeshEditState>();
        assert_eq!(state.placement_surface_root(), Some(next));
        assert_eq!(state.selected_count(), selected);
        assert!(!app.world().resource::<SceneEditorState>().save_requested);
        assert_no_author_change(&app, &before, revision);
    }
}

#[test]
fn cancel_does_not_restore_a_root_reassigned_to_another_scene_with_the_same_id() {
    cancel_preserves_reassigned_root(StaleAddress::OtherScene);
}

#[test]
fn cancel_does_not_restore_a_root_reassigned_to_another_id() {
    cancel_preserves_reassigned_root(StaleAddress::OtherId);
}

#[test]
fn cancel_does_not_restore_a_root_whose_instance_identity_was_removed() {
    cancel_preserves_reassigned_root(StaleAddress::MissingIdentity);
}

#[test]
fn cancel_does_not_recreate_a_root_deleted_during_the_element_preview() {
    cancel_preserves_reassigned_root(StaleAddress::Dead);
}

#[test]
fn cancel_restores_the_current_owned_preview_without_changing_its_hierarchy_or_record() {
    let (mut app, root, node) = app();
    let before = current(&app).clone();
    let revision = app.world().resource::<EditorAuthoringSession>().revision;
    let snapshot = attach_hierarchy(&mut app, root);
    begin_preview(&mut app, node);
    assert_root_untouched(&app, root, &snapshot, Visibility::Inherited);
    cancel_preview(&mut app, node);
    assert_root_untouched(&app, root, &snapshot, Visibility::Inherited);
    assert_no_author_change(&app, &before, revision);
}

#[test]
fn scene_switch_discards_the_preview_without_reshowing_the_old_scenes_hidden_root() {
    let (mut app, root, node) = app();
    let before = current(&app).clone();
    let revision = app.world().resource::<EditorAuthoringSession>().revision;
    let snapshot = attach_hierarchy(&mut app, root);
    begin_preview(&mut app, node);
    app.world_mut().entity_mut(root).insert(Visibility::Hidden);
    let next_scene = SceneId::parse("MAP-mesh-preview-next-map").unwrap();
    app.world_mut().resource_mut::<EditorAuthoringSession>().draft.as_mut().unwrap().scene_id = next_scene.clone();
    app.world_mut().resource_mut::<SceneEditorState>().selected_scene_id = Some(next_scene.clone());
    app.world_mut().resource_mut::<crate::resources::SceneEditorViewportState>().framed_scene_id = Some(next_scene);
    fixture::step(&mut app, node, Vec2::new(0.03, 0.01));
    assert!(!app.world().resource::<MeshEditState>().active());
    assert_root_untouched(&app, root, &snapshot, Visibility::Hidden);
    assert_no_author_change(&app, &before, revision);
}

#[test]
fn formal_only_commit_then_restore_keeps_the_old_root_hidden_by_the_new_author_preview() {
    use bevy::ecs::system::RunSystemOnce;
    use crate::authoring::placement_preview_ownership::components::PlacementPreviewSuppression;

    let (mut app, formal, node) = tracked_app();
    let before = current(&app).clone();
    let (map, revision) = {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        session.placement_previews.clear(); // 首次编辑只有正式根，必须在确认帧补生独立作者预览。
        (session.draft.as_ref().unwrap().scene_id.clone(), session.revision)
    };
    app.world_mut().entity_mut(formal).remove::<ScenePlacementInstance>();
    app.world_mut().entity_mut(formal).insert(ScenePlacementInstance::new(&map, &before));
    let original = attach_hierarchy(&mut app, formal);
    begin_preview(&mut app, node);
    let expected = preview_mesh(&app);
    assert_root_untouched(&app, formal, &original, Visibility::Inherited);

    // 画面核验和文档提交后才可接管正式根。
    press(&mut app, KeyCode::Enter);
    step_until_ready(&mut app, node, Vec2::new(0.03, 0.01));
    assert_committed(&app, &before, &expected);
    let preview = app.world().resource::<EditorAuthoringSession>().placement_previews[&before.id];
    assert_ne!(preview, formal, "新作者记录不能继续归旧正式树拥有");
    let after = current(&app).clone();
    assert_root_untouched(&app, formal, &original, Visibility::Hidden);
    assert_eq!(app.world().get::<PlacementPreviewSuppression>(formal).unwrap().owner, preview);
    assert!(app.world().get::<ScenePlacementInstance>(formal).unwrap()
        .matches_record(&map, &before));
    assert!(app.world().get::<ScenePlacementInstance>(preview).unwrap()
        .matches_record(&map, &after));
    assert_eq!(app.world().get::<Visibility>(preview), Some(&Visibility::Inherited));
    assert!(!app.world().resource::<MeshEditState>().moving());
    let session = app.world().resource::<EditorAuthoringSession>();
    assert_eq!(session.revision, revision + 1);
    assert_eq!(session.undo.len(), 1);
    assert!(matches!(&session.undo[0], EditorCommand::SourceGlbsChanged { .. }));
    assert!(app.world().resource::<SceneEditorState>().dirty);

    fixture::step(&mut app, node, Vec2::new(0.03, 0.01));
    assert_root_untouched(&app, formal, &original, Visibility::Hidden);
    assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 1);

    // 冷撤回不发布新正式批次：只能归还正式提交前的原显隐基线。
    app.world_mut().run_system_once(move |mut commands: Commands| {
        crate::authoring::placement_preview_ownership::withdraw_cold_preview(&mut commands, preview);
        commands.entity(preview).despawn();
    }).unwrap();
    assert_root_untouched(&app, formal, &original, Visibility::Inherited);
    assert!(app.world().get::<PlacementPreviewSuppression>(formal).is_none());
    assert_eq!(current(&app), &after);
    assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 1);
}

#[test]
fn external_hide_during_mesh_preview_is_preserved_on_real_cancel() {
    let (mut app, root, node) = tracked_app();
    let before = current(&app).clone();
    let revision = app.world().resource::<EditorAuthoringSession>().revision;
    let original = attach_hierarchy(&mut app, root);
    begin_preview(&mut app, node);
    app.world_mut().entity_mut(root).insert(Visibility::Hidden);
    cancel_preview(&mut app, node);
    assert_root_untouched(&app, root, &original, Visibility::Hidden);
    assert_no_author_change(&app, &before, revision);
}

#[test]
fn external_hide_survives_real_commit_claim_and_cold_withdraw() {
    use bevy::ecs::system::RunSystemOnce;
    use crate::authoring::placement_preview_ownership::components::PlacementPreviewSuppression;

    let (mut app, formal, node) = tracked_app();
    let before = current(&app).clone();
    let map = app.world().resource::<EditorAuthoringSession>().draft.as_ref().unwrap().scene_id.clone();
    app.world_mut().resource_mut::<EditorAuthoringSession>().placement_previews.clear();
    app.world_mut().entity_mut(formal).remove::<ScenePlacementInstance>();
    app.world_mut().entity_mut(formal).insert(ScenePlacementInstance::new(&map, &before));
    let original = attach_hierarchy(&mut app, formal);
    begin_preview(&mut app, node);
    let expected = preview_mesh(&app);
    app.world_mut().entity_mut(formal).insert(Visibility::Hidden);

    press(&mut app, KeyCode::Enter);
    step_until_ready(&mut app, node, Vec2::new(0.03, 0.01));
    assert_committed(&app, &before, &expected);
    let preview = app.world().resource::<EditorAuthoringSession>().placement_previews[&before.id];
    assert_ne!(preview, formal);
    assert_root_untouched(&app, formal, &original, Visibility::Hidden);
    assert_eq!(app.world().get::<PlacementPreviewSuppression>(formal).unwrap().original_visibility, Visibility::Hidden);
    app.world_mut().run_system_once(move |mut commands: Commands| {
        crate::authoring::placement_preview_ownership::withdraw_cold_preview(&mut commands, preview);
        commands.entity(preview).despawn();
    }).unwrap();
    assert_root_untouched(&app, formal, &original, Visibility::Hidden);
    assert!(app.world().get::<PlacementPreviewSuppression>(formal).is_none());
    assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 1);
}

fn delete_during_mesh_preview(external_hidden: bool) {
    use bevy::ecs::system::RunSystemOnce;
    use crate::authoring::placement_deletion::{self, PlacementDeletionSuppression};

    let (mut app, formal, node) = tracked_app();
    let before = current(&app).clone();
    let map = app.world().resource::<EditorAuthoringSession>().draft.as_ref().unwrap().scene_id.clone();
    app.world_mut().resource_mut::<EditorAuthoringSession>().placement_previews.clear();
    app.world_mut().entity_mut(formal).remove::<ScenePlacementInstance>();
    app.world_mut().entity_mut(formal).insert(ScenePlacementInstance::new(&map, &before));
    let original = attach_hierarchy(&mut app, formal);
    begin_preview(&mut app, node);
    assert_root_untouched(&app, formal, &original, Visibility::Inherited);
    let (delete_scene, id) = (map.clone(), before.id.clone());
    app.world_mut().run_system_once(move |mut commands: Commands, mut session: ResMut<EditorAuthoringSession>| {
        session.draft.as_mut().unwrap().placements.placements.clear();
        placement_deletion::mark_deleted(&mut commands, &mut session, &delete_scene, &id);
    }).unwrap();
    assert_eq!(app.world().get::<PlacementDeletionSuppression>(formal).unwrap().original_visibility, Visibility::Inherited,
        "删除必须直接接收原显隐，手势预览不能先把它改成隐藏");
    if external_hidden {
        app.world_mut().entity_mut(formal).insert(Visibility::Hidden); // 同值写入也要更新删除覆盖下的基线。
    }
    cancel_preview(&mut app, node);
    let expected = if external_hidden { Visibility::Hidden } else { Visibility::Inherited };
    assert_root_untouched(&app, formal, &original, Visibility::Hidden);
    assert_eq!(app.world().get::<PlacementDeletionSuppression>(formal).unwrap().original_visibility, expected);
    assert!(app.world().resource::<EditorAuthoringSession>().draft.as_ref().unwrap().placements.placements.is_empty());
    // 模拟Undo已恢复作者记录，再由真实删除API撤回自身mask；不重建或替换正式根。
    app.world_mut().run_system_once(move |mut commands: Commands, mut session: ResMut<EditorAuthoringSession>| {
        let id = before.id.clone();
        session.draft.as_mut().unwrap().placements.placements.push(before.clone());
        placement_deletion::restore_deleted(&mut commands, &mut session, &map, &id);
    }).unwrap();
    assert!(app.world().get::<PlacementDeletionSuppression>(formal).is_none());
    assert_root_untouched(&app, formal, &original, expected);
}

#[test]
fn mesh_cancel_keeps_the_original_deletion_base_after_the_record_was_removed() {
    delete_during_mesh_preview(false);
}

#[test]
fn mesh_cancel_does_not_transfer_an_obsolete_base_over_same_hidden_external_intent() {
    delete_during_mesh_preview(true);
}
