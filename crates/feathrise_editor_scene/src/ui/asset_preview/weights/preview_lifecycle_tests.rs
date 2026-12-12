//! 真实延迟命令执行前后，预览资源消失必须撤销写入资格。

use super::*;
use bevy::ecs::world::CommandQueue;

#[test]
fn heat_preview_survives_pbr_material_notification_and_rejects_readded_mesh() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default(), bevy::mesh::MeshPlugin,
        bevy::pbr::MaterialPlugin::<StandardMaterial>::default()));
    let meshes = app.world().resource::<Assets<Mesh>>();
    let (source, first, next) = (meshes.reserve_handle(), meshes.reserve_handle(), meshes.reserve_handle());
    let materials = app.world().resource::<Assets<StandardMaterial>>();
    let (material, heat) = (materials.reserve_handle(), materials.reserve_handle());
    let root = app.world_mut().spawn_empty().id();
    let entity = app.world_mut().spawn((Mesh3d(source.clone()), MeshMaterial3d(material.clone()), ChildOf(root))).id();
    app.update();
    let world = app.world_mut();
    let before = Part {
        entity, root, parent: Some(root), lease: 1, surface: 0,
        original_mesh: source.clone(), original_material: Some(material.clone()),
        source_mesh_tick: world.entity(entity).get_ref::<Mesh3d>().unwrap().last_changed(),
        source_material_tick: world.entity(entity).get_ref::<MeshMaterial3d<StandardMaterial>>().map(|m| m.last_changed()),
        current_mesh: source, current_material: Some(material),
    };
    let active = Part { current_mesh: first, current_material: Some(heat), ..before.clone() };
    assert!(apply_part(world, &before, &active));
    let tick = world.entity(entity).get_ref::<Mesh3d>().unwrap().last_changed();
    app.update();
    let world = app.world_mut();
    assert_ne!(world.entity(entity).get_ref::<Mesh3d>().unwrap().last_changed(), tick,
        "真实材质系统应通知网格重新提取");
    let switched = Part { current_mesh: next.clone(), ..active.clone() };
    assert!(apply_part(world, &active, &switched), "更换选中骨骼应能发布下一份热图");
    assert_eq!(world.get::<Mesh3d>(entity).unwrap().0, next);
    world.increment_change_tick();
    world.entity_mut(entity).remove::<Mesh3d>().insert(Mesh3d(next));
    assert!(!apply_part(world, &switched, &before), "同句柄重新添加的组件不再属于旧预览");
}

#[test]
fn queued_preview_batch_rejects_a_removed_owner_resource() {
    let mut world = World::new();
    let root = world.spawn_empty().id();
    let meshes = Assets::<Mesh>::default();
    let original = meshes.reserve_handle();
    let edited = meshes.reserve_handle();
    let materials = Assets::<StandardMaterial>::default();
    let original_material = materials.reserve_handle();
    let heat = materials.reserve_handle();
    let entity = world.spawn((Mesh3d(original.clone()),
        MeshMaterial3d(original_material.clone()), ChildOf(root))).id();
    let before = Part {
        entity, root, parent: Some(root), lease: 3, surface: 0,
        original_mesh: original.clone(), original_material: Some(original_material.clone()),
        source_mesh_tick: world.entity(entity).get_ref::<Mesh3d>().unwrap().last_changed(),
        source_material_tick: world.entity(entity).get_ref::<MeshMaterial3d<StandardMaterial>>()
            .map(|material| material.last_changed()),
        current_mesh: original.clone(), current_material: Some(original_material.clone()),
    };
    let mut after = before.clone();
    after.current_mesh = edited;
    after.current_material = Some(heat);
    world.insert_resource(WeightPreview { lease_revision: 3, applied: Some((7, true, false)), ..default() });

    let mut queue = CommandQueue::default();
    queue_apply_batch(&mut Commands::new(&mut queue, &world), vec![(before, after)], (7, true, false));
    world.remove_resource::<WeightPreview>();
    queue.apply(&mut world);
    assert_eq!(world.get::<Mesh3d>(entity).unwrap().0, original);
    assert_eq!(world.get::<MeshMaterial3d<StandardMaterial>>(entity).unwrap().0, original_material);
    assert!(world.get::<PreviewLease>(entity).is_none());
}

#[test]
fn preview_owner_removed_during_mesh_observer_stops_material_and_later_entities() {
    let mut world = World::new();
    let root = world.spawn_empty().id();
    let meshes = Assets::<Mesh>::default();
    let original = meshes.reserve_handle();
    let edited = meshes.reserve_handle();
    let materials = Assets::<StandardMaterial>::default();
    let original_material = materials.reserve_handle();
    let heat = materials.reserve_handle();
    let entities: Vec<_> = (0..2).map(|_| world.spawn((Mesh3d(original.clone()),
        MeshMaterial3d(original_material.clone()), ChildOf(root))).id()).collect();
    let batch: Vec<_> = entities.iter().map(|&entity| {
        let before = Part {
            entity, root, parent: Some(root), lease: 4, surface: 0,
            original_mesh: original.clone(), original_material: Some(original_material.clone()),
            source_mesh_tick: world.entity(entity).get_ref::<Mesh3d>().unwrap().last_changed(),
            source_material_tick: world.entity(entity).get_ref::<MeshMaterial3d<StandardMaterial>>()
                .map(|material| material.last_changed()),
            current_mesh: original.clone(), current_material: Some(original_material.clone()),
        };
        let mut after = before.clone();
        after.current_mesh = edited.clone();
        after.current_material = Some(heat.clone());
        (before, after)
    }).collect();
    world.entity_mut(entities[0]).observe(|_: On<Insert<Mesh3d>>, mut commands: Commands| {
        commands.remove_resource::<WeightPreview>();
    });
    world.flush();
    world.insert_resource(WeightPreview { lease_revision: 4, applied: Some((8, true, false)), ..default() });
    let mut queue = CommandQueue::default();
    queue_apply_batch(&mut Commands::new(&mut queue, &world), batch, (8, true, false));
    queue.apply(&mut world);

    // 第一笔 Mesh 已触发观察器；失效后不得再写其材质，也不得处理同批后续实体。
    assert!(world.get_resource::<WeightPreview>().is_none());
    assert_eq!(world.get::<MeshMaterial3d<StandardMaterial>>(entities[0]).unwrap().0, original_material);
    assert_eq!(world.get::<Mesh3d>(entities[1]).unwrap().0, original);
    assert_eq!(world.get::<MeshMaterial3d<StandardMaterial>>(entities[1]).unwrap().0, original_material);
    assert!(world.get::<PreviewLease>(entities[0]).is_none());
    assert!(world.get::<PreviewLease>(entities[1]).is_none());
}
