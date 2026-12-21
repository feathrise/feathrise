//! 场景对象管理的分帧、版本拒收和保护回归。

use feathrise_editor_ui::UiInteraction;
use super::{components::*, resources::*, systems::*, visibility};
use crate::authoring::{EditorAuthoringSession, EditorCommand, test_heightfield_draft};
use crate::resources::{SceneEditorNumericScrubMouseGuard, SceneEditorState};
use crate::ui::gltf_browser::EditorGltfBrowserState;
use crate::viewport::content_selection::LayerCandidateState;
use crate::viewport::multi_select::PlacementSelectionSet;
use bevy::input_focus::InputFocus;
use bevy::prelude::*;
use std::sync::Arc;

fn session(count: usize, group: &str) -> EditorAuthoringSession {
    let mut draft = test_heightfield_draft(Arc::new(vec![2; 121]));
    for index in 0..count {
        let mut record = crate::viewport::placement_move::interaction_tests::record();
        record.id = format!("object-{index}");
        Arc::make_mut(&mut record.editor).group = group.into();
        draft.placements.placements.push(record);
    }
    EditorAuthoringSession {
        draft: Some(draft),
        ..Default::default()
    }
}

fn pending(
    session: &EditorAuthoringSession,
    action: ObjectAction,
    targets: ObjectTargets,
) -> PendingManagement {
    PendingManagement {
        scene_id: session.draft.as_ref().unwrap().scene_id.clone(),
        document: session.placement_deletions.identity(),
        revision: session.revision,
        structure: session.placement_structure_revision,
        terrain_revision: session.terrain_revision,
        derived_pose_revision: session.placement_derived_pose_revision,
        targets,
        action,
        tree_eye: None,
        name: "村口路灯".into(),
        group: "村口".into(),
        flag: true,
        flag_set: false,
        cursor: 0,
        changes: Vec::new(),
        metadata: Default::default(),
        heap_bytes: 0,
        selected: Vec::new(),
    }
}

fn app(count: usize, group: &str) -> App {
    let session = session(count, group);
    let map = session.draft.as_ref().unwrap().scene_id.clone();
    let mut browser = EditorGltfBrowserState::default();
    for (index, record) in session
        .draft
        .as_ref()
        .unwrap()
        .placements
        .placements
        .iter()
        .enumerate()
    {
        browser.select_indexed_test_placement(
            &record.id,
            index,
            session.placement_structure_revision,
        );
    }
    browser.selected_placement_id = (count != 0).then(|| "object-0".into());
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .insert_resource(session)
        .insert_resource(browser)
        .insert_resource(SceneEditorState {
            open: true,
            selected_scene_id: Some(map),
            ..Default::default()
        })
        .init_resource::<InputFocus>()
        .init_resource::<PlacementSelectionSet>()
        .init_resource::<LayerCandidateState>()
        .init_resource::<SceneEditorNumericScrubMouseGuard>()
        .init_resource::<crate::viewport::placement_move::PlacementMoveState>()
        .init_resource::<crate::authoring::placement_batch::PlacementBatchState>()
        .init_resource::<ButtonInput<KeyCode>>();
    super::install(&mut app);
    app
}

fn press(app: &mut App, action: ObjectAction) {
    let button = app
        .world_mut()
        .spawn((feathrise_editor_ui::EditorButtonClick::triggered(), UiInteraction::Pressed, ObjectButton(action)))
        .id();
    app.update();
    app.world_mut().entity_mut(button).insert(UiInteraction::None);
}

fn finish(app: &mut App) {
    for _ in 0..100 {
        app.update();
        if !app.world().resource::<SceneObjectState>().busy() {
            return;
        }
    }
    panic!("有界管理应完成");
}

#[test]
fn participation_recovers_missing_preview_but_reuses_the_existing_formal_root() {
    use crate::authoring::placement_participation;
    use crate::components::EditorPlacedAsset;
    use crate::ui::placement_instances::{
        PlacementInstanceIndex, register_placement_instance_root, unregister_placement_instance_root,
    };
    use feathrise_scene::ScenePlacementInstance;

    if !placement_participation::available() { return; } // 此回归需要配套 SDK 的正式参与字段。
    let mut app = app(2, "");
    app.add_plugins(bevy::asset::AssetPlugin::default())
        .init_asset::<bevy::world_serialization::WorldAsset>()
        .init_resource::<PlacementInstanceIndex>()
        .add_observer(register_placement_instance_root)
        .add_observer(unregister_placement_instance_root);
    let (scene, record) = {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        let draft = session.draft.as_mut().unwrap();
        let disabled = Arc::make_mut(&mut draft.placements.placements[0].editor);
        placement_participation::set_participation(disabled, false).unwrap();
        disabled.hidden = true; // 从已保存停用、独立关闭眼睛的摆放开始。
        (draft.scene_id.clone(), draft.placements.placements[1].clone())
    };
    let formal = app.world_mut().spawn((
        ScenePlacementInstance::new(&scene, &record), Transform::IDENTITY, Visibility::Inherited,
    )).id();

    press(&mut app, ObjectAction::ToggleParticipation);
    finish(&mut app);
    app.update();
    let owner = app.world().resource::<EditorAuthoringSession>().placement_previews["object-0"];
    assert!(app.world().get::<EditorPlacedAsset>(owner).is_some());
    assert_eq!(app.world().get::<Visibility>(owner), Some(&Visibility::Hidden));

    app.world_mut().resource_mut::<EditorGltfBrowserState>().selected_placement_id = Some(record.id);
    press(&mut app, ObjectAction::ToggleParticipation);
    finish(&mut app);
    app.update();
    assert_eq!(app.world().get::<Visibility>(formal), Some(&Visibility::Hidden));
    press(&mut app, ObjectAction::ToggleParticipation);
    finish(&mut app);
    app.update();
    assert_eq!(app.world().get::<Visibility>(formal), Some(&Visibility::Inherited));
    assert_eq!(app.world().resource::<EditorAuthoringSession>().placement_previews.len(), 1);

    app.world_mut().resource_mut::<EditorGltfBrowserState>().selected_placement_id = Some("object-0".into());
    press(&mut app, ObjectAction::ToggleParticipation);
    finish(&mut app);
    assert!(app.world().get_entity(owner).is_err());
    let session = app.world().resource::<EditorAuthoringSession>();
    assert!(session.placement_previews.is_empty(), "停用后不留下等待不存在的正式根的保存交接");
    assert!(session.draft.as_ref().unwrap().placements.placements[0].editor.hidden);
}

fn apply_management(request: &mut PendingManagement, session: &mut EditorAuthoringSession, editor: &mut SceneEditorState) {
    let (_, retired, batch) = adopt_management(request, session, editor).unwrap();
    assert!(retired.is_empty());
    let mut state = SceneObjectState::default();
    let browser = EditorGltfBrowserState::default();
    state.publish_metadata(session, batch);
    while state.busy() { state.write_metadata(session, &browser, None); }
}

#[test]
fn placement_batch_rejects_stale_tail_before_any_member_is_changed() {
    use super::{PlacementBatchAction, queue_placement_batch};

    let count = super::metadata::METADATA_PER_FRAME + 1;
    let mut session = session(count, "");
    let mut members = (0..count).map(|index| (index, format!("object-{index}"))).collect::<Vec<_>>();
    members.last_mut().unwrap().1 = "已失效".into();
    let mut state = SceneObjectState::default();
    let browser = EditorGltfBrowserState::default();
    assert!(queue_placement_batch(&mut state, &session, &browser, &members,
        PlacementBatchAction::MoveFolder("目标".into())).is_err());
    assert!(state.pending.is_none(), "输入不存在的文件夹不会创建隐式分组");
    Arc::make_mut(&mut session.draft.as_mut().unwrap().object_folders).insert("目标".into());
    queue_placement_batch(&mut state, &session, &browser, &members, PlacementBatchAction::MoveFolder("目标".into())).unwrap();
    let request = state.pending.as_mut().unwrap();
    assert!(!advance_management(request, &session).unwrap());
    assert!(advance_management(request, &session).is_err());
    let records = &session.draft.as_ref().unwrap().placements.placements;
    assert!(records.iter().all(|record| record.editor.group.is_empty()));
    assert!(session.undo.is_empty());
}

#[test]
fn scene_placement_visibility_isolates_real_selection_then_shows_all() {
    use super::{PlacementVisibilityAction, queue_scene_placement_visibility};

    let mut session = session(3, "");
    Arc::make_mut(&mut session.draft.as_mut().unwrap().placements.placements[1].editor).hidden = true;
    let mut editor = SceneEditorState { open: true, selected_scene_id: Some(session.draft.as_ref().unwrap().scene_id.clone()), ..default() };
    for (action, expected) in [
        (PlacementVisibilityAction::IsolatePlacement { index: 1, id: "object-1".into() }, [true, false, true]),
        (PlacementVisibilityAction::All(false), [false; 3]),
    ] {
        let mut state = SceneObjectState::default();
        queue_scene_placement_visibility(&mut state, &session, action, None).unwrap();
        let request = state.pending.as_mut().unwrap();
        assert!(advance_management(request, &session).unwrap());
        apply_management(request, &mut session, &mut editor);
        let records = &session.draft.as_ref().unwrap().placements.placements;
        assert_eq!(records.iter().map(|record| record.editor.hidden).collect::<Vec<_>>(), expected);
    }
    assert_eq!(session.undo.len(), 2);
}

#[test]
fn whole_scene_eye_updates_layers_only_when_placement_management_adopts() {
    use super::{PlacementVisibilityAction, queue_scene_placement_visibility};
    use crate::ui::{
        gltf_browser::{SceneTreeEyeUpdate, TreeEyePress},
        scene_context_menu::{SceneObjectKey, SceneObjectTarget},
        scene_layers::{SceneLayerEyeTarget, SceneLayerEyesRequest},
    };

    for stale in [false, true] {
        let mut app = app(0, "");
        app.init_resource::<TreeEyePress>().init_resource::<SceneLayerEyesRequest>();
        app.world_mut().resource_scope(|world, session: Mut<EditorAuthoringSession>| {
            let target = SceneObjectTarget {
                scene_id: session.draft.as_ref().unwrap().scene_id.clone(),
                revision: session.revision,
                key: SceneObjectKey::PlacementTreeRoot,
                name: "主场景".into(),
                hidden: false,
                locked: false,
                copyable: false,
            };
            let update = SceneTreeEyeUpdate { target, layer: SceneLayerEyeTarget::All(true), suppressed: true };
            let mut state = world.resource_mut::<SceneObjectState>();
            queue_scene_placement_visibility(&mut state, &session, PlacementVisibilityAction::All(true), Some(update)).unwrap();
        });
        assert!(app.world().resource::<SceneLayerEyesRequest>().0.is_none());
        if stale { app.world_mut().resource_mut::<EditorAuthoringSession>().revision += 1; }
        app.update();
        let eyes = &app.world().resource::<SceneLayerEyesRequest>().0;
        assert_eq!(matches!(eyes, Some((_, SceneLayerEyeTarget::All(true)))), !stale);
        assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
    }
}

/// 测试也经过正式的分帧版本核对和写回，避免另一套同步回放遗漏重复 ID 或历史栈变更。
fn replay_metadata(session: &mut EditorAuthoringSession, undoing: bool) -> SceneEditorState {
    let draft = session.draft.as_ref().unwrap();
    let batches = draft.placements.placements.len().div_ceil(super::metadata::METADATA_PER_FRAME).max(1);
    let mut editor = SceneEditorState {
        open: true, selected_scene_id: Some(draft.scene_id.clone()),
        undo_requested: undoing, redo_requested: !undoing, ..default()
    };
    let mut state = SceneObjectState::default();
    let browser = EditorGltfBrowserState::default();
    for _ in 0..batches {
        state.apply_metadata_history(session, &mut editor, None, undoing);
        if state.history.is_none() { break; }
    }
    for _ in 0..batches {
        if !state.managing() { break; }
        state.write_metadata(session, &browser, None);
    }
    assert!(!state.busy() && !editor.undo_requested && !editor.redo_requested);
    editor
}

fn assert_metadata_history(session: &mut EditorAuthoringSession, before: &feathrise_scene_content::ScenePlacementsAsset) {
    let after = session.draft.as_ref().unwrap().placements.clone();
    for (undoing, expected) in [(true, before), (false, &after)] {
        replay_metadata(session, undoing);
        assert_eq!(session.draft.as_ref().unwrap().placements.placements, expected.placements);
    }
}

#[test]
fn folder_rename_preserves_members_and_empty_folders_in_one_history() {
    for count in [0, 2] {
        let mut session = session(count, "旧文件夹");
        let draft = session.draft.as_mut().unwrap();
        Arc::make_mut(&mut draft.object_folders).insert("旧文件夹".into());
        let mut editor = SceneEditorState { open: true, selected_scene_id: Some(draft.scene_id.clone()), ..default() };
        let mut request = pending(&session, ObjectAction::RenameFolder, ObjectTargets::Group("旧文件夹".into()));
        request.name = "新文件夹".into();
        assert!(advance_management(&mut request, &session).unwrap());
        apply_management(&mut request, &mut session, &mut editor);
        assert_eq!(session.undo.len(), 1);
        let assert_folder = |session: &EditorAuthoringSession, name: &str| {
            let draft = session.draft.as_ref().unwrap();
            assert_eq!(draft.object_folders.names_after(None).collect::<Vec<_>>(), [name]);
            assert!(draft.placements.placements.iter().all(|record| record.editor.group == name));
        };
        assert_folder(&session, "新文件夹");
        for (undoing, name) in [(true, "旧文件夹"), (false, "新文件夹")] {
            replay_metadata(&mut session, undoing);
            assert_folder(&session, name);
        }
    }
}

#[test]
fn folder_rename_history_keeps_selection_and_expansion_with_the_branch() {
    let mut app = app(130, "旧文件夹");
    app.add_plugins(AssetPlugin::default())
        .init_resource::<crate::ui::placement_instances::PlacementInstanceIndex>();
    crate::viewport::placement_move::interaction_tests::batch_undo_resources(&mut app);
    {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        Arc::make_mut(&mut session.draft.as_mut().unwrap().object_folders).insert("旧文件夹".into());
        let mut browser = app.world_mut().resource_mut::<EditorGltfBrowserState>();
        browser.selected_placement_id = None;
        browser.selected_group = Some("旧文件夹".into());
        browser.expanded_groups.insert("旧文件夹".into());
    }
    app.update();
    app.world_mut().resource_mut::<SceneObjectState>().name = "新文件夹".into();
    press(&mut app, ObjectAction::Rename);
    finish(&mut app);

    let assert_branch = |app: &App, name: &str| {
        let browser = app.world().resource::<EditorGltfBrowserState>();
        assert_eq!(browser.selected_group.as_deref(), Some(name));
        assert_eq!(browser.expanded_groups.iter().map(String::as_str).collect::<Vec<_>>(), [name]);
    };
    assert_branch(&app, "新文件夹");

    let history = app.world_mut().register_system(crate::authoring::apply_undo_redo);
    for (undoing, before, after) in [(true, "新文件夹", "旧文件夹"), (false, "旧文件夹", "新文件夹")] {
        let mut editor = app.world_mut().resource_mut::<SceneEditorState>();
        editor.undo_requested = undoing;
        editor.redo_requested = !undoing;
        app.world_mut().run_system(history).unwrap();
        assert_branch(&app, before); // 首帧只准备部分成员，树行仍指向当前分支。
        app.world_mut().run_system(history).unwrap();
        assert_branch(&app, after);
        finish(&mut app);

        let draft = app.world().resource::<EditorAuthoringSession>().draft.as_ref().unwrap();
        assert!(draft.object_folders.contains(after));
        assert!(draft.placements.placements.iter().all(|record| record.editor.group == after));
        assert_eq!(app.world().resource::<SceneObjectState>().name, after);
    }
}

#[test]
fn group_capture_is_bounded_and_adopts_one_complete_history() {
    let mut session = session(300, "旧组");
    let mut editor = SceneEditorState::default();
    let original = session.draft.as_ref().unwrap().placements.clone();
    let mut request = pending(
        &session,
        ObjectAction::AssignGroup,
        ObjectTargets::Group("旧组".into()),
    );
    assert!(!advance_management(&mut request, &session).unwrap());
    assert_eq!(request.cursor, 128);
    assert!(adopt_management(&mut request, &mut session, &mut editor).is_err());
    assert_eq!(
        session.draft.as_ref().unwrap().placements.placements,
        original.placements
    );
    assert!(!advance_management(&mut request, &session).unwrap());
    assert!(advance_management(&mut request, &session).unwrap());
    let (count, _, batch) = adopt_management(&mut request, &mut session, &mut editor).unwrap();
    assert_eq!(count, 300);
    let mut state = SceneObjectState::default();
    state.publish_metadata(&session, batch);
    let browser = EditorGltfBrowserState::default();
    for written in [0, 128, 256] {
        let draft = session.draft.as_ref().unwrap();
        assert_eq!(draft.placements.placements.iter().filter(|record| record.editor.group == "村口").count(), written);
        assert!(draft.placements.placements.iter().all(|record|
            super::effective_metadata(Some(&state), &session, record).group == "村口"));
        state.write_metadata(&mut session, &browser, None);
    }
    assert!(!state.busy());
    assert_eq!(session.undo.len(), 1);
    assert_eq!(session.scene_objects_revision, 1);
    assert_eq!(session.placement_structure_revision, 0);
    assert_metadata_history(&mut session, &original);
}

#[test]
fn stale_capture_and_corrupt_history_never_apply_a_prefix() {
    let mut session = session(130, "旧组");
    let mut request = pending(
        &session,
        ObjectAction::ToggleLocked,
        ObjectTargets::Group("旧组".into()),
    );
    assert!(!advance_management(&mut request, &session).unwrap());
    session.revision += 1;
    assert!(advance_management(&mut request, &session).is_err());
    assert!(
        session
            .draft
            .as_ref()
            .unwrap()
            .placements
            .placements
            .iter()
            .all(|record| !record.editor.locked)
    );
    let mut request = pending(
        &session,
        ObjectAction::AssignGroup,
        ObjectTargets::Indices(vec![0, 1]),
    );
    assert!(advance_management(&mut request, &session).unwrap());
    let mut editor = SceneEditorState::default();
    apply_management(&mut request, &mut session, &mut editor);
    // 拒收时通过正式后台槽退休已验证的候选。
    bevy::tasks::AsyncComputeTaskPool::get_or_init(Default::default);
    session.draft.as_mut().unwrap().placements.placements[1].id = "另一对象".into();
    let editor = replay_metadata(&mut session, true);
    assert_eq!(editor.status, "场景对象历史目标已经变化");
    assert_eq!(session.undo.len(), 1);
    assert_eq!(session.draft.as_ref().unwrap().placements.placements[0].editor.group, "村口");
}

#[test]
fn group_history_validates_in_batches_and_publishes_before_record_writeback() {
    let mut app = app(300, "整组");
    app.add_plugins(AssetPlugin::default())
        .init_resource::<crate::ui::placement_instances::PlacementInstanceIndex>();
    crate::viewport::placement_move::interaction_tests::batch_undo_resources(&mut app);
    app.world_mut().resource_mut::<EditorGltfBrowserState>().selected_group = Some("整组".into());
    press(&mut app, ObjectAction::ToggleLocked);
    finish(&mut app);
    let history = app.world_mut().register_system(crate::authoring::apply_undo_redo);
    for undoing in [true, false] {
        let mut editor = app.world_mut().resource_mut::<SceneEditorState>();
        editor.undo_requested = undoing;
        editor.redo_requested = !undoing;
        for step in 0..3 {
            app.world_mut().run_system(history).unwrap();
            let session = app.world().resource::<EditorAuthoringSession>();
            let objects = app.world().resource::<SceneObjectState>();
            let draft = session.draft.as_ref().unwrap();
            assert!(draft.placements.placements.iter().all(|record| record.editor.locked == undoing));
            assert_eq!(session.undo.len(), usize::from(undoing != (step == 2)));
            let published = if step == 2 { !undoing } else { undoing };
            assert!(draft.placements.placements.iter().all(|record|
                super::effective_metadata(Some(objects), session, record).locked == published));
        }
        app.update();
        let session = app.world().resource::<EditorAuthoringSession>();
        let draft = session.draft.as_ref().unwrap();
        assert_eq!(draft.placements.placements.iter().filter(|record| record.editor.locked != undoing).count(), 128);
        finish(&mut app);
    }

    // 同名场景的作者所有者换代时，即使外部缓存未推进数值修订，也不能继续旧的历史请求。
    app.world_mut().resource_mut::<SceneEditorState>().undo_requested = true;
    app.world_mut().run_system(history).unwrap();
    assert!(app.world().resource::<SceneObjectState>().busy());
    app.world_mut().resource_mut::<EditorAuthoringSession>().placement_deletions = Default::default();
    app.update();
    let session = app.world().resource::<EditorAuthoringSession>();
    assert!(session.draft.as_ref().unwrap().placements.placements.iter().all(|record| record.editor.locked));
    assert_eq!(session.undo.len(), 1);
    assert!(session.redo.is_empty());
    assert!(!app.world().resource::<SceneEditorState>().undo_requested);
}

#[test]
fn name_changes_preserve_complete_records_and_empty_names_restore_default() {
    let mut session = session(1, "村口");
    let before = session.draft.as_ref().unwrap().placements.placements[0].clone();
    let mut editor = SceneEditorState::default();
    let mut request = pending(
        &session,
        ObjectAction::Rename,
        ObjectTargets::Indices(vec![0]),
    );
    advance_management(&mut request, &session).unwrap();
    apply_management(&mut request, &mut session, &mut editor);
    let mut after = session.draft.as_ref().unwrap().placements.placements[0].clone();
    assert_eq!(after.editor.name, "村口路灯");
    let json = serde_json::to_string(&after).unwrap();
    assert_eq!(
        serde_json::from_str::<feathrise_scene_content::ScenePlacementRecord>(&json).unwrap(),
        after
    );
    after.editor = before.editor.clone();
    assert_eq!(after, before);
    let mut request = pending(
        &session,
        ObjectAction::Rename,
        ObjectTargets::Indices(vec![0]),
    );
    request.name.clear();
    advance_management(&mut request, &session).unwrap();
    apply_management(&mut request, &mut session, &mut editor);
    assert!(
        session.draft.as_ref().unwrap().placements.placements[0]
            .editor
            .name
            .is_empty()
    );
}

#[test]
fn group_toggle_can_restore_all_members_and_selection_skips_protected_objects() {
    let mut session = session(3, "村口");
    let mut editor = SceneEditorState::default();
    for expected in [true, false] {
        let mut request = pending(
            &session,
            ObjectAction::ToggleHidden,
            ObjectTargets::Group("村口".into()),
        );
        advance_management(&mut request, &session).unwrap();
        apply_management(&mut request, &mut session, &mut editor);
        assert!(
            session
                .draft
                .as_ref()
                .unwrap()
                .placements
                .placements
                .iter()
                .all(|r| r.editor.hidden == expected)
        );
    }
    Arc::make_mut(&mut session.draft.as_mut().unwrap().placements.placements[0].editor).locked =
        true;
    Arc::make_mut(&mut session.draft.as_mut().unwrap().placements.placements[1].editor).hidden =
        true;
    let mut request = pending(
        &session,
        ObjectAction::SelectGroup,
        ObjectTargets::Group("村口".into()),
    );
    assert!(advance_management(&mut request, &session).unwrap());
    assert_eq!(request.selected.len(), 1);
    assert_eq!(request.selected[0].id, "object-2");
}

#[test]
fn static_patch_selection_group_uses_world_origin_and_skips_missing_source() {
    use feathrise_scene_content::{ScenePlacementTerrainPatch, SceneTerrainDescriptor, SceneTerrainKind, SceneTerrainObject, TerrainId, TerrainObjectTransform};
    let mut session = session(3, "三维地形组");
    let source = SceneTerrainObject {
        clipmap_stitches: default(), mesh_lod: None,
        id: TerrainId::parse("group-selection-source").unwrap(), display_name: "目录选择夹具".into(), enabled: true,
        transform: TerrainObjectTransform { translation: [41.0, 6.0, -17.0], yaw_degrees: -29.0,
            pitch_degrees: 11.0, roll_degrees: 7.0, scale: [2.0, 3.0, 4.0] },
        world_min: [0.0; 2], world_max: [64.0; 2],
        terrain: SceneTerrainDescriptor { kind: SceneTerrainKind::SparseClipmap, ..SceneTerrainDescriptor::empty() },
        voxel: None, surface_path: None, vegetation_path: None, water_path: None, puddles: None,
    };
    let world = {
        let draft = session.draft.as_mut().unwrap();
        let record = &mut draft.placements.placements[0];
        record.terrain_patch = Some(ScenePlacementTerrainPatch { terrain_id: Some(source.id.clone()), ..default() });
        let world = source.transform.as_transform().transform_point(Vec3::from_array(record.translation));
        let invalid = &mut draft.placements.placements[1];
        invalid.terrain_patch = Some(ScenePlacementTerrainPatch { terrain_id: Some(TerrainId::parse("missing-source").unwrap()), ..default() });
        draft.manifest.terrains = Some(vec![source].into());
        world
    };
    let mut request = pending(&session, ObjectAction::SelectGroup, ObjectTargets::Group("三维地形组".into()));
    assert!(advance_management(&mut request, &session).unwrap());
    assert_eq!(request.selected.len(), 2);
    assert_eq!(request.selected[0].id, "object-0");
    assert!(request.selected[0].position.abs_diff_eq(world, 0.0001));
    assert_eq!(request.selected[1].id, "object-2");
    assert_eq!(request.selected[1].position, Vec3::new(5.0, 4.0, 5.0));
    assert!(session.undo.is_empty());
}

#[test]
fn f12_and_close_button_cancel_unadopted_management_without_dirty_data() {
    for via_key in [true, false] {
        let mut app = app(300, "村口");
        let request = pending(
            app.world().resource::<EditorAuthoringSession>(),
            ObjectAction::ToggleHidden,
            ObjectTargets::Group("村口".into()),
        );
        app.world_mut().resource_mut::<SceneObjectState>().pending = Some(request);
        app.update();
        assert!(app.world().resource::<SceneObjectState>().busy());
        if via_key {
            app.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .press(KeyCode::F12);
        } else {
            app.world_mut().spawn((
                feathrise_editor_ui::EditorButtonClick::triggered(), UiInteraction::Pressed,
                crate::components::SceneEditorActionButton(crate::types::EditorAction::Close),
            ));
        }
        app.update();
        assert!(app.world().resource::<SceneEditorState>().close_requested);
        assert!(!app.world().resource::<SceneObjectState>().busy());
        let session = app.world().resource::<EditorAuthoringSession>();
        assert!(session.undo.is_empty());
        assert!(
            session
                .draft
                .as_ref()
                .unwrap()
                .placements
                .placements
                .iter()
                .all(|r| !r.editor.hidden)
        );
    }
}

#[test]
fn hidden_roots_restore_on_close_and_preserve_external_deletion() {
    let mut app = app(2, "村口");
    let records = app
        .world()
        .resource::<EditorAuthoringSession>()
        .draft
        .as_ref()
        .unwrap()
        .placements
        .clone();
    let map = records.scene_id.clone();
    let roots: Vec<_> = records
        .placements
        .iter()
        .map(|r| {
            app.world_mut()
                .spawn((
                    feathrise_scene::ScenePlacementInstance::new(&map, r),
                    Visibility::Inherited,
                ))
                .id()
        })
        .collect();
    press(&mut app, ObjectAction::ToggleHidden);
    finish(&mut app);
    app.update();
    assert_eq!(
        *app.world().get::<Visibility>(roots[0]).unwrap(),
        Visibility::Hidden
    );
    app.world_mut()
        .entity_mut(roots[0])
        .insert(Visibility::Hidden); // 正式删除/退役仍拥有隐藏意图。
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .request_close();
    app.update();
    assert_eq!(
        *app.world().get::<Visibility>(roots[0]).unwrap(),
        Visibility::Hidden
    );
    assert_eq!(
        *app.world().get::<Visibility>(roots[1]).unwrap(),
        Visibility::Inherited
    );
    assert!(
        app.world()
            .resource::<visibility::ObjectVisibilityState>()
            .restored()
    );
}

#[test]
fn locking_keeps_tree_management_available_but_blocks_transform_targets() {
    let mut app = app(1, "村口");
    press(&mut app, ObjectAction::ToggleLocked);
    finish(&mut app);
    assert!(
        crate::ui::placement_transform::selected_target(
            app.world().resource::<EditorGltfBrowserState>(),
            app.world().resource::<EditorAuthoringSession>()
        )
        .is_none()
    );
    assert_eq!(
        app.world()
            .resource::<EditorGltfBrowserState>()
            .selected_placement_id
            .as_deref(),
        Some("object-0")
    );
    press(&mut app, ObjectAction::ToggleLocked);
    finish(&mut app);
    assert!(
        crate::ui::placement_transform::selected_target(
            app.world().resource::<EditorGltfBrowserState>(),
            app.world().resource::<EditorAuthoringSession>()
        )
        .is_some()
    );
}

#[test]
fn closing_restores_at_most_64_roots_each_frame_and_reopening_reapplies_flags() {
    let mut app = app(130, "村口");
    let (map, records) = {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        for record in &mut session.draft.as_mut().unwrap().placements.placements {
            Arc::make_mut(&mut record.editor).hidden = true;
        }
        let draft = session.draft.as_ref().unwrap();
        (draft.scene_id.clone(), draft.placements.placements.clone())
    };
    let roots: Vec<_> = records
        .iter()
        .map(|r| {
            app.world_mut()
                .spawn((
                    feathrise_scene::ScenePlacementInstance::new(&map, r),
                    Visibility::Inherited,
                ))
                .id()
        })
        .collect();
    for _ in 0..4 {
        app.update();
    }
    assert!(
        roots
            .iter()
            .all(|&root| *app.world().get::<Visibility>(root).unwrap() == Visibility::Hidden)
    );
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .request_close();
    app.update();
    assert_eq!(
        roots
            .iter()
            .filter(|&&root| *app.world().get::<Visibility>(root).unwrap() == Visibility::Inherited)
            .count(),
        64
    );
    assert!(
        !app.world()
            .resource::<visibility::ObjectVisibilityState>()
            .restored()
    );
    app.update();
    app.update();
    assert!(
        app.world()
            .resource::<visibility::ObjectVisibilityState>()
            .restored()
    );
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .close_requested = false;
    for _ in 0..4 {
        app.update();
    }
    assert!(
        roots
            .iter()
            .all(|&root| *app.world().get::<Visibility>(root).unwrap() == Visibility::Hidden)
    );
}

#[test]
fn metadata_is_editor_only_and_default_is_selectable() {
    let metadata = feathrise_scene_content::ScenePlacementEditorMetadata::default();
    assert!(metadata.selectable());
    assert!(metadata.is_empty());
}

#[test]
fn scene_context_menu_metadata_uses_only_the_frozen_object_and_one_reversible_history() {
    use crate::ui::scene_context_menu::{SceneContextMenuState, SceneMenuAction, SceneObjectKey, SceneObjectRequest, SceneObjectTarget};
    for action in [SceneMenuAction::Rename, SceneMenuAction::Visibility, SceneMenuAction::Lock] {
        let mut app = app(3, "原分组");
        let session = app.world().resource::<EditorAuthoringSession>();
        let draft = session.draft.as_ref().unwrap();
        let original = draft.placements.clone();
        let mut menu = SceneContextMenuState::default();
        menu.ready = Some(SceneObjectRequest { target: SceneObjectTarget { scene_id: draft.scene_id.clone(),
            revision: session.revision, key: SceneObjectKey::Placement { index: 2, id: "object-2".into(), mesh: None },
            name: String::new(), hidden: false, locked: false, copyable: true }, action, name: "村口 铜灯".into() });
        app.insert_resource(menu);
        app.update();
        app.world_mut().resource_mut::<SceneContextMenuState>().ready = None;
        finish(&mut app);
        let session = app.world().resource::<EditorAuthoringSession>();
        let records = &session.draft.as_ref().unwrap().placements.placements;
        assert_eq!(&records[..2], &original.placements[..2]);
        match action {
            SceneMenuAction::Rename => assert_eq!(records[2].editor.name, "村口 铜灯"),
            SceneMenuAction::Visibility => assert!(records[2].editor.hidden),
            SceneMenuAction::Lock => assert!(records[2].editor.locked),
            _ => unreachable!(),
        }
        assert_eq!(session.undo.len(), 1);
        assert_metadata_history(&mut app.world_mut().resource_mut::<EditorAuthoringSession>(), &original);
    }
}

/// 真实贴地入口及活动根共享给选组拒收与元数据成功两侧，避免用手改Y代替派生采用。
fn following_group_app(count: usize, group: &str) -> (App, Vec<Entity>) {
    use feathrise_scene_content::ScenePlacementHeightMode;

    let mut app = app(count, group);
    app.add_plugins(bevy::asset::AssetPlugin::default())
        .init_asset::<bevy::world_serialization::WorldAsset>()
        .init_resource::<crate::ui::placement_instances::PlacementInstanceIndex>()
        .init_resource::<crate::authoring::TerrainBrushStroke>()
        .init_resource::<crate::authoring::WaterBrushStroke>()
        .insert_resource(feathrise_editor_placement::GROUNDING)
        .init_resource::<crate::authoring::PlacementTerrainFollowState>()
        .add_observer(crate::ui::placement_instances::register_placement_instance_root)
        .add_observer(crate::ui::placement_instances::unregister_placement_instance_root);
    let (map, records) = {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        let terrain = crate::authoring::test_support::test_clipmap_draft(Arc::new(vec![2;121]), session.terrain_revision);
        let draft = session.draft.as_mut().unwrap();
        draft.manifest.terrain = terrain.manifest.terrain;
        draft.manifest.terrains = terrain.manifest.terrains;
        draft.terrain_ground = terrain.terrain_ground; // 贴地专用夹具使用已采用Clipmap真实三角面，不借GLB内存字段冒充来源。
        for (index, record) in session.draft.as_mut().unwrap().placements.placements.iter_mut().enumerate() {
            record.height_mode = ScenePlacementHeightMode::FollowTerrain;
            record.terrain_offset = 1.0 + index as f32 * 0.001;
        }
        let draft = session.draft.as_ref().unwrap();
        (draft.scene_id.clone(), draft.placements.placements.clone())
    };
    let roots: Vec<_> = records.iter().map(|record| app.world_mut().spawn((
        Transform::from_translation(record.translation.into()), Visibility::Inherited,
        feathrise_scene::ScenePlacementInstance::new(&map, record),
    )).id()).collect();
    {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        for (record, root) in records.iter().zip(&roots) {
            session.placement_previews.insert(record.id.clone(), *root);
        }
    }
    (app, roots)
}

/// 只推进正式后台贴地的一批采用，保留130项测试中128+2的真实边界，不执行对象管理帧。
fn follow_one_batch(app: &mut App) {
    use bevy::ecs::system::RunSystemOnce;
    let expected = app.world().resource::<EditorAuthoringSession>().placement_derived_pose_revision.wrapping_add(1);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        app.world_mut().run_system_once(crate::authoring::reconcile_following_placements).unwrap();
        let revision = app.world().resource::<EditorAuthoringSession>().placement_derived_pose_revision;
        if revision == expected { break; }
        assert!(std::time::Instant::now() < deadline, "真实贴地worker未按批次采用");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[test]
fn select_group_rejects_cached_world_anchors_after_real_derived_follow_between_capture_frames() {
    use crate::viewport::multi_select::SelectedMember;

    // 130项迫使真实SelectGroup跨越128项预算；旧选集保持一项，便于证明失败没有发布新组。
    let (mut app, roots) = following_group_app(130, "迟到贴地组");
    let (records, revisions, derived_revision) = {
        let session = app.world().resource::<EditorAuthoringSession>();
        (session.draft.as_ref().unwrap().placements.placements.clone(),
            (session.revision, session.placement_structure_revision, session.terrain_revision),
            session.placement_derived_pose_revision)
    };
    app.world_mut().resource_scope(|world, mut selection: Mut<PlacementSelectionSet>| {
        let record = &records[129];
        selection.publish(vec![SelectedMember { id: record.id.clone(), index: 129,
            position: record.translation.into() }], world.resource::<EditorAuthoringSession>());
    });
    let (old_members, old_center, old_selection_revision) = {
        let selection = app.world().resource::<PlacementSelectionSet>();
        (selection.members.clone(), selection.center, selection.revision)
    };
    {
        let mut browser = app.world_mut().resource_mut::<EditorGltfBrowserState>();
        browser.selected_group = Some("迟到贴地组".into());
        browser.selected_placement_id = None;
    }
    press(&mut app, ObjectAction::SelectGroup);
    app.update();
    {
        let state = app.world().resource::<SceneObjectState>();
        let pending = state.pending.as_ref().expect("真实目录按钮应进入分帧SelectGroup");
        assert_eq!(pending.cursor, 128);
        assert_eq!(pending.selected.len(), 128);
        assert!(pending.selected.iter().all(|member| member.position.y == 4.0));
    }

    // 不手改Y或修订；同一高度地形的迟到派生结果由正式后台分两次采用，各次仍不超过128项。
    follow_one_batch(&mut app);
    {
        let session = app.world().resource::<EditorAuthoringSession>();
        let current = &session.draft.as_ref().unwrap().placements.placements;
        assert_eq!(current.iter().filter(|record| record.translation[1] != 4.0).count(), 128);
        assert_eq!(session.placement_derived_pose_revision, derived_revision.wrapping_add(1));
        assert_eq!((session.revision, session.placement_structure_revision, session.terrain_revision), revisions);
    }
    follow_one_batch(&mut app);
    let derived = {
        let session = app.world().resource::<EditorAuthoringSession>();
        assert_eq!(session.placement_derived_pose_revision, derived_revision.wrapping_add(2));
        assert_eq!((session.revision, session.placement_structure_revision, session.terrain_revision), revisions);
        let current = session.draft.as_ref().unwrap().placements.placements.clone();
        for (record, root) in current.iter().zip(&roots) {
            assert_eq!(record.translation[1], 2.0 + record.terrain_offset);
            assert_eq!(app.world().get::<Transform>(*root).unwrap().translation.y, record.translation[1]);
        }
        current
    };
    app.update();
    let selection = app.world().resource::<PlacementSelectionSet>();
    assert!(Arc::ptr_eq(&selection.members, &old_members),
        "不能把首批128项旧Y与末批2项新Y发布成盖有新派生代次的完整组选择");
    assert_eq!(selection.center, old_center);
    assert_eq!(selection.revision, old_selection_revision);
    assert!(!app.world().resource::<SceneObjectState>().busy(), "派生换代应取消旧捕获");
    let session = app.world().resource::<EditorAuthoringSession>();
    assert_eq!(session.draft.as_ref().unwrap().placements.placements, derived);
    assert_eq!((session.revision, session.placement_structure_revision, session.terrain_revision), revisions);
    assert!(session.undo.is_empty());
    assert!(session.redo.is_empty());
    assert!(!app.world().resource::<SceneEditorState>().dirty);
}

#[test]
fn select_group_rejects_independent_terrain_revision_between_production_capture_frames() {
    use crate::viewport::multi_select::SelectedMember;

    let mut app = app(130, "地形换代组");
    let original = app.world().resource::<EditorAuthoringSession>()
        .draft.as_ref().unwrap().placements.clone();
    app.world_mut().resource_scope(|world, mut selection: Mut<PlacementSelectionSet>| {
        let record = &original.placements[129];
        selection.publish(vec![SelectedMember { id: record.id.clone(), index: 129,
            position: record.translation.into() }], world.resource::<EditorAuthoringSession>());
    });
    let (old_members, old_center, old_revision, old_ticket) = {
        let selection = app.world().resource::<PlacementSelectionSet>();
        (selection.members.clone(), selection.center, selection.revision,
            (selection.scene_id.clone(), selection.author_revision, selection.structure_revision,
                selection.terrain_revision, selection.derived_pose_revision, selection.ready))
    };
    {
        let mut browser = app.world_mut().resource_mut::<EditorGltfBrowserState>();
        browser.selected_group = Some("地形换代组".into());
        browser.selected_placement_id = None;
    }
    press(&mut app, ObjectAction::SelectGroup);
    app.update();
    {
        let pending = app.world().resource::<SceneObjectState>().pending.as_ref().unwrap();
        assert_eq!(pending.cursor, 128);
        assert_eq!(pending.selected.len(), 128);
    }
    // 独立推进源地形身份，刻意保持作者、结构与迟到贴地身份不变，隔离地形判代门。
    {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        session.terrain_revision = session.terrain_revision.wrapping_add(1);
        assert_eq!((session.revision, session.placement_structure_revision,
            session.placement_derived_pose_revision), (old_ticket.1, old_ticket.2, old_ticket.4));
    }
    app.update();
    let selection = app.world().resource::<PlacementSelectionSet>();
    assert!(Arc::ptr_eq(&selection.members, &old_members));
    assert_eq!(selection.center, old_center);
    assert_eq!(selection.revision, old_revision);
    assert_eq!((selection.scene_id.clone(), selection.author_revision, selection.structure_revision,
        selection.terrain_revision, selection.derived_pose_revision, selection.ready), old_ticket);
    assert!(!app.world().resource::<SceneObjectState>().busy());
    let session = app.world().resource::<EditorAuthoringSession>();
    assert_eq!(session.draft.as_ref().unwrap().placements.placements, original.placements);
    assert!(session.undo.is_empty());
    assert!(session.redo.is_empty());
    assert!(!app.world().resource::<SceneEditorState>().dirty);
}

#[test]
fn group_metadata_completes_one_reversible_history_after_real_derived_follow_between_capture_frames() {
    let (mut app, roots) = following_group_app(130, "贴地元数据组");
    let (author_revision, structure_revision, terrain_revision, derived_revision) = {
        let session = app.world().resource::<EditorAuthoringSession>();
        (session.revision, session.placement_structure_revision, session.terrain_revision,
            session.placement_derived_pose_revision)
    };
    {
        let mut browser = app.world_mut().resource_mut::<EditorGltfBrowserState>();
        browser.selected_group = Some("贴地元数据组".into());
        browser.selected_placement_id = None;
    }
    press(&mut app, ObjectAction::ToggleLocked);
    app.update();
    {
        let pending = app.world().resource::<SceneObjectState>().pending.as_ref().unwrap();
        assert_eq!(pending.cursor, 128);
        assert_eq!(pending.changes.len(), 128);
    }
    // 同一批真实派生采用会使选组过期，但锁定只捕获元数据Arc，应继续提交且保留新姿态。
    follow_one_batch(&mut app);
    follow_one_batch(&mut app);
    let derived = {
        let session = app.world().resource::<EditorAuthoringSession>();
        assert_eq!(session.placement_derived_pose_revision, derived_revision.wrapping_add(2));
        assert_eq!((session.revision, session.placement_structure_revision, session.terrain_revision),
            (author_revision, structure_revision, terrain_revision));
        let records = session.draft.as_ref().unwrap().placements.clone();
        for (record, root) in records.placements.iter().zip(&roots) {
            assert_eq!(record.translation[1], 2.0 + record.terrain_offset);
            assert_eq!(app.world().get::<Transform>(*root).unwrap().translation.y, record.translation[1]);
            assert!(!record.editor.locked, "尚未完整收集时不能应用元数据前缀");
        }
        records
    };
    finish(&mut app);
    let session = app.world().resource::<EditorAuthoringSession>();
    let records = &session.draft.as_ref().unwrap().placements.placements;
    assert!(records.iter().all(|record| record.editor.locked));
    for (record, before) in records.iter().zip(&derived.placements) {
        let mut without_metadata_change = record.clone();
        without_metadata_change.editor = before.editor.clone();
        assert_eq!(&without_metadata_change, before, "元数据事务必须保留完整派生后记录");
    }
    assert_eq!(session.undo.len(), 1);
    assert!(session.redo.is_empty());
    assert_eq!(session.revision, author_revision.wrapping_add(1));
    assert_eq!(session.placement_structure_revision, structure_revision);
    assert_eq!(session.terrain_revision, terrain_revision);
    assert_eq!(session.placement_derived_pose_revision, derived_revision.wrapping_add(2));
    assert!(app.world().resource::<SceneEditorState>().dirty);
    let EditorCommand::SceneObjectsChanged(change) = &session.undo[0] else {
        panic!("跨帧元数据管理应只生成一条完整历史");
    };
    assert_eq!(change.changes.len(), 130);
    assert_metadata_history(&mut app.world_mut().resource_mut::<EditorAuthoringSession>(), &derived);
}
