//! 单独装配摆放插件，验证相机、预览、批处理与根索引在没有场景会话时也只依赖输入契约。
use super::*;
use bevy::asset::AssetPlugin;
use feathrise_editor_animation_model::gizmo::handles::{LightHandle, MoveCamera};
use feathrise_editor_scene_model::placement::{
    batch::PasteInput,
    guides::{LightDrag, LightGuide},
    instances::PlacementInstanceIndex,
    local_lights,
};
use feathrise_scene::ScenePlacementInstance;
use feathrise_scene_content::{SceneId, ScenePlacementAssetTarget, ScenePlacementRecord};

pub(super) fn record() -> ScenePlacementRecord {
    serde_json::from_value(serde_json::json!({
        "id": "apply-mesh", "asset_target": ScenePlacementAssetTarget::Cuboid {
            size_mm: [2000, 3000, 4000], color_srgb: [21, 82, 170], roughness_milli: 416, collision: true
        },
        "editor": {"name": "平台", "group": "网格组"},
        "translation": [2.5, 1.25, -9.0], "yaw_degrees": 38.0, "scale": [1.7, 0.6, 2.4]
    })).unwrap()
}

#[test]
fn preview_consumes_the_current_sample_and_hides_on_a_miss() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default(), PlacementPlugin))
        .init_asset::<Mesh>()
        .init_asset::<StandardMaterial>()
        .add_systems(
            Update,
            (|mut preview: ResMut<BasicShapePreview>, mut first: Local<bool>| {
                preview.target = Some(record().asset_target);
                preview.point = (!*first).then_some(Vec3::new(1.0, 2.0, 3.0));
                *first = true;
            })
            .in_set(SampleBasicShape),
        );
    app.update();
    let mut query = app
        .world_mut()
        .query_filtered::<(&Transform, &Visibility), With<basic_shapes::CuboidGhost>>();
    let (transform, visibility) = query.single(app.world()).unwrap();
    assert_eq!(*visibility, Visibility::Inherited);
    assert!(
        transform
            .translation
            .abs_diff_eq(Vec3::new(1.0, 3.5, 3.0), 1e-5)
    );
    app.update();
    assert_eq!(*query.single(app.world()).unwrap().1, Visibility::Hidden);
}

#[test]
fn builtin_projection_reads_the_runtime_root_and_shared_visual_marker() {
    let mut app = App::new();
    app.add_plugins(PlacementPlugin);
    let scene = SceneId("SCENE-projection".into());
    let mut source = record();
    let world = app.world_mut();
    let root = world.spawn(ScenePlacementInstance::new(&scene, &source)).id();
    let child = world.spawn((feathrise_scene::ScenePlacementPrimitiveVisual, ChildOf(root))).id();
    assert!(world.get::<feathrise_scene_core::placement::ScenePlacementPrimitiveVisual>(child).is_some());
    // 即使出现额外的 GLB 标记，内置根下不完整的图元也不能按 GLB 表面认领。
    world.entity_mut(child).insert(feathrise_editor_animation_model::types::EmbeddedPrimitive {
        index: 0, material: None, inverted: false,
    });
    let mut base = feathrise_editor_mesh_projection_model::NodeSurfaces::begin(world, root).unwrap();
    assert_eq!(base.wrap_step(world).unwrap_err(), "内置网格的原始表面已变化");
    assert!(base.unwrap_step(world));
    let read = world.resource::<BuiltinProjection>().asset_target;
    assert_eq!(read(world, root), Some(source.asset_target.clone()));
    // 相同实体、相同摆放 ID，替换配方后投影必须读到新值。
    source.asset_target = ScenePlacementAssetTarget::DEFAULT_CUBOID;
    world.entity_mut(root).insert(ScenePlacementInstance::new(&scene, &source));
    assert_eq!(read(world, root), Some(source.asset_target));
    world.despawn(root);
    assert_eq!(read(world, root), None);
}

#[test]
fn root_replacement_and_removal_revoke_only_the_old_identity() {
    let mut app = App::new();
    app.add_plugins(PlacementPlugin);
    let scene = SceneId("SCENE-replace".into());
    let mut source = record();
    let root = app
        .world_mut()
        .spawn(ScenePlacementInstance::new(&scene, &source))
        .id();
    let original = app
        .world()
        .resource::<PlacementInstanceIndex>()
        .root_revision(root)
        .unwrap();
    source.id = "replacement".into();
    app.world_mut()
        .entity_mut(root)
        .insert(ScenePlacementInstance::new(&scene, &source));
    let index = app.world().resource::<PlacementInstanceIndex>();
    assert!(index.roots_for(&scene, "apply-mesh").is_empty());
    assert_eq!(index.roots_for(&scene, &source.id), &[root]);
    assert_ne!(index.root_revision(root), Some(original));
    app.world_mut().despawn(root);
    assert!(
        app.world()
            .resource::<PlacementInstanceIndex>()
            .roots_for(&scene, &source.id)
            .is_empty()
    );
}

#[test]
fn retrying_a_paste_does_not_translate_twice_and_a_duplicate_deletion_fails() {
    let source = [record()];
    let mut records = Vec::new();
    for _ in 0..2 {
        (BATCH.paste)(
            PasteInput {
                source: &source,
                delta: Vec3::X,
                presets: &[None],
                work_plane: true,
                has_buildings: false,
                patch: None,
                bounds: Rect::default(),
            },
            &mut records,
        )
        .unwrap();
    }
    assert_eq!(records[0].translation[0], source[0].translation[0] + 1.0);
    assert!((BATCH.remove)(vec![(0, record()), (1, record())], 2).is_err());
    records[0].id = "copy".into();
    let change = (BATCH.remove)(vec![(0, record()), (1, records.remove(0))], 2).unwrap();
    assert_eq!(change.records[0].0, 1);
    assert_eq!(change.records[1].0, 0);
}

#[test]
fn point_light_range_uses_the_grip_from_the_visible_edge() {
    let mut source = record();
    source.asset_target = local_lights::new(local_lights::Shape::Point).unwrap();
    let camera = MoveCamera::from_projection(
        &Projection::Perspective(default()),
        &GlobalTransform::from_xyz(0.0, 0.0, 50.0),
        Vec2::new(800.0, 600.0),
        1.0,
    )
    .unwrap();
    let guide = LightGuide::new(Vec3::ZERO, Mat3::IDENTITY, &source).unwrap();
    let start_cursor = camera.project(Vec3::X * guide.range).unwrap();
    let (handle, start_point) = (GUIDES.pick_light)(guide, camera, start_cursor).unwrap();
    assert_eq!(handle, LightHandle::Range);
    let target = (GUIDES.adjust_light)(
        LightDrag {
            target: &source.asset_target,
            basis: Mat3::IDENTITY,
            world_origin: Vec3::ZERO,
            start_point,
            start_cursor,
            camera,
        },
        handle,
        camera.project(Vec3::X * (guide.range + 2.0)).unwrap(),
    )
    .unwrap();
    let range = local_lights::parameters(&target).unwrap().range.unwrap();
    assert!((range - guide.range - 2.0).abs() < 0.001);
}
