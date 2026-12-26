//! 用正式子场景实例表、CPU 坡面和选择后台任务验证迟到结果，不模拟 GPU 加载。
use super::*;
use bevy::ecs::{schedule::common_conditions::not, system::RunSystemOnce};
use crate::authoring::test_heightfield_draft;
use feathrise_editor_scene_queries::subscenes::PickActivity;
use feathrise_scene::{DynamicClipmapGroundSurface, SubsceneActive, SubsceneInstance, runtime_test_support};
use feathrise_scene_content::{SceneId, SceneInstanceId, SceneInstancePlacement, SceneTerrainKind, TerrainId};
use feathrise_scene_core::residency::InstanceResourceTable;
use std::{sync::Arc, time::{Duration, Instant}};

type Surfaces = InstanceResourceTable<DynamicClipmapGroundSurface>;

fn click(count: usize, direction: Dir3) -> (App, Vec<Entity>) {
    click_with_root(count, direction, None)
}

fn click_with_root(count: usize, direction: Dir3, root_ready: Option<bool>) -> (App, Vec<Entity>) {
    click_with_visibility(count, direction, root_ready, false)
}

fn click_with_visibility(count: usize, direction: Dir3, root_ready: Option<bool>, hidden: bool) -> (App, Vec<Entity>) {
    let mut draft = test_heightfield_draft(Arc::new(vec![0; 121]));
    if root_ready.is_some() || hidden { draft.manifest.terrain.kind = SceneTerrainKind::SparseClipmap; }
    let map = draft.scene_id.clone();
    let source = SceneId::parse("MAP-child").unwrap();
    let references: Arc<[_]> = (0..count).map(|index| SceneInstancePlacement {
        id: SceneInstanceId::parse(format!("child-{index}")).unwrap(),
        source_scene_id: source.clone(), label: format!("子图 {index}"), transform: default(),
    }).collect();
    draft.manifest.subscenes = references.clone();
    let mut app = App::new();
    let mut modes = ViewportModeState::default();
    modes.filter = SelectionFilter::Placements;
    app.add_plugins((MinimalPlugins, feathrise_editor_selection::SelectionPlugin))
        .insert_resource(SceneEditorState { open: true, selected_scene_id: Some(map.clone()), ..default() })
        .insert_resource(EditorAuthoringSession { draft: Some(draft), revision: 7, ..default() })
        .insert_resource(modes)
        .init_resource::<SceneInteractionState>()
        .insert_resource(LayerCandidateState { selected: Some(LayerTarget::Placement("keep".into())), ..default() })
        .add_systems(Update, (
            poll_layer_candidates.run_if(crate::scene_residency::document_active),
            crate::authoring::terrain_ground::suspend_ground.run_if(not(crate::scene_residency::document_active)),
        ).chain());
    let world = app.world_mut();
    if hidden {
        world.resource_mut::<SceneEditorState>().terrain_hidden = Arc::new([TerrainId::legacy()].into());
    }
    runtime_test_support::install_active_terrain_instances(world, &map, &[]);
    let mut surfaces = Surfaces::default();
    let ground = runtime_test_support::clipmap_height_query_fixture(source, 1);
    let roots = references.iter().map(|reference| {
        let entity = runtime_test_support::install_active_subscene_instance(world, &map, reference);
        surfaces.values.entry(entity).or_default().snapshot = Some(ground.clone());
        entity
    }).collect();
    world.insert_resource(surfaces);
    if let Some(ready) = root_ready {
        let mut root = runtime_test_support::clipmap_height_query_fixture(map.clone(), 1);
        root.ready = ready;
        world.init_resource::<DynamicClipmapGroundSurface>();
        world.resource_mut::<DynamicClipmapGroundSurface>().snapshot = Some(root);
    }
    let (capture, ground_stamp) = world.run_system_once(move |activity: PickActivity, ground: PickGround,
        session: Res<EditorAuthoringSession>, editor: Res<SceneEditorState>|
        (activity.stamp(&map, &references), ground.stamp(&session.draft.as_ref().unwrap().manifest,
            &editor.terrain_hidden, false).unwrap())).unwrap();
    let key = identity(world.resource(), world.resource(), 0, SelectionFilter::Placements).unwrap();
    let hidden = world.resource::<SceneEditorState>().terrain_hidden.clone();
    let mut state = world.resource_mut::<LayerCandidateState>();
    state.request(key, Ray3d::new(Vec3::new(47., 64., 31.), direction), None,
        Vec2::ZERO, ground_stamp, 1., None);
    let request = state.request.as_mut().unwrap();
    request.subscenes = capture;
    request.hidden_terrains = hidden;
    (app, roots)
}

fn finish(app: &mut App) -> &LayerCandidateState {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let state = app.world().resource::<LayerCandidateState>();
        if state.task.is_none() && state.request.is_none() { break; }
        assert!(Instant::now() < deadline, "子场景后台点选未收口");
        app.update();
        std::thread::yield_now();
    }
    app.world().resource()
}

fn discarded(app: &mut App) {
    let state = finish(app);
    assert_eq!(state.selected, Some(LayerTarget::Placement("keep".into())));
    assert!(state.identity.is_none() && state.apply.is_none() && state.candidates.is_empty());
    assert!(!state.clear_objects, "旧空命中不能清除当前选择");
}

#[test]
fn missing_root_blocks_a_visible_sparse_root_but_not_a_glb() {
    let (mut app, _) = click(0, Dir3::NEG_Y);
    let accepted = |ground: PickGround, session: Res<EditorAuthoringSession>, editor: Res<SceneEditorState>|
        ground.stamp(&session.draft.as_ref().unwrap().manifest, &editor.terrain_hidden, false).is_some();
    assert!(app.world_mut().run_system_once(accepted).unwrap());
    let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
    session.draft.as_mut().unwrap().manifest.terrain.kind = SceneTerrainKind::SparseClipmap;
    assert!(!app.world_mut().run_system_once(accepted).unwrap());
}

#[test]
fn hidden_root_neither_occludes_a_lower_child_nor_requires_height_pages() {
    for (hidden, ready) in [(false, Some(true)), (true, Some(true)), (true, Some(false)), (true, None)] {
        let (mut app, roots) = click_with_visibility(1, Dir3::NEG_Y, ready, hidden);
        // 两个坡面原本同高。下移子图后，只有可见的根地形才能挡住它。
        *app.world_mut().get_mut::<GlobalTransform>(roots[0]).unwrap() =
            GlobalTransform::from_translation(Vec3::NEG_Y * 15.);
        let state = finish(&mut app);
        assert_eq!(state.clear_objects, !hidden);
        assert_eq!(state.apply, hidden.then(|| LayerTarget::Subscene("child-0".into())));
    }
}

#[test]
fn showing_the_root_again_discards_a_click_queued_while_hidden() {
    let (mut app, _) = click_with_visibility(1, Dir3::NEG_Y, None, true);
    app.update();
    assert!(app.world().resource::<LayerCandidateState>().task.is_some());
    app.world_mut().resource_mut::<SceneEditorState>().terrain_hidden = default();
    discarded(&mut app);
}

#[test]
fn hidden_root_water_keeps_depth_identity_without_ground_occlusion() {
    let target = LayerTarget::RootWater(crate::types::WaterAuthoringFeatureKind::StillWater, "lake".into());
    for change_height in [false, true] {
        let (mut app, _) = click_with_visibility(0, Dir3::NEG_Y, Some(true), true);
        let world = app.world_mut();
        let stamp = world.run_system_once(|ground: PickGround, session: Res<EditorAuthoringSession>, editor: Res<SceneEditorState>|
            ground.stamp(&session.draft.as_ref().unwrap().manifest, &editor.terrain_hidden, true).unwrap()).unwrap();
        assert!(stamp.clipmap().is_none(), "静水承托面不能当作可见地形");
        world.resource_mut::<ViewportModeState>().filter = SelectionFilter::Water;
        let mut state = world.resource_mut::<LayerCandidateState>();
        let request = state.request.as_mut().unwrap();
        request.identity.filter = SelectionFilter::Water;
        request.ground_stamp = stamp;
        request.water_candidates.push(LayerCandidate {
            target: target.clone(), label: "静水".into(), author_index: Some(0), rank: 0, distance: 80.,
        });
        app.update();
        assert!(app.world().resource::<LayerCandidateState>().task.is_some());
        let mut root = app.world_mut().resource_mut::<DynamicClipmapGroundSurface>();
        if change_height {
            let scene = root.snapshot.as_ref().unwrap().scene_id.clone();
            root.snapshot = Some(runtime_test_support::clipmap_height_query_fixture(scene, 2));
            discarded(&mut app);
        } else {
            root.snapshot.as_mut().unwrap().revision[2] += 1;
            assert_eq!(finish(&mut app).apply.as_ref(), Some(&target));
        }
    }
}

#[test]
fn returning_to_the_same_resident_scene_cannot_revive_a_suspended_click() {
    use feathrise_scene_core::residency::SceneResidencyActivity;
    for started in [false, true] {
        let (mut app, _) = click(1, Dir3::NEG_Y);
        if started { app.update(); }
        let ticket = app.world().resource::<LayerCandidateState>().ticket;
        app.insert_resource(SceneResidencyActivity { switching: true, ..default() });
        app.update();
        let state = app.world().resource::<LayerCandidateState>();
        assert_ne!(state.ticket, ticket);
        assert_eq!(state.task.is_some(), started, "暂停不能丢弃正在执行的任务句柄");
        app.world_mut().resource_mut::<SceneResidencyActivity>().switching = false;
        discarded(&mut app);
    }
}

#[test]
fn root_clipmap_content_or_residency_change_discards_a_queued_hit_and_miss() {
    use feathrise_scene_core::residency::{ResidentSceneToken, SceneResidencyActivity};
    for direction in [Dir3::NEG_Y, Dir3::Y] {
        let (mut app, _) = click_with_root(1, direction, Some(true));
        app.update();
        assert!(app.world().resource::<LayerCandidateState>().task.is_some());
        let mut root = app.world_mut().resource_mut::<DynamicClipmapGroundSurface>();
        let scene = root.snapshot.as_ref().unwrap().scene_id.clone();
        root.snapshot = Some(runtime_test_support::clipmap_height_query_fixture(scene, 2));
        discarded(&mut app);

        // 没有子场景时，父图的驻留身份也必须独立使在途结果失效。
        let (mut app, _) = click_with_root(0, direction, Some(true));
        app.update();
        app.insert_resource(SceneResidencyActivity {
            enabled: true, active: Some(ResidentSceneToken(7)), ..default()
        });
        discarded(&mut app);
    }
}

#[test]
fn root_clipmap_paging_keeps_the_frozen_click() {
    let (mut app, _) = click_with_root(1, Dir3::NEG_Y, Some(true));
    app.update();
    let mut root = app.world_mut().resource_mut::<DynamicClipmapGroundSurface>();
    let surface = root.snapshot.as_mut().unwrap();
    surface.revision[2] += 1;
    surface.missing_pages[0].x ^= 1;
    assert_eq!(finish(&mut app).apply, Some(LayerTarget::Subscene("child-0".into())));
}

#[test]
fn root_clipmap_waiting_or_failure_keeps_the_previous_selection() {
    for ready in [false, true] {
        let (mut app, _) = click_with_root(0, Dir3::NEG_Y, Some(ready));
        if ready {
            // 非有限坐标走 SDK 的真实失败分支，不能把错误解释为空白点击。
            app.world_mut().resource_mut::<LayerCandidateState>().request.as_mut().unwrap().ray.origin.x = f32::NAN;
        }
        discarded(&mut app);
        let status = &app.world().resource::<SceneEditorState>().status;
        assert!(status.contains(if ready { "查询失败" } else { "尚未就绪" }), "{status}");
    }
}

#[test]
fn current_ground_survives_camera_paging_and_publishes_all_siblings_together() {
    let (mut app, roots) = click(3, Dir3::NEG_Y);
    app.update();
    assert!(app.world().resource::<LayerCandidateState>().task.is_none());
    app.update();
    assert!(app.world().resource::<LayerCandidateState>().task.is_some());
    // 仅观察中心变动，无作者高度和拓扑修改，不得丢掉本次真实点击。
    app.world_mut().resource_mut::<Surfaces>().values.get_mut(&roots[0]).unwrap()
        .snapshot.as_mut().unwrap().revision[2] += 1;
    let state = finish(&mut app);
    assert_eq!(state.candidates.len(), 3);
    assert_eq!(state.apply, Some(LayerTarget::Subscene("child-0".into())));
}

#[test]
fn same_scene_batch_replacement_before_or_during_capture_discards_hits_and_misses() {
    for direction in [Dir3::NEG_Y, Dir3::Y] {
        for started in [false, true] {
            let (mut app, roots) = click(3, direction);
            // 首次轮询前和分帧捕获中都只能使用点击时所见的批次，不能在新批次重放旧射线。
            if started { app.update(); }
            let world = app.world_mut();
            let old = world.get::<SubsceneInstance>(roots[0]).unwrap().batch;
            world.entity_mut(old).remove::<SubsceneActive>();
            let next = world.spawn(SubsceneActive).id();
            for root in roots { world.get_mut::<SubsceneInstance>(root).unwrap().batch = next; }
            discarded(&mut app);
        }
    }
}

#[test]
fn first_capture_refuses_another_runtime_scene_even_with_the_same_batch() {
    let (mut app, _) = click(1, Dir3::NEG_Y);
    // 目标场景已切换而旧实体还未回收。不能把明确的异图状态降级为没有运行时证据。
    app.insert_resource(feathrise_scene::SubsceneRuntimeStatus {
        root_scene_id: Some(SceneId::parse("MAP-other").unwrap()),
        ..default()
    });
    discarded(&mut app);
}

fn confirmed_child() -> (App, Vec<Entity>, Option<LayerTarget>) {
    use crate::viewport::content_selection::apply_layer_candidate;
    let (mut app, roots) = click(2, Dir3::NEG_Y);
    app.init_resource::<crate::resources::SceneCursorHit>()
        .init_resource::<crate::resources::EditorViewportSelectionState>()
        .init_resource::<crate::ui::sidebars::SceneEditorSidebarState>()
        .init_resource::<crate::ui::gltf_browser::EditorGltfBrowserState>()
        .init_resource::<crate::viewport::SelectedPlacementViewportState>()
        .init_resource::<crate::viewport::SelectedWaterViewportState>()
        .init_resource::<crate::viewport::SelectedPortalViewportState>();
    assert_eq!(finish(&mut app).candidates.len(), 2);
    let world = app.world_mut();
    world.run_system_once(apply_layer_candidate).unwrap();
    let first = Some(LayerTarget::Subscene("child-0".into()));
    assert_eq!(world.resource::<LayerCandidateState>().selected, first);
    (app, roots, first)
}

#[test]
fn suspended_card_cannot_switch_selection_after_returning_to_the_same_scene() {
    use feathrise_scene_core::residency::SceneResidencyActivity;
    let (mut app, _, first) = confirmed_child();
    app.insert_resource(SceneResidencyActivity { switching: true, ..default() });
    app.update();
    app.world_mut().resource_mut::<SceneResidencyActivity>().switching = false;
    app.update();
    let state = app.world().resource::<LayerCandidateState>();
    assert_eq!(state.selected, first);
    assert!(state.candidates.is_empty() && state.candidate_ticket.is_none());
}

#[test]
fn child_candidate_card_loses_credit_when_the_same_batch_republishes_ground() {
    use crate::viewport::content_selection::{apply_layer_candidate, layer_candidate_interactions, layer_ui::CandidateAction};
    let (mut app, roots, first) = confirmed_child();
    let world = app.world_mut();
    // 子图地面发布只推进活动标记的 changed 刻度，父图 epoch 的 added 保持不动。
    let batch = world.get::<SubsceneInstance>(roots[0]).unwrap().batch;
    world.get_mut::<SubsceneActive>(batch).unwrap().set_changed();
    world.spawn((feathrise_editor_ui::UiInteraction::Pressed, feathrise_editor_ui::EditorButtonClick::triggered(),
        CandidateAction::Select(1), BackgroundColor::default()));
    world.run_system_once(layer_candidate_interactions).unwrap();
    assert_eq!(world.resource::<LayerCandidateState>().apply_candidate_index, Some(1));
    world.run_system_once(apply_layer_candidate).unwrap();
    let state = world.resource::<LayerCandidateState>();
    assert_eq!(state.selected, first);
    assert!(state.candidates.is_empty());
}

#[test]
fn same_batch_republication_during_review_does_not_release_partial_candidates() {
    let (mut app, roots) = click(3, Dir3::NEG_Y);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        app.update();
        let state = app.world().resource::<LayerCandidateState>();
        assert!(state.candidates.is_empty() && state.apply.is_none());
        if state.request.as_ref().is_some_and(|r| r.subscenes.deferred.is_some()) { break; }
        assert!(Instant::now() < deadline, "未进入分帧复核");
        std::thread::yield_now();
    }
    // 保留同一批次实体和作者版本，撤销再采用也不能续接上一批次的复核游标。
    let world = app.world_mut();
    let batch = world.get::<SubsceneInstance>(roots[0]).unwrap().batch;
    world.entity_mut(batch).remove::<SubsceneActive>().insert(SubsceneActive);
    discarded(&mut app);
}

#[test]
fn late_hit_and_miss_lose_credit_on_retirement_pose_or_content_replacement() {
    enum Change { Retire, Generation, Path, Pose, Ground }
    for direction in [Dir3::NEG_Y, Dir3::Y] {
        for change in [Change::Retire, Change::Generation, Change::Path, Change::Pose, Change::Ground] {
            let (mut app, roots) = click(1, direction);
            app.update();
            // 调度和轮询分属两次更新，即使 worker 已完成，也必定先发生下面的换代。
            let world = app.world_mut();
            assert!(world.resource::<LayerCandidateState>().task.is_some());
            let root = roots[0];
            let instance = world.get::<SubsceneInstance>(root).unwrap().clone();
            match change {
                Change::Retire => { world.entity_mut(instance.batch).remove::<SubsceneActive>(); }
                Change::Generation => world.get_mut::<SubsceneInstance>(root).unwrap().generation += 1,
                Change::Path => world.get_mut::<SubsceneInstance>(root).unwrap().path.instances
                    .push(SceneInstanceId::parse("nested").unwrap()),
                Change::Pose => *world.get_mut::<GlobalTransform>(root).unwrap() = GlobalTransform::from_translation(Vec3::X),
                Change::Ground => world.resource_mut::<Surfaces>().values.get_mut(&root).unwrap().snapshot =
                    Some(runtime_test_support::clipmap_height_query_fixture(instance.source_scene_id, 2)),
            }
            discarded(&mut app);
        }
    }
}
