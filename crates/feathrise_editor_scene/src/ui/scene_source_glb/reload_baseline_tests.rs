//! 记录 Bevy 真实重载及同句柄资源变化，作为画面交接方案的前提回归。

use bevy::{
    asset::{AssetApp, AssetPlugin},
    prelude::*,
    transform::components::TransformTreeChanged,
    world_serialization::{WorldAsset, WorldAssetRoot, WorldInstance, WorldSerializationPlugin},
};

#[test]
fn unguarded_world_reload_replaces_instance_mesh_with_the_world_asset_baseline() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default(), WorldSerializationPlugin))
        .init_asset::<Mesh>()
        .register_type::<Mesh3d>()
        .register_type::<Transform>()
        .register_type::<GlobalTransform>()
        .register_type::<TransformTreeChanged>();
    app.finish();
    app.cleanup();
    let (source, draft) = {
        let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
        (meshes.add(Cuboid::default()), meshes.add(Cuboid::new(2.0, 1.0, 1.0)))
    };
    let mut content = World::new();
    content.spawn(Mesh3d(source.clone()));
    let asset = app.world_mut().resource_mut::<Assets<WorldAsset>>().add(WorldAsset::new(content));
    let root = app.world_mut().spawn(WorldAssetRoot(asset.clone())).id();
    for _ in 0..6 { app.update(); }
    let old = app.world().get::<Children>(root).unwrap()[0];
    let instance = **app.world().get::<WorldInstance>(root).unwrap();
    assert_eq!(app.world().get::<Mesh3d>(old).unwrap().0.id(), source.id());
    app.world_mut().entity_mut(old).insert(Mesh3d(draft.clone()));

    // 实际修改 WorldAsset 触发 Bevy 的 Modified 和防抖，而不是伪造实例替换事件。
    app.world_mut().resource_mut::<Assets<WorldAsset>>().get_mut(&asset).unwrap().world.spawn_empty();
    for _ in 0..10 { app.update(); }
    assert!(app.world().get_entity(old).is_err());
    assert_eq!(**app.world().get::<WorldInstance>(root).unwrap(), instance);
    let replacement = app.world().get::<Children>(root).unwrap().iter()
        .find(|entity| app.world().get::<Mesh3d>(*entity).is_some()).unwrap();
    assert_eq!(app.world().get::<Mesh3d>(replacement).unwrap().0.id(), source.id());
    assert!(app.world().resource::<Assets<Mesh>>().contains(draft.id()));
}

#[test]
fn retaining_an_entity_does_not_freeze_its_shared_mesh_or_material_assets() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<Mesh>().init_asset::<StandardMaterial>();
    let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(Cuboid::default());
    let material = app.world_mut().resource_mut::<Assets<StandardMaterial>>().add(StandardMaterial::default());
    let entity = app.world_mut().spawn((Mesh3d(mesh.clone()), MeshMaterial3d(material.clone()))).id();
    let positions = vec![[7.0, 0.0, 0.0]; 24];
    let color = Color::srgb(0.2, 0.3, 0.4);
    app.world_mut().resource_mut::<Assets<Mesh>>().get_mut(&mesh).unwrap()
        .insert_attribute(Mesh::ATTRIBUTE_POSITION, positions.clone());
    app.world_mut().resource_mut::<Assets<StandardMaterial>>().get_mut(&material).unwrap().base_color = color;

    // 实体和句柄均没换代，但渲染读取到的网格与材质已改变。
    assert_eq!(app.world().get::<Mesh3d>(entity).unwrap().0.id(), mesh.id());
    assert_eq!(app.world().get::<MeshMaterial3d<StandardMaterial>>(entity).unwrap().0.id(), material.id());
    assert!(matches!(app.world().resource::<Assets<Mesh>>().get(&mesh).unwrap().attribute(Mesh::ATTRIBUTE_POSITION),
        Some(bevy::mesh::VertexAttributeValues::Float32x3(current)) if current == &positions));
    assert_eq!(app.world().resource::<Assets<StandardMaterial>>().get(&material).unwrap().base_color, color);
}
