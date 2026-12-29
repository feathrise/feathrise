//! 用实际地形查询验证编辑器边界，不安装地图插件或复制高度算法。
use crate::terrain_ground::TerrainGroundSnapshot;
use bevy::prelude::Vec3;
use feathrise_editor_scene_model::io::{NewSceneTerrainMode, creation_input::{
    DEFAULT_BASE_HEIGHT, DEFAULT_HEIGHT_SCALE, SceneDimensions,
}};
use feathrise_scene::{ClipmapGroundHit, TerrainQueryGeometry, runtime_test_support};
use feathrise_scene_content::{SceneId, TerrainId, TerrainObjectTransform};
use feathrise_scene_core::residency::SceneSourceFrame;

#[test]
fn same_manifest_with_a_new_solver_invalidates_old_ground_tickets() {
    use crate::terrain_ground::GroundOperations;
    use feathrise_scene_queries::TerrainObjectRaySnapshot;

    static FIRST: GroundOperations = GroundOperations::new::<TerrainObjectRaySnapshot>();
    static NEXT: GroundOperations = GroundOperations::new::<TerrainObjectRaySnapshot>();
    let map = SceneId::parse("MAP-ground").unwrap();
    let objects: std::sync::Arc<[feathrise_scene_content::SceneTerrainObject]> = Default::default();
    let refresh = |solver, old| TerrainGroundSnapshot::refresh(
        solver, old, map.clone(), 1, objects.clone(), Vec::new(), Default::default(),
    ).unwrap();
    let before = refresh(&FIRST, None);
    let current = refresh(&NEXT, Some(before.clone()));
    assert!(current.uses_solver(&NEXT));
    assert!(!current.same_ground(&before));
    assert_eq!(current.generation, before.generation.wrapping_add(1));
}

#[test]
fn centimeter_scene_dimensions_are_accepted_by_runtime_collision() {
    // 与场景表单的厘米级输入回归配对，运行时验收只在此依赖正式碰撞校验器。
    for [width, length] in [[0.01_f32, 0.01], [0.01, 0.37], [1.0, 63.999]] {
        let dims = SceneDimensions::for_mode(NewSceneTerrainMode::SparseClipmap, width, length, 0.125).unwrap();
        let spec = feathrise_scene_content::SparseHeightSpec::from_resolution(
            dims.world_min, dims.world_max, dims.terrain_height_resolution,
            DEFAULT_BASE_HEIGHT, DEFAULT_HEIGHT_SCALE,
        ).unwrap();
        let collision = feathrise_scene_content::default_collision_lods_for_resolution(dims.terrain_height_resolution);
        feathrise_scene_terrain::layered::validate_layered_collision_settings(&spec, &collision).unwrap();
    }
}

#[test]
fn ground_support_waits_for_the_author_page_before_binding_a_layer() {
    let scene = SceneId::parse("MAP-ground").unwrap();
    let id = TerrainId::parse("slope").unwrap();
    let pose = TerrainObjectTransform::default();
    let frame = SceneSourceFrame::from_transform(pose.as_transform());
    let snapshot = |generation, ground| TerrainGroundSnapshot::test_queries(
        scene.clone(), generation, [(id.clone(), pose, TerrainQueryGeometry::Clipmap(ground, frame), [5; 32])],
    );
    let (cold, adopt) = runtime_test_support::cold_clipmap_height_query_fixture(scene.clone(), 0);
    let pending = snapshot(1, cold);
    assert_eq!(pending.support_status(22., 12., None), ClipmapGroundHit::WaitingForHeight);
    assert!(pending.support_identity(22., 12., None).is_err());
    assert_eq!(pending.support_with::<feathrise_scene_queries::TerrainObjectRaySnapshot>(22., 12., None, None),
        Err(ClipmapGroundHit::WaitingForHeight));
    // 由真实查询发出的页请求驱动发布；新快照不得回填旧任务持有的冷页。
    let ready = snapshot(2, adopt());
    let ClipmapGroundHit::Hit(point) = ready.support_status(22., 12., None) else { panic!("正式页未能提供承托"); };
    assert_eq!(ready.support_on(&id, 22., 12., point.y + 1.), ClipmapGroundHit::Hit(point));
    assert_eq!(pending.support_on(&id, 22., 12., point.y + 1.), ClipmapGroundHit::WaitingForHeight);
    assert_eq!(ready.support_on(&TerrainId::parse("removed").unwrap(), 22., 12., point.y + 1.), ClipmapGroundHit::Miss);
    assert_eq!(ready.support_identity(22., 12., None).unwrap(), Some((id, point.y)));
    assert_eq!(ready.support_status(-20., 12., None), ClipmapGroundHit::Miss);
    assert_eq!(ready.support_status(f32::NAN, 12., None), ClipmapGroundHit::Failed);
    assert_eq!(pending.support_status(22., 12., None), ClipmapGroundHit::WaitingForHeight);
}

#[test]
fn formal_ray_waits_for_cold_foreground_even_if_hover_can_see_rear_ground() {
    let map = SceneId::parse("MAP-stacked").unwrap();
    let back = TerrainId::parse("back").unwrap();
    let front = TerrainId::parse("front").unwrap();
    let ready = runtime_test_support::clipmap_height_query_fixture(map.clone(), 1);
    let mut cold = ready.clone();
    cold.ready = false; // 点击走显示三角面，缺的是显示高度，不是独立的作者 Mip 0 页。
    let surface = |id, y, ground| {
        let pose = TerrainObjectTransform { translation: [0., y, 0.], ..Default::default() };
        let frame = SceneSourceFrame::from_transform(pose.as_transform());
        (id, pose, TerrainQueryGeometry::Clipmap(ground, frame), [1; 32])
    };
    let snapshot = TerrainGroundSnapshot::test_queries(map, 1, [
        surface(back.clone(), 0., ready), surface(front.clone(), 3., cold),
    ]);
    let origin = Vec3::new(47., 64., 31.);
    let visible = Default::default();
    // 光标和逐像素刷草共用同一求解，前景缺页不得让后层进入正式写入。
    assert_eq!(snapshot.visibility_with::<feathrise_scene_queries::TerrainObjectRaySnapshot>(origin, Vec3::NEG_Y, &visible),
        snapshot.ray_visibility(origin, Vec3::NEG_Y, &visible));
    let rear = snapshot.ray_visible(origin, Vec3::NEG_Y, &visible).unwrap();
    assert_eq!(rear.0, back);
    let click = |hidden: &_| snapshot.ray_visible_checked(origin, Vec3::NEG_Y, hidden);
    assert_eq!(click(&visible), Err(ClipmapGroundHit::WaitingForHeight));
    assert_eq!(click(&[back].into()), Err(ClipmapGroundHit::WaitingForHeight));
    assert_eq!(click(&[front].into()), Ok(Some(rear)));
    assert_eq!(snapshot.ray_visible_checked(Vec3::NAN, Vec3::NEG_Y, &visible), Err(ClipmapGroundHit::Failed));
}

#[test]
fn missing_child_snapshot_distinguishes_sparse_sources_from_mesh_only_instances() {
    use crate::subscenes::{PickActivity, PickInputs, Progress};
    use bevy::{ecs::system::RunSystemOnce, prelude::*};
    use feathrise_scene::{DynamicClipmapGroundSurface, TerrainObjectInstance};
    use feathrise_scene_content::{SceneContentHandles, SceneContentRegistry, SceneInstanceId,
        SceneInstancePlacement, SceneManifestAsset, SceneTerrainKind};
    use feathrise_scene_core::residency::InstanceResourceTable;
    use std::sync::Arc;

    let mut world = World::new();
    let map = SceneId::parse("MAP-parent").unwrap();
    let mut manifest: SceneManifestAsset = serde_json::from_value(serde_json::json!({
        "schema_version": feathrise_scene_content::SCENE_SCHEMA_VERSION, "id": "MAP-child",
        "display_name": "子场景", "runtime_scene": "data_driven",
        "world_min": [-1., -1.], "world_max": [1., 1.], "default_spawn": [0., 0., 0.]
    })).unwrap();
    manifest.terrain.kind = SceneTerrainKind::SparseClipmap;
    let definition = Arc::new(manifest.terrain_objects_for_edit()[0].clone());
    let source = manifest.id.clone();
    let references: Arc<[_]> = Arc::from([SceneInstancePlacement {
        id: SceneInstanceId::parse("child").unwrap(), source_scene_id: source.clone(),
        label: "子图".into(), transform: default(),
    }]);
    runtime_test_support::install_active_terrain_instances(&mut world, &map, &[]);
    let child = runtime_test_support::install_active_subscene_instance(&mut world, &map, &references[0]);
    let mut surfaces = InstanceResourceTable::<DynamicClipmapGroundSurface>::default();
    surfaces.values.entry(child).or_default();
    world.insert_resource(surfaces);
    let mut manifests = Assets::default();
    let handle = manifests.add(manifest);
    world.insert_resource(manifests);
    let mut sources = InstanceResourceTable::<SceneContentRegistry>::default();
    sources.values.entry(child).or_default().scenes.insert(source, SceneContentHandles {
        manifest: handle.clone(), portals: default(), placements: default(), characters_path: None,
        surface: None, vegetation: None, water: None, boundaries: None,
    });
    world.insert_resource(sources);
    let capture = |world: &mut World| {
        let (map, references) = (map.clone(), references.clone());
        world.run_system_once(move |activity: PickActivity, inputs: PickInputs| {
            let mut capture = activity.stamp(&map, &references);
            assert!(matches!(inputs.capture(&map, &mut capture), Progress::Current));
            capture
        }).unwrap()
    };
    let ray = Ray3d::new(Vec3::Y, Dir3::NEG_Y);
    let mut old = capture(&mut world);
    assert!(matches!(old.candidates(ray, None), Err(ClipmapGroundHit::WaitingForHeight)));
    world.resource_mut::<Assets<SceneManifestAsset>>().get_mut(&handle).unwrap().terrain.kind = SceneTerrainKind::Gltf;
    let review_map = map.clone();
    assert!(matches!(world.run_system_once(move |inputs: PickInputs| inputs.review(&review_map, &mut old)).unwrap(), Progress::Stale));
    assert!(capture(&mut world).candidates(ray, None).unwrap().is_empty());
    // 独立网格读自己的源，不能凭容器没有地形或者来源场景内的其他 GLB 放行。
    world.entity_mut(child).insert(TerrainObjectInstance { definition });
    assert!(matches!(capture(&mut world).candidates(ray, None), Err(ClipmapGroundHit::WaitingForHeight)));
}
