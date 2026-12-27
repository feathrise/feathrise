//! 真实活动实例与 CPU 高度页驱动采集、后台建索引及采用，不代替 GPU 加载验收。
use super::{CursorGroundSnapshot, TerrainGroundSnapshot, resources::TerrainGroundCapture, systems};
use crate::{
    authoring::{EditorAuthoringSession, test_heightfield_draft},
    resources::SceneEditorState,
    ui::terrain_objects::TerrainObjectsEditorState,
};
use bevy::{ecs::schedule::common_conditions::not, prelude::*, tasks::AsyncComputeTaskPool};
use feathrise_scene::{
    ClipmapGroundHit, DynamicClipmapGroundSurface, SubsceneActive, SubsceneInstance,
    runtime_test_support,
};
use feathrise_scene_content::{SceneContentRegistry, SceneTerrainDescriptor, SceneTerrainKind, TerrainId};
use feathrise_scene_core::residency::{
    InstanceResourceTable, ResidentSceneToken, SceneResidencyActivity, SceneSourceFrame,
};
use std::{sync::Arc, time::{Duration, Instant}};

type Surfaces = InstanceResourceTable<DynamicClipmapGroundSurface>;

fn scene(count: usize) -> (App, Vec<Entity>) {
    let mut draft = test_heightfield_draft(Arc::new(vec![0; 121]));
    let map = draft.scene_id.clone();
    let mut source = draft.manifest.terrain_objects_for_edit()[0].clone();
    source.terrain.kind = SceneTerrainKind::SparseClipmap;
    source.world_max = [96., 64.];
    let objects: Arc<[_]> = (0..count).map(|index| {
        let mut object = source.clone();
        object.id = TerrainId::parse(format!("ground-{index}")).unwrap();
        object
    }).collect();
    draft.manifest.terrains = Some(objects.clone());
    draft.manifest.terrain = SceneTerrainDescriptor::empty();
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .insert_resource(SceneEditorState { open: true, selected_scene_id: Some(map.clone()), ..default() })
        .insert_resource(EditorAuthoringSession { draft: Some(draft), terrain_revision: 7, ..default() })
        .insert_resource(SceneResidencyActivity { enabled: true, active: Some(ResidentSceneToken(1)), ..default() })
        .init_resource::<TerrainObjectsEditorState>()
        .init_resource::<TerrainGroundCapture>()
        .init_resource::<super::TerrainGroundCursor>()
        .configure_sets(Update, crate::SceneEditorSystemSet::Tasks.run_if(crate::scene_residency::document_active))
        .add_systems(Update, systems::capture.in_set(crate::SceneEditorSystemSet::Tasks))
        .add_systems(Update, super::suspend_ground.after(crate::SceneEditorSystemSet::Tasks)
            .run_if(not(crate::scene_residency::document_active)));
    let world = app.world_mut();
    let roots = runtime_test_support::install_active_terrain_instances(world, &map, &objects);
    let mut sources = InstanceResourceTable::<SceneContentRegistry>::default();
    let mut surfaces = Surfaces::default();
    let ground = runtime_test_support::clipmap_height_query_fixture(map, 1);
    for &entity in &roots {
        sources.values.entry(entity).or_default();
        surfaces.values.entry(entity).or_default().snapshot = Some(ground.clone());
    }
    world.insert_resource(sources);
    world.insert_resource(surfaces);
    (app, roots)
}

fn published(app: &App) -> Option<&Arc<TerrainGroundSnapshot>> {
    app.world().resource::<EditorAuthoringSession>().draft.as_ref().unwrap().terrain_ground.as_ref()
}

fn poll_build(app: &mut App) {
    let deadline = Instant::now() + Duration::from_secs(5);
    assert!(app.world().resource::<TerrainGroundCapture>().work.is_some());
    while app.world().resource::<TerrainGroundCapture>().work.is_some() {
        assert!(Instant::now() < deadline, "地面索引后台任务未收口");
        app.update();
        std::thread::yield_now();
    }
}

#[test]
fn empty_active_scene_publishes_a_complete_index_without_inventing_a_floor() {
    let (mut app, _) = scene(0);
    app.update();
    poll_build(&mut app);
    let ground = published(&app).expect("空场景也要完成索引采用");
    assert!(ground.versions.is_empty());
    assert_eq!(ground.ray_visible_checked(Vec3::Y, Vec3::NEG_Y, &Default::default()), Ok(None));
}

#[test]
fn review_never_publishes_a_partial_index_or_a_changed_last_surface() {
    for change in ["pose", "ready", "generation"] {
        let (mut app, _) = scene(17);
        app.update();
        let state = app.world().resource::<TerrainGroundCapture>();
        assert_eq!(state.capture.as_ref().unwrap().inputs.len(), 16);
        assert!(state.work.is_none());
        app.update();
        poll_build(&mut app);
        let capture = app.world().resource::<TerrainGroundCapture>().capture.as_ref().unwrap();
        assert_eq!(capture.review.as_ref().unwrap().1, 16);
        assert!(published(&app).is_none());
        let last = capture.cursor.unwrap();
        match change {
            "pose" => { app.world_mut().entity_mut(last).insert(SceneSourceFrame::from_transform(Transform::from_xyz(1., 0., 0.))); }
            "ready" => app.world_mut().resource_mut::<Surfaces>().values.get_mut(&last).unwrap().snapshot.as_mut().unwrap().ready = false,
            _ => app.world_mut().get_mut::<SubsceneInstance>(last).unwrap().generation += 1,
        }
        app.update();
        assert!(published(&app).is_none(), "最后一个地形的 {change} 已失效，整份索引须作废");
    }
}

#[test]
fn unchanged_index_skips_second_review_and_only_retires_when_withdrawn() {
    let (mut app, _) = scene(17);
    app.init_resource::<crate::authoring::AuthoringRetirement>();
    app.update();
    app.update();
    poll_build(&mut app);
    app.update(); // 首次采用必须完成剩余一项复核。
    let old = Arc::downgrade(published(&app).unwrap());
    app.update();
    app.update();
    poll_build(&mut app);
    assert!(app.world().resource::<TerrainGroundCapture>().capture.is_none());
    assert!(Arc::ptr_eq(published(&app).unwrap(), &old.upgrade().unwrap()));
    assert_eq!(old.strong_count(), 1, "同版刷新不得重复占用回收队列");
    app.world_mut().resource_mut::<SceneResidencyActivity>().switching = true;
    app.update();
    assert!(published(&app).is_none());
    assert_eq!(old.strong_count(), 1, "撤下的最后一份索引应交给后台回收");
    app.world_mut().remove_resource::<crate::authoring::AuthoringRetirement>();
    assert!(old.upgrade().is_none());
}

#[test]
fn interrupted_batch_or_residency_does_not_revive_a_delayed_build() {
    for switching in [true, false] {
        let (mut app, roots) = scene(1);
        app.update();
        let batch = app.world().get::<SubsceneInstance>(roots[0]).unwrap().batch;
        let (release, wait) = std::sync::mpsc::channel();
        let mut state = app.world_mut().resource_mut::<TerrainGroundCapture>();
        let task = state.work.take().unwrap();
        state.work = Some(AsyncComputeTaskPool::get().spawn(async move {
            let built = task.await;
            let _ = wait.recv(); // 只延迟真实后台结果，不绕过冻结和采用门。
            built
        }));
        if switching {
            app.world_mut().resource_mut::<SceneResidencyActivity>().switching = true;
        } else {
            app.world_mut().entity_mut(batch).remove::<SubsceneActive>();
        }
        app.update();
        let state = app.world().resource::<TerrainGroundCapture>();
        assert!(state.capture.is_none() && state.work.is_some());
        app.world_mut().resource_mut::<SceneResidencyActivity>().switching = false;
        app.world_mut().entity_mut(batch).insert_if_new(SubsceneActive);
        release.send(()).unwrap();
        poll_build(&mut app);
        assert!(published(&app).is_none(), "恢复原活动身份也不能重放旧回执");
        app.update();
        poll_build(&mut app);
        assert_eq!(published(&app).unwrap().revision, 7);
    }
}

#[test]
fn replacing_the_resident_with_the_same_map_withdraws_the_old_ground_immediately() {
    for restore_same in [false, true] {
        let (mut app, _) = scene(1);
        app.update();
        poll_build(&mut app);
        let old = published(&app).unwrap().clone();
        if restore_same {
            app.world_mut().resource_mut::<SceneResidencyActivity>().switching = true;
            app.update();
            assert!(published(&app).is_none());
            app.world_mut().resource_mut::<SceneResidencyActivity>().switching = false;
        } else {
            app.world_mut().resource_mut::<SceneResidencyActivity>().active = Some(ResidentSceneToken(2));
        }
        app.update();
        assert!(published(&app).is_none());
        poll_build(&mut app);
        let new = published(&app).unwrap();
        assert_eq!(old.epoch == new.epoch, restore_same);
        assert!(!old.same_ground(new));
        assert_eq!(new.generation, old.generation + 1);
    }
}

#[test]
fn replacing_a_manifest_at_the_same_revision_requires_a_fresh_index() {
    let (mut app, _) = scene(1);
    app.update();
    poll_build(&mut app);
    let first = published(&app).unwrap().clone();
    let replacement = {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        let draft = session.draft.as_mut().unwrap();
        let objects: Arc<[_]> = draft.manifest.terrains.as_ref().unwrap().to_vec().into();
        draft.manifest.terrains = Some(objects.clone());
        objects
    };
    app.update();
    assert!(published(&app).is_none());
    poll_build(&mut app);
    let refreshed = published(&app).unwrap();
    assert!(refreshed.uses_manifest(&replacement));
    assert_eq!(first.revision, refreshed.revision);
    assert!(!first.same_ground(refreshed));
}

#[test]
fn paging_and_cold_authority_adoption_keep_only_the_content_ticket() {
    let (mut app, roots) = scene(1);
    let map = app.world().resource::<SceneEditorState>().selected_scene_id.clone().unwrap();
    let (cold, adopt) = runtime_test_support::cold_clipmap_height_query_fixture(map, 1);
    let point = Vec2::new(47., 31.);
    assert_eq!(cold.sample_authoritative_surface(point), ClipmapGroundHit::WaitingForHeight);
    app.world_mut().resource_mut::<Surfaces>().values.get_mut(&roots[0]).unwrap().snapshot = Some(cold);
    app.update();
    let mut page = adopt();
    page.revision[2] += 1;
    assert!(matches!(page.sample_authoritative_surface(point), ClipmapGroundHit::Hit(_)));
    app.world_mut().resource_mut::<Surfaces>().values.get_mut(&roots[0]).unwrap().snapshot = Some(page);
    poll_build(&mut app);
    let first = published(&app).unwrap();
    let ticket = CursorGroundSnapshot::capture(first);
    let released = Arc::downgrade(first);
    app.update();
    poll_build(&mut app);
    assert!(released.upgrade().is_none(), "排队点击不应保留旧查询页");
    assert!(ticket == CursorGroundSnapshot::capture(published(&app).unwrap()));
}
