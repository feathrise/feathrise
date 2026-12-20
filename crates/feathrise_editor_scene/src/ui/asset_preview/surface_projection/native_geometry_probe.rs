//! 验证补丁的生产选择器，不在测试系统中重写原生实例或 GPU 结构。

use super::{
    Lease, check_effective_gpu_mesh, install_versions, mesh, wait_for_asset, wait_for_opaque_views,
};
use crate::ui::mesh_projection::mesh_asset_versions::MeshAssetVersions;
use crate::ui::asset_preview::surface_projection::palette_texture_probe::{
    binned, camera, color_centroid, matrix_limits,
    native_skin_pass_pixels::{SHADOW_SIDE, probe_pipeline, read_attachments},
    read_target_pixels, red_centroids, start_app,
};
use bevy::{
    camera::{
        primitives::Aabb,
        visibility::{NoAutoAabb, RenderLayers},
    },
    core_pipeline::core_3d::Opaque3d,
    light::{CascadeShadowConfigBuilder, DirectionalLightShadowMap, PointLightShadowMap},
    mesh::morph::{MeshMorphWeights, MorphWeights},
    ecs::change_detection::Tick,
    pbr::{
        MeshGeometrySelection, MeshGeometrySelectionError, MeshGeometrySelector, MeshGeometrySource,
        RenderMaterialInstances, RenderMeshGeometry, RenderMeshInstances, SelectMeshGeometry,
    },
    prelude::*,
    render::{
        Extract, ExtractSchedule, RenderApp, batching::NoAutomaticBatching, renderer::RenderDevice,
        sync_world::MainEntity,
    },
};

#[derive(Resource)]
struct LateSelection {
    previous: MeshGeometrySelection,
    candidate: Handle<Mesh>,
}

#[derive(Resource)]
struct ClosingSource {
    entity: MainEntity,
    mesh: AssetId<Mesh>,
    added: Tick,
    candidate: Handle<Mesh>,
}

fn close_source(
    request: Extract<Option<Res<ClosingSource>>>,
    mut selector: MeshGeometrySelector,
) {
    let Some(request) = request.as_ref() else { return; };
    let source = selector.register_source(request.entity, request.mesh, request.added).unwrap();
    selector.try_select(source, &request.candidate, 1).unwrap();
    selector.retire_source(source);
    assert_eq!(selector.try_select(source, &request.candidate, 2), Err(MeshGeometrySelectionError::StaleSource));
    let fresh = selector.register_source(request.entity, request.mesh, request.added).unwrap();
    assert_ne!(fresh, source);
    selector.try_select(fresh, &request.candidate, 1).unwrap();
    selector.retire_source(source);
    assert!(selector.try_select(fresh, &request.candidate, 1).is_ok(),
        "已经退休的票据不能清除活跃的新会话");
    selector.retire_source(fresh);
}

fn select(
    desired: Extract<Option<Res<Lease>>>,
    assets: Extract<Res<Assets<Mesh>>>,
    versions: Extract<Res<MeshAssetVersions>>,
    late: Extract<Option<Res<LateSelection>>>,
    mut source: Local<Option<(MainEntity, Tick, MeshGeometrySource)>>,
    mut selector: MeshGeometrySelector,
) {
    if let Some(late) = late.as_ref() {
        let previous = late.previous;
        assert_eq!(
            selector.try_select(previous.source, &late.candidate, previous.generation),
            Err(MeshGeometrySelectionError::StaleSource),
        );
        selector.release(previous.source, previous.generation);
    }
    let Some(lease) = desired.as_ref() else {
        return;
    };
    let entity = MainEntity::from(lease.entity);
    let ticket = match *source {
        Some((known, added, ticket)) if known == entity && added == lease.tick => ticket,
        _ => {
            let Ok(ticket) = selector.register_source(entity, lease.original.id(), lease.tick) else { return; };
            *source = Some((entity, lease.tick, ticket));
            ticket
        },
    };
    if lease.enabled
        && versions.caught_up(assets.last_changed())
        && versions.pair(lease.original.id(), lease.candidate.id()) == Some(lease.assets)
    {
        let _ = selector.try_select(ticket, &lease.candidate, lease.generation);
    } else {
        selector.release(ticket, lease.generation);
    }
}

fn request(
    world: &mut World,
    entity: Entity,
    original: &Handle<Mesh>,
    candidate: &Handle<Mesh>,
    generation: u64,
) {
    let tick = world
        .get_entity(entity)
        .unwrap()
        .get_ref::<Mesh3d>()
        .unwrap()
        .added();
    let assets = world
        .resource::<MeshAssetVersions>()
        .pair(original.id(), candidate.id())
        .unwrap();
    world.insert_resource(Lease {
        entity,
        original: original.clone(),
        candidate: candidate.clone(),
        tick,
        assets,
        generation,
        enabled: true,
    });
}

fn geometry(x: f32, y: f32, candidate: bool, compressed: bool) -> Mesh {
    let mut positions = vec![
        [x - 0.35, y - 0.25, 0.],
        [x + 0.35, y - 0.25, 0.],
        [x + 0.35, y + 0.25, 0.01],
        [x - 0.35, y + 0.25, 0.01],
    ];
    let indices = if candidate {
        positions.push([x, y, 0.005]);
        vec![0, 1, 4, 1, 2, 4, 2, 3, 4, 3, 0, 4]
    } else {
        vec![0, 1, 2, 0, 2, 3]
    };
    let mut geometry = mesh(
        positions,
        indices,
        Vec3::Y * if candidate { 0.6 } else { 0. },
        true,
    );
    if compressed {
        geometry.compress_positions().unwrap();
    }
    geometry
}

fn exercise(gpu: bool) {
    let mut app = start_app((!gpu).then(matrix_limits));
    install_versions(&mut app);
    app.sub_app_mut(RenderApp)
        .add_systems(ExtractSchedule, (select, close_source).chain().in_set(SelectMeshGeometry));
    let _metadata_prime = if gpu {
        let prime = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(geometry(0., 0., false, true));
        wait_for_asset(&mut app, prime.id());
        Some(prime)
    } else {
        None
    };
    let world = app.world_mut();
    let (original, candidate) = {
        let mut meshes = world.resource_mut::<Assets<Mesh>>();
        (
            meshes.add(geometry(-0.75, 0., false, gpu)),
            meshes.reserve_handle(),
        )
    };
    let mut versions = world.resource_mut::<MeshAssetVersions>();
    versions.watch(original.id());
    versions.watch(candidate.id());
    let red = world
        .resource_mut::<Assets<StandardMaterial>>()
        .add(StandardMaterial {
            base_color: Color::srgb(1., 0., 0.),
            unlit: true,
            ..default()
        });
    let morph = world
        .spawn(MorphWeights::new(vec![0.75], Some(original.clone())).unwrap())
        .id();
    let bounds = Aabb::from_min_max(Vec3::new(-1.2, -0.3, -0.1), Vec3::new(1.2, 0.8, 0.1));
    let mut spawn = |layer| {
        world
            .spawn((
                Mesh3d(original.clone()),
                MeshMaterial3d(red.clone()),
                NoAutomaticBatching,
                MeshMorphWeights::Reference(morph),
                NoAutoAabb,
                bounds,
                RenderLayers::layer(layer),
            ))
            .id()
    };
    let source = spawn(0);
    let sibling = spawn(1);
    let targets = [
        (
            "原实体主相机",
            camera(world, RenderLayers::layer(0), 0, 0., false),
        ),
        (
            "原实体第二相机",
            camera(world, RenderLayers::layer(0), 1, 0., false),
        ),
        (
            "同 Mesh 旁例",
            camera(world, RenderLayers::layer(1), 2, 0., false),
        ),
    ];
    world.insert_resource(PointLightShadowMap {
        size: SHADOW_SIDE as usize,
    });
    world.insert_resource(DirectionalLightShadowMap {
        size: SHADOW_SIDE as usize,
    });
    world.spawn((
        DirectionalLight {
            shadow_maps_enabled: true,
            ..default()
        },
        RenderLayers::layer(0),
        Transform::from_xyz(2., 4., 3.).looking_at(Vec3::ZERO, Vec3::Y),
        CascadeShadowConfigBuilder {
            num_cascades: 1,
            first_cascade_far_bound: 4.,
            maximum_distance: 8.,
            ..default()
        }
        .build(),
    ));
    let selected = |app: &App| {
        app.sub_app(RenderApp)
            .world()
            .resource::<RenderMeshGeometry>()
            .selection(source.into())
    };
    wait_for_opaque_views(&mut app, [source, sibling], gpu, 3);
    let before = red_centroids(&mut app, &targets);
    let probe = probe_pipeline(app.sub_app(RenderApp).world().resource::<RenderDevice>());
    let before_passes = read_attachments(&mut app, &targets[0].1, &probe);

    request(app.world_mut(), source, &original, &candidate, 1);
    assert_eq!(red_centroids(&mut app, &targets), before);
    assert!(selected(&app).is_none(), "未准备的候选不能清除原分箱");
    app.world_mut()
        .resource_mut::<Assets<Mesh>>()
        .insert(candidate.id(), geometry(0.75, 0., true, gpu))
        .unwrap();
    app.update();
    request(app.world_mut(), source, &original, &candidate, 2);
    wait_for_opaque_views(&mut app, [source, sibling], gpu, 3);
    let active = red_centroids(&mut app, &targets);
    let active_passes = read_attachments(&mut app, &targets[0].1, &probe);
    assert!(active_passes.depth_center.x - before_passes.depth_center.x > 20.);
    assert!(
        active_passes
            .shadow_center
            .distance(before_passes.shadow_center)
            > 4.
    );
    check_effective_gpu_mesh(&app, source, candidate.id(), gpu, gpu);
    assert_eq!(selected(&app).unwrap().generation, 2);
    for index in 0..2 {
        assert!(active[index].x - before[index].x > 20. && before[index].y - active[index].y > 7.);
    }
    assert_eq!(active[2], before[2]);

    // 分别跨真实帧进出多个仍然存活的来源，确保退休不靠删除 ECS 实体释放记录。
    let living = (0..12).map(|_| app.world_mut().spawn((Mesh3d(original.clone()), Visibility::Hidden)).id())
        .collect::<Vec<_>>();
    for &entity in &living {
        let added = app.world().get_entity(entity).unwrap().get_ref::<Mesh3d>().unwrap().added();
        app.world_mut().insert_resource(ClosingSource {
            entity: entity.into(), mesh: original.id(), added, candidate: candidate.clone(),
        });
        app.update();
        let geometry = app.sub_app(RenderApp).world().resource::<RenderMeshGeometry>();
        assert!(geometry.registered_source(entity.into()).is_none());
        assert_eq!(geometry.selection(source.into()).unwrap().generation, 2);
    }
    app.world_mut().remove_resource::<ClosingSource>();
    assert!(living.iter().all(|&entity| app.world().get::<Mesh3d>(entity).is_some()));

    let world = app.world_mut();
    let before_material_tick = world
        .get_entity(source)
        .unwrap()
        .get_ref::<Mesh3d>()
        .unwrap()
        .last_changed();
    let green = world
        .resource_mut::<Assets<StandardMaterial>>()
        .add(StandardMaterial {
            base_color: Color::srgb(0., 1., 0.),
            unlit: true,
            ..default()
        });
    world.entity_mut(source).insert((
        MeshMaterial3d(green.clone()),
        Transform::from_xyz(0., 0.2, 0.),
    ));
    let colored = read_target_pixels(&mut app, &targets);
    let green_centers = colored[..2]
        .iter()
        .map(|pixels| color_centroid(pixels, 1).unwrap())
        .collect::<Vec<_>>();
    let material_transform_passes = read_attachments(&mut app, &targets[0].1, &probe);
    assert_eq!(
        selected(&app).map(|selection| selection.selected),
        Some(candidate.id()),
        "原实体更新后选择器应继续持有该候选，红色中心 {active:?}，绿色中心 {green_centers:?}",
    );
    check_effective_gpu_mesh(&app, source, candidate.id(), gpu, gpu);
    assert_eq!(
        app.world().get::<GlobalTransform>(source).unwrap().translation(),
        Vec3::Y * 0.2,
    );
    let component = app.world().get_entity(source).unwrap().get_ref::<Mesh3d>().unwrap();
    assert_ne!(component.last_changed(), before_material_tick, "原生材质系统必须覆盖 Mesh3d 通知");
    assert_eq!(component.added(), app.world().resource::<Lease>().tick);
    assert!(
        green_centers
            .iter()
            .zip(active.iter())
            .all(|(green, red)| (green.x - red.x).abs() < 1. && red.y - green.y > 3.),
        "原材质/变换更新后的红绿中心 {active:?} → {green_centers:?}，原生附件 {active_passes:?} → {material_transform_passes:?}"
    );
    assert_eq!(color_centroid(&colored[2], 2), Some(before[2]));
    assert_eq!(
        app.world().get::<Mesh3d>(source).unwrap().id(),
        original.id()
    );
    assert_eq!(app.world().get::<Aabb>(source), Some(&bounds));

    app.world_mut()
        .entity_mut(source)
        .insert(Visibility::Hidden);
    let hidden = read_target_pixels(&mut app, &targets);
    assert!(
        hidden[..2]
            .iter()
            .all(|pixels| color_centroid(pixels, 1).is_none())
    );
    assert_eq!(color_centroid(&hidden[2], 2), Some(before[2]));
    app.world_mut()
        .entity_mut(source)
        .insert(Visibility::Inherited);
    let visible = read_target_pixels(&mut app, &targets);
    assert_eq!(color_centroid(&visible[0], 1), Some(green_centers[0]));

    app.world_mut().resource_mut::<Lease>().enabled = false;
    wait_for_opaque_views(&mut app, [source, sibling], gpu, 3);
    assert!(selected(&app).is_none());
    app.world_mut().resource_mut::<Lease>().enabled = true;
    wait_for_opaque_views(&mut app, [source, sibling], gpu, 3);
    assert!(
        selected(&app).is_none(),
        "release 后迟到的原代次不能重新采用"
    );
    check_effective_gpu_mesh(&app, source, original.id(), gpu, gpu);

    request(app.world_mut(), source, &original, &candidate, 3);
    wait_for_opaque_views(&mut app, [source, sibling], gpu, 3);
    let previous = selected(&app).unwrap();
    assert_eq!(previous.generation, 3);
    {
        let mut entity = app.world_mut().entity_mut(source);
        let observed = entity.get_ref::<Mesh3d>().unwrap().last_changed();
        entity.remove::<Mesh3d>().insert(Mesh3d(original.clone()));
        if gpu {
            // 模拟普通 Changed 已收口，仍保留真移除事件和 Added 代次。
            // 这一帧需要靠会话失效主动重提，旧 GPU 移除队列不能随后删掉重建结果。
            entity.get_mut::<Mesh3d>().unwrap().set_last_changed(observed);
        }
    }
    app.update();
    assert!(selected(&app).is_none(), "同帧移除再添加 Mesh3d 也必须终止旧会话");
    check_effective_gpu_mesh(&app, source, original.id(), gpu, gpu);
    let materials = app.sub_app(RenderApp).world().resource::<RenderMaterialInstances>();
    assert_eq!(materials.instances[&MainEntity::from(source)].asset_id, green.id().untyped());
    assert_eq!(materials.instances[&MainEntity::from(sibling)].asset_id, red.id().untyped());
    let restored_passes = read_attachments(&mut app, &targets[0].1, &probe);
    assert!(active_passes.depth_center.x - restored_passes.depth_center.x > 20.,
        "同帧重添必须实际画回原网格：{restored_passes:?}");
    request(app.world_mut(), source, &original, &candidate, 3);
    wait_for_opaque_views(&mut app, [source, sibling], gpu, 3);
    let reattached = selected(&app).unwrap();
    assert_ne!(reattached.source, previous.source);
    assert_eq!(reattached.generation, previous.generation);
    app.world_mut().insert_resource(LateSelection { previous, candidate: candidate.clone() });
    app.update();
    assert_eq!(selected(&app), Some(reattached), "旧会话的迟到采用或释放不能更改新会话");
    app.world_mut().remove_resource::<LateSelection>();

    *app.world_mut()
        .resource_mut::<Assets<Mesh>>()
        .get_mut(&original)
        .unwrap() = geometry(-0.75, 0.20, false, gpu);
    wait_for_opaque_views(&mut app, [source, sibling], gpu, 3);
    check_effective_gpu_mesh(&app, source, original.id(), gpu, gpu);
    assert!(selected(&app).is_none());
    let reloaded = read_target_pixels(&mut app, &targets);
    let reloaded_passes = read_attachments(&mut app, &targets[0].1, &probe);
    assert!(before[2].y - color_centroid(&reloaded[2], 2).unwrap().y > 3.);
    assert!(green_centers[0].x - color_centroid(&reloaded[0], 1).unwrap().x > 20.);

    request(app.world_mut(), source, &original, &candidate, 4);
    wait_for_opaque_views(&mut app, [source, sibling], gpu, 3);
    assert_eq!(selected(&app).unwrap().generation, 4);

    *app.world_mut()
        .resource_mut::<Assets<Mesh>>()
        .get_mut(&candidate)
        .unwrap() = geometry(0.6, 0.03, true, gpu);
    app.update();
    assert!(selected(&app).is_none(), "修改候选的同帧必须撤销旧版本");
    check_effective_gpu_mesh(&app, source, original.id(), gpu, gpu);
    let modified = read_attachments(&mut app, &targets[0].1, &probe);
    assert_eq!(modified.depth_center, reloaded_passes.depth_center);
    assert_eq!(modified.shadow_center, reloaded_passes.shadow_center);

    request(app.world_mut(), source, &original, &candidate, 5);
    wait_for_opaque_views(&mut app, [source, sibling], gpu, 3);
    assert_eq!(selected(&app).unwrap().generation, 5);
    assert!(
        app.world_mut()
            .resource_mut::<Assets<Mesh>>()
            .remove(candidate.id())
            .is_some()
    );
    app.update();
    assert!(selected(&app).is_none(), "候选删除后不得保留悬空选中项");
    check_effective_gpu_mesh(&app, source, original.id(), gpu, gpu);
    let removed = read_attachments(&mut app, &targets[0].1, &probe);
    assert_eq!(removed.depth_center, reloaded_passes.depth_center);
    assert_eq!(removed.shadow_center, reloaded_passes.shadow_center);
    assert_eq!(read_target_pixels(&mut app, &targets), reloaded);
    app.world_mut().entity_mut(source).remove::<Mesh3d>();
    app.update();
    let render = app.sub_app(RenderApp).world();
    let instances = render.resource::<RenderMeshInstances>();
    assert_eq!(instances.mesh_asset_id(source.into()), None);
    assert_eq!(instances.mesh_asset_id(sibling.into()), Some(original.id()));
    assert_eq!(binned::<Opaque3d>(render).len(), 1, "真正删除时首帧仅保留旁例的分箱");
    app.world_mut().entity_mut(source).insert(Mesh3d(original.clone()));
    app.update();
    check_effective_gpu_mesh(&app, source, original.id(), gpu, gpu);
    assert_eq!(binned::<Opaque3d>(app.sub_app(RenderApp).world()).len(), 3);
    println!(
        "原生几何选择 GPU 预处理 {gpu}，相机像素 {before:?} → {active:?}，附件 {before_passes:?} → {active_passes:?}"
    );
}

#[test]
#[ignore = "补丁生产选择器，真实受限设备 CPU 预处理离屏图像"]
fn native_geometry_selector_cpu_keeps_source_lifecycle() {
    exercise(false);
}

#[test]
#[ignore = "补丁生产选择器，真实 GPU 预处理、量化 metadata 和 morph 离屏图像"]
fn native_geometry_selector_gpu_keeps_source_lifecycle() {
    exercise(true);
}
