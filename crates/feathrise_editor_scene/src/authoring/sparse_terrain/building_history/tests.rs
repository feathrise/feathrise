//! 使用独占临时作者场景验证建筑与四页高度的完整历史事务，不启动GPU。
use super::*;
use crate::authoring::{BuildingPlacementChange, commands::BuildingSparseTerrainChange};
use bevy::ecs::system::RunSystemOnce;
use feathrise_scene_content::{ScenePlacementHeightMode, ScenePlacementRecord, SparseTerrainPreparedEdit};

#[path = "tests/support.rs"]
mod support; // 独占临时作者源与真实后台任务的共用夹具。
use support::*;
#[path = "tests/lifecycle.rs"]
mod lifecycle; // 来源失败、等待、切换场景和保存门回归独立维护。
#[path = "tests/deletion_reader.rs"]
mod deletion_reader; // 完整高度候选等待删除表读侧，释放后才共同采用。

#[test]
fn scoped_building_sparse_history_keeps_its_object_and_rejects_equal_pixels_under_another_id() {
    let (mut app, root, record, changes) = fixture();
    let placement = BuildingPlacementChange::Added {
        record_index: 0,
        record: record.clone(),
    };
    let edit = prepare(&mut app, changes.clone(), true);
    let applied = apply(&mut app, placement.clone(), edit).unwrap();
    app.world_mut()
        .resource_mut::<EditorAuthoringSession>()
        .undo
        .push(EditorCommand::TerrainCanvas {
            id: feathrise_scene_content::TerrainId::legacy(),
            command: std::sync::Arc::new(EditorCommand::BuildingSparseTerrainChanged(Box::new(
                BuildingSparseTerrainChange {
                    placement,
                    heights: applied,
                },
            ))),
        });
    replay_in_background(&mut app, true);
    assert!(
        matches!(app.world().resource::<EditorAuthoringSession>().redo.last(),
        Some(EditorCommand::TerrainCanvas { id, .. }) if *id == feathrise_scene_content::TerrainId::legacy())
    );
    replay_in_background(&mut app, false);
    assert!(
        matches!(app.world().resource::<EditorAuthoringSession>().undo.last(),
        Some(EditorCommand::TerrainCanvas { id, .. }) if *id == feathrise_scene_content::TerrainId::legacy())
    );
    let request = request(&mut app, true);
    let edit = prepare(&mut app, changes.clone(), false);
    // 保留同一 Arc 与建筑差分，只改变对象ID；完成门必须拒绝整笔，不得先改任何一侧。
    let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
    let index = session.undo.len() - 1;
    session.undo.update(index, |command| {
        if let EditorCommand::TerrainCanvas { id, .. } = command {
            *id = feathrise_scene_content::TerrainId::parse("other-canvas").unwrap();
        }
    });
    app.world_mut()
        .resource_mut::<SparseTerrainAuthoringState>()
        .building_history_ready = Some((request, Ok(edit)));
    app.world_mut()
        .resource_mut::<EditorAuthoringSession>()
        .saving = true;
    app.world_mut()
        .run_system_once(poll_sparse_building_history)
        .unwrap();
    let session = app.world().resource::<EditorAuthoringSession>();
    assert_eq!(
        session.draft.as_ref().unwrap().placements.placements,
        [record]
    );
    assert_eq!(session.undo.len(), 1);
    assert!(session.redo.is_empty());
    assert!(!session.saving);
    for change in changes.iter() {
        assert_eq!(
            app.world()
                .resource::<SparseTerrainAuthoringState>()
                .author
                .as_ref()
                .unwrap()
                .sample_grid_encoded(change.x, change.z)
                .unwrap(),
            Some(change.after)
        );
    }
    drop(app);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn sparse_added_building_and_four_pages_undo_redo_together_and_keep_placement_save_responsibility()
{
    let (mut app, root, record, changes) = fixture();
    let placement = BuildingPlacementChange::Added {
        record_index: 0,
        record: record.clone(),
    };
    let edit = prepare(&mut app, changes.clone(), true);
    let applied = apply(&mut app, placement.clone(), edit).unwrap();
    app.world_mut()
        .resource_mut::<EditorAuthoringSession>()
        .undo
        .push(EditorCommand::BuildingSparseTerrainChanged(Box::new(
            BuildingSparseTerrainChange {
                placement,
                heights: applied,
            },
        )));
    assert_eq!(
        app.world()
            .resource::<SparseHeightLiveOverride>()
            .tile_count(),
        4
    );
    assert_eq!(app.world().resource::<EditorAuthoringSession>().revision, 1); // 建筑与地形不是两次作者操作。
    assert!(
        app.world()
            .resource::<EditorAuthoringSession>()
            .has_non_sparse_scene_changes()
    ); // 高度成功落盘后仍需保存placements JSON。
    replay_in_background(&mut app, true);
    let session = app.world().resource::<EditorAuthoringSession>();
    assert!(
        session
            .draft
            .as_ref()
            .unwrap()
            .placements
            .placements
            .is_empty()
    );
    assert!(session.placement_previews.is_empty());
    assert_eq!(session.redo.len(), 1);
    assert!(session.undo.is_empty());
    assert_eq!(
        app.world()
            .resource::<SparseTerrainAuthoringState>()
            .sample_loaded_world_height(0., 0.),
        Some(0.)
    );
    replay_in_background(&mut app, false);
    let session = app.world().resource::<EditorAuthoringSession>();
    assert_eq!(
        session.draft.as_ref().unwrap().placements.placements,
        [record]
    );
    assert_eq!(
        (
            session.revision,
            session.terrain_revision,
            session.placement_structure_revision
        ),
        (3, 3, 3)
    );
    assert!(!session.draft.as_ref().unwrap().terrain_dirty);
    assert!(session.sparse_terrain_dirty);
    assert_eq!(session.placement_previews.len(), 1);
    assert_eq!(session.undo.len(), 1);
    assert!(session.redo.is_empty());
    let state = app.world().resource::<SparseTerrainAuthoringState>();
    for change in changes.iter() {
        assert_eq!(
            state
                .author
                .as_ref()
                .unwrap()
                .sample_grid_encoded(change.x, change.z)
                .unwrap(),
            Some(change.after)
        );
    }
    drop(app);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn sparse_move_history_restores_complete_record_and_rejects_stale_world_without_partial_height() {
    use crate::{types::EditorAction::{Redo, Undo}, ui::action_availability::scene_history_tip};
    use feathrise_scene::{ScenePlacementInstance, runtime_test_support::pending_placement_instance};
    let (mut app, root, mut before, changes) = fixture();
    before.translation = [4., 0., 4.];
    before.yaw_degrees = 90.;
    app.world_mut()
        .resource_mut::<EditorAuthoringSession>()
        .draft
        .as_mut()
        .unwrap()
        .placements
        .placements
        .push(before.clone());
    app.world_mut().run_system_once(|mut session: ResMut<EditorAuthoringSession>, editor: Res<SceneEditorState>| {
        session.confirm_history_start(&editor);
    }).unwrap();
    // 建筑沿用已采用批次的碰撞根。同 ID 的待采用候选必须保留独立快照。
    let draft = app.world().resource::<EditorAuthoringSession>().draft.as_ref().unwrap();
    let scene = draft.scene_id.clone();
    let bounds = draft.manifest.world_bounds().unwrap();
    let pose = before.validated_transform(&scene, bounds).unwrap();
    app.add_observer(crate::ui::placement_instances::register_placement_instance_root);
    let (instance, gate) = pending_placement_instance(&scene, &before);
    let active = app.world_mut().spawn((instance, pose, Visibility::Inherited)).id();
    gate.activate();
    let (candidate, _next_gate) = pending_placement_instance(&scene, &before);
    let pending = app.world_mut().spawn((candidate, pose, Visibility::Hidden)).id();
    let check_root = |world: &World, expected: &ScenePlacementRecord| {
        let instance = world.get::<ScenePlacementInstance>(active).unwrap();
        assert!(instance.is_active() && instance.matches_record(&scene, expected));
        assert_eq!(*world.get::<Transform>(active).unwrap(), expected.validated_transform(&scene, bounds).unwrap());
        assert_eq!(world.get::<Visibility>(active), Some(&Visibility::Inherited));
        assert!(world.resource::<EditorAuthoringSession>().placement_previews.is_empty());
        let candidate = world.get::<ScenePlacementInstance>(pending).unwrap();
        assert!(candidate.is_pending() && candidate.matches_record(&scene, &before));
        assert_eq!(world.get::<Transform>(pending), Some(&pose));
        assert_eq!(world.get::<Visibility>(pending), Some(&Visibility::Hidden));
    };
    check_root(app.world(), &before);
    let mut after = before.clone();
    after.translation = [0., 5., 0.];
    after.yaw_degrees = 0.;
    let placement = BuildingPlacementChange::Changed {
        record_index: 0,
        before: before.clone(),
        after: after.clone(),
    };
    let edit = prepare(&mut app, changes.clone(), true);
    let applied = apply(&mut app, placement.clone(), edit).unwrap();
    check_root(app.world(), &after);
    app.world_mut()
        .resource_mut::<EditorAuthoringSession>()
        .undo
        .push(EditorCommand::BuildingSparseTerrainChanged(Box::new(
            BuildingSparseTerrainChange {
                placement,
                heights: applied,
            },
        )));
    let expected = (Some(0), Some("移动 · platform-house + 整平地基".to_owned()));
    assert_eq!(scene_history_tip(app.world(), Undo), expected);
    // 保存或换源接管后，同 ID 不等于同一建筑。失配时保留四页、画面与原栈顶，原根恢复后仍可撤销。
    let current = app.world().get::<ScenePlacementInstance>(active).unwrap().clone();
    let mut other = after.clone();
    other.asset_path = "gltf/other.glb".into();
    app.world_mut().entity_mut(active).insert(ScenePlacementInstance::new(&scene, &other));
    replay_in_background(&mut app, true);
    let session = app.world().resource::<EditorAuthoringSession>();
    assert_eq!(session.revision, 1);
    assert_eq!(session.draft.as_ref().unwrap().placements.placements[0], after);
    assert!(session.placement_previews.is_empty() && session.redo.is_empty());
    assert_eq!(scene_history_tip(app.world(), Undo), expected);
    assert!(app.world().get::<ScenePlacementInstance>(active).unwrap().matches_record(&scene, &other));
    assert_eq!(app.world().get::<Transform>(active).unwrap().translation.to_array(), after.translation);
    let sparse = app.world().resource::<SparseTerrainAuthoringState>();
    for change in changes.iter() {
        assert_eq!(sparse.author.as_ref().unwrap().sample_grid_encoded(change.x, change.z).unwrap(), Some(change.after));
    }
    app.world_mut().entity_mut(active).insert(current);
    replay_in_background(&mut app, true);
    check_root(app.world(), &before);
    assert!(app.world().resource::<SceneEditorState>().dirty);
    assert!(app.world().resource::<EditorAuthoringSession>().sparse_terrain_dirty);
    assert_eq!(scene_history_tip(app.world(), Redo), expected);
    assert_eq!(
        app.world()
            .resource::<EditorAuthoringSession>()
            .draft
            .as_ref()
            .unwrap()
            .placements
            .placements.as_slice(),
        std::slice::from_ref(&before)
    );
    assert_eq!(
        app.world()
            .resource::<EditorAuthoringSession>()
            .placement_structure_revision,
        0
    );
    replay_in_background(&mut app, false);
    check_root(app.world(), &after);
    assert_eq!(scene_history_tip(app.world(), Undo), expected);
    assert_eq!(
        app.world()
            .resource::<EditorAuthoringSession>()
            .draft
            .as_ref()
            .unwrap()
            .placements
            .placements.as_slice(),
        std::slice::from_ref(&after)
    );
    // 完成值就绪后记录被外部修改但修订未推进，也必须按完整起点拒绝整笔恢复。
    let request = request(&mut app, true);
    let edit = prepare(&mut app, changes.clone(), false);
    app.world_mut()
        .resource_mut::<SparseTerrainAuthoringState>()
        .building_history_ready = Some((request, Ok(edit)));
    app.world_mut()
        .resource_mut::<EditorAuthoringSession>()
        .draft
        .as_mut()
        .unwrap()
        .placements
        .placements[0]
        .translation[0] = 1.;
    app.world_mut()
        .run_system_once(poll_sparse_building_history)
        .unwrap();
    let session = app.world().resource::<EditorAuthoringSession>();
    assert_eq!(session.undo.len(), 1);
    assert!(session.redo.is_empty());
    assert_eq!(session.revision, 3);
    check_root(app.world(), &after); // 过期拒绝后，既有画面也不能部分回退。
    gate.retire();
    assert!(!app.world().get::<ScenePlacementInstance>(active).unwrap().is_active());
    assert_eq!(scene_history_tip(app.world(), Undo), expected);
    assert!(
        app.world()
            .resource::<SceneEditorState>()
            .status
            .contains("保留原栈顶")
    );
    for change in changes.iter() {
        assert_eq!(
            app.world()
                .resource::<SparseTerrainAuthoringState>()
                .author
                .as_ref()
                .unwrap()
                .sample_grid_encoded(change.x, change.z)
                .unwrap(),
            Some(change.after)
        );
    }
    drop(app);
    std::fs::remove_dir_all(root).unwrap();
}
