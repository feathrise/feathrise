//! 只在测试中验证同一源图元的 RenderWorld 网格租约、原生 metadata、morph 和实际像素。
#![allow(unexpected_cfgs, reason = "仅隔离 GPU 构建启用的本地补丁实验条件")]

#[cfg(feathrise_native_geometry)]
#[path = "native_geometry_probe.rs"]
mod native_geometry;

use bevy::{
    asset::{AssetEventSystems, AssetId, RenderAssetUsages},
    camera::{primitives::Aabb, visibility::{NoAutoAabb, RenderLayers}},
    core_pipeline::core_3d::Opaque3d,
    ecs::change_detection::{DetectChanges, Tick},
    mesh::{Indices, PrimitiveTopology, VertexAttributeValues, morph::{MeshMorphWeights, MorphAttributes, MorphWeights}},
    pbr::{MeshInputUniform, MeshUniform, MorphIndices, MorphUniforms, RenderMeshInstances,
        collect_meshes_for_gpu_building, prepare_morph_descriptors},
    prelude::*,
    render::{Extract, ExtractSchedule, Render, RenderApp, RenderSystems, batching::NoAutomaticBatching,
        batching::gpu_preprocessing::BatchedInstanceBuffers, camera::DirtySpecializations,
        mesh::{RenderMesh, allocator::MeshAllocator, morph::RenderMorphTargetAllocator},
        render_asset::RenderAssets, render_resource::PipelineCache, renderer::RenderDevice,
        sync_world::MainEntity},
};
use super::{
    mesh_asset_versions::{self, MeshAssetVersions},
    mesh_equivalence::MeshVersions,
    palette_texture_probe::{binned, camera, matrix_limits, red_centroids, start_app},
};
use std::{thread, time::{Duration, Instant}};

#[derive(Resource)]
struct Lease {
    entity: Entity,
    original: Handle<Mesh>,
    tick: Tick,
    candidate: Handle<Mesh>,
    assets: MeshVersions,
    generation: u64,
    enabled: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Selection {
    entity: MainEntity,
    source: AssetId<Mesh>,
    candidate: Option<(AssetId<Mesh>, u64)>,
}

#[derive(Resource, Default)]
struct FrameSelection {
    incoming: Option<Selection>,
    applied: Option<(MainEntity, AssetId<Mesh>, Option<u64>)>,
}

fn extract_lease(
    lease: Extract<Option<Res<Lease>>>,
    sources: Extract<Query<Ref<Mesh3d>>>,
    versions: Extract<Res<MeshAssetVersions>>,
    assets: Extract<Res<Assets<Mesh>>>,
    mut selections: ResMut<FrameSelection>,
) {
    // 两个 native 准备阶段都读取这一份帧快照，已开启的租约也必须通过源实体和资产代次。
    selections.incoming = lease.as_ref().and_then(|lease| {
        let source = sources.get(lease.entity).ok()?;
        let candidate = (lease.enabled && source.0 == lease.original && source.last_changed() == lease.tick
            && versions.caught_up(assets.last_changed())
            && versions.pair(source.id(), lease.candidate.id()) == Some(lease.assets))
            .then(|| (lease.candidate.id(), lease.generation));
        Some(Selection { entity: lease.entity.into(), source: source.id(), candidate })
    });
}

fn loaded_selection(
    selection: Selection,
    allocator: &MeshAllocator,
    meshes: &RenderAssets<RenderMesh>,
    morph_targets: &RenderMorphTargetAllocator,
) -> (AssetId<Mesh>, Option<u64>) {
    selection.candidate.filter(|(asset, _)| {
        let morph_ready = match morph_targets {
            RenderMorphTargetAllocator::Image { mesh_id_to_image } => mesh_id_to_image.contains_key(asset),
            RenderMorphTargetAllocator::Storage => allocator.mesh_morph_target_slice(asset).is_some(),
        };
        meshes.get(*asset).is_some() && allocator.mesh_vertex_slice(asset).is_some() && morph_ready
    })
        .map_or((selection.source, None), |(asset, generation)| (asset, Some(generation)))
}

fn select_native_morph_mesh(
    selection: Res<FrameSelection>,
    instances: Res<RenderMeshInstances>,
    allocator: Res<MeshAllocator>,
    meshes: Res<RenderAssets<RenderMesh>>,
    morph_targets: Res<RenderMorphTargetAllocator>,
) {
    let Some(next) = selection.incoming else { return; };
    if let Some(instance) = instances.render_mesh_queue_data(next.entity) {
        // 原生 prepare_morph_descriptors 从当前 Mesh 取目标位移和顶点数，仍使用实体的原形态权重。
        instance.shared.set_mesh_asset_id(loaded_selection(next, &allocator, &meshes, &morph_targets).0);
    }
}

fn apply_native_mesh(
    mut selection: ResMut<FrameSelection>,
    instances: Res<RenderMeshInstances>,
    allocator: Res<MeshAllocator>,
    meshes: Res<RenderAssets<RenderMesh>>,
    morph_targets: Res<RenderMorphTargetAllocator>,
    gpu: Option<Res<BatchedInstanceBuffers<MeshUniform, MeshInputUniform>>>,
    morph: Res<MorphIndices>,
    mut specialization: ResMut<DirtySpecializations>,
) {
    let Some(next) = selection.incoming else { return; };
    let Some(instance) = instances.render_mesh_queue_data(next.entity) else { return; };
    let (asset, generation) = loaded_selection(next, &allocator, &meshes, &morph_targets);
    if let Some(gpu) = gpu {
        // GPU 提取可能刚用原 Mesh 重建输入。恢复候选时连同原生间接绘制所用的地址一并选择。
        let Some(vertex) = allocator.mesh_vertex_slice(&asset) else { return; };
        let uniform_index = instance.current_uniform_index.0;
        let Some(mut input) = gpu.current_input_buffer.get(uniform_index) else { return; };
        let index = allocator.mesh_index_slice(&asset);
        input.first_vertex_index = vertex.range.start;
        input.first_index_index = index.as_ref().map_or(0, |slice| slice.range.start);
        input.index_count = index.as_ref().map_or(vertex.range.len() as u32, |slice| slice.range.len() as u32);
        input.metadata_index = allocator.mesh_metadata_slice(&asset).map_or(0, |slice| slice.range.start);
        input.morph_descriptor_index = morph.morph_descriptor_index(next.entity).map_or(u32::MAX, |slot| slot.0);
        gpu.current_input_buffer.set(uniform_index, input);
    }
    instance.shared.set_mesh_asset_id(asset);
    let applied = (next.entity, asset, generation);
    if selection.applied != Some(applied) {
        // CPU 分支每帧原生重建实例，但只有租约实际换代才清除各视图保留的材质分箱。
        specialization.changed_renderables.insert(next.entity);
        selection.applied = Some(applied);
    }
}

fn install_versions(app: &mut App) {
    app.init_resource::<MeshAssetVersions>()
        .add_systems(PostUpdate, mesh_asset_versions::before_flush.before(AssetEventSystems))
        .add_systems(PostUpdate, mesh_asset_versions::collect.after(AssetEventSystems));
}

fn install(app: &mut App) {
    install_versions(app);
    app.sub_app_mut(RenderApp).init_resource::<FrameSelection>()
        .add_systems(ExtractSchedule, extract_lease)
        .add_systems(Render, (select_native_morph_mesh.before(prepare_morph_descriptors),
            apply_native_mesh.after(prepare_morph_descriptors).after(collect_meshes_for_gpu_building))
            .in_set(RenderSystems::PrepareMeshes));
}

fn mesh(positions: Vec<[f32; 3]>, indices: Vec<u16>, displacement: Vec3, with_uvs: bool) -> Mesh {
    let vertices = positions.len();
    let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0., 0., 1.]; vertices]);
    if with_uvs { mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, vec![[0.5, 0.5]; vertices]); }
    mesh.insert_indices(Indices::U16(indices));
    mesh.set_morph_targets(vec![MorphAttributes::new(displacement, Vec3::ZERO, Vec3::ZERO); vertices]);
    mesh
}

fn wait_for_opaque_views(app: &mut App, entities: [Entity; 2], gpu: bool, views: usize) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        app.update();
        let render = app.sub_app(RenderApp).world();
        let pipelines = binned::<Opaque3d>(render);
        let cache = render.resource::<PipelineCache>();
        // GPU 收集先看到新图元，原生 prepare_morph_descriptors 要等下一帧才能分配槽。
        let morphs = render.resource::<MorphIndices>();
        let slots = entities.map(|entity| morphs.morph_descriptor_index(entity.into()));
        if pipelines.len() == views && pipelines.iter().all(|&id| cache.get_render_pipeline(id).is_some())
            && (!gpu || slots.iter().all(Option::is_some)) { return; }
        assert!(Instant::now() < deadline, "原生不透明通道未就绪，实体 {entities:?}，morph 槽 {slots:?}");
        thread::sleep(Duration::from_millis(5));
    }
}

fn wait_for_opaque(app: &mut App, entities: [Entity; 2], gpu: bool) {
    wait_for_opaque_views(app, entities, gpu, 2);
}

fn wait_for_asset(app: &mut App, asset: AssetId<Mesh>) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        app.update();
        let render = app.sub_app(RenderApp).world();
        if render.resource::<MeshAllocator>().mesh_metadata_slice(&asset).is_some() { return; }
        assert!(Instant::now() < deadline, "量化夹具未分配原生元数据");
        thread::sleep(Duration::from_millis(5));
    }
}

fn check_effective_gpu_mesh(app: &App, entity: Entity, asset: AssetId<Mesh>, gpu: bool, compressed: bool) {
    let world = app.sub_app(RenderApp).world();
    let entity: MainEntity = entity.into();
    let instances = world.resource::<RenderMeshInstances>();
    assert_eq!(instances.mesh_asset_id(entity), Some(asset));
    assert_eq!(matches!(instances, RenderMeshInstances::GpuBuilding(_)), gpu);
    let morph_indices = world.resource::<MorphIndices>();
    let morph = world.resource::<MorphUniforms>();
    let allocator = world.resource::<MeshAllocator>();
    if gpu {
        let morph_slot = morph_indices.morph_descriptor_index(entity).unwrap();
        let descriptor = morph.descriptors_buffer.as_ref().unwrap().values()[morph_slot.0 as usize];
        assert_eq!(descriptor.targets_offset, allocator.mesh_morph_target_slice(&asset).unwrap().range.start);
        assert_eq!(descriptor.vertex_count, world.resource::<RenderAssets<RenderMesh>>().get(asset).unwrap().vertex_count);
        let index = instances.render_mesh_queue_data(entity).unwrap().current_uniform_index.0;
        let input = world.resource::<BatchedInstanceBuffers<MeshUniform, MeshInputUniform>>()
            .current_input_buffer.get(index).unwrap();
        assert_eq!(input.first_vertex_index, allocator.mesh_vertex_slice(&asset).unwrap().range.start);
        let index_slice = allocator.mesh_index_slice(&asset).unwrap();
        assert_eq!(input.first_index_index, index_slice.range.start);
        assert_eq!(input.index_count, index_slice.range.len() as u32);
        let metadata = allocator.mesh_metadata_slice(&asset);
        if compressed {
            let slot = metadata.expect("量化候选必须分配原生解码元数据").range.start;
            assert_ne!(slot, 0, "候选元数据必须不同于原生 0 回退");
            assert_eq!(input.metadata_index, slot);
        } else {
            assert!(metadata.is_none());
            assert_eq!(input.metadata_index, 0);
        }
        assert_eq!(input.morph_descriptor_index, morph_slot.0);
    } else {
        let MorphIndices::Uniform { current, .. } = morph_indices else { panic!("CPU 预处理未使用 uniform") };
        assert!(current.contains_key(&entity), "候选仍使用源实体的原生 morph 权重槽");
        assert!(morph.descriptors_buffer.is_none());
        let RenderMorphTargetAllocator::Image { mesh_id_to_image } = world.resource::<RenderMorphTargetAllocator>()
            else { panic!("CPU 预处理未使用原生 morph 图像") };
        assert!(mesh_id_to_image.contains_key(&asset));
    }
}

fn exercise(gpu: bool) {
    let mut app = start_app((!gpu).then(matrix_limits));
    let limits = app.sub_app(RenderApp).world().resource::<RenderDevice>().limits();
    println!("GPU 预处理 {gpu}，storage buffers/textures={},{}，compute workgroup X={}",
        limits.max_storage_buffers_per_shader_stage, limits.max_storage_textures_per_shader_stage,
        limits.max_compute_workgroup_size_x);
    if !gpu {
        assert_eq!(limits.max_storage_buffers_per_shader_stage, 0);
        assert_eq!(limits.max_storage_textures_per_shader_stage, 0);
        assert_eq!(limits.max_compute_workgroup_size_x, 0);
    }
    install(&mut app);
    let mut assets = app.world_mut().resource_mut::<Assets<Mesh>>();
    let original_mesh = mesh(vec![[-1.1, -0.25, 0.], [-0.4, -0.25, 0.], [-0.4, 0.25, 0.01], [-1.1, 0.25, 0.01]],
        vec![0, 1, 2, 0, 2, 3], Vec3::ZERO, false);
    let original = assets.add(original_mesh.clone());
    let mut compressed_mesh = original_mesh;
    compressed_mesh.compress_positions().unwrap();
    // 先保留一个真实量化资产，使候选 metadata 槽可与 0 回退区分。
    let priming_mesh = assets.add(compressed_mesh);
    wait_for_asset(&mut app, priming_mesh.id());
    let mut candidate_mesh = mesh(vec![[0.4, -0.25, 0.], [1.1, -0.25, 0.], [1.1, 0.25, 0.01], [0.4, 0.25, 0.01], [0.75, 0., 0.005]],
        vec![0, 1, 4, 1, 2, 4, 2, 3, 4, 3, 0, 4], Vec3::Y * 0.6, true);
    candidate_mesh.compress_positions().unwrap();
    let candidate = app.world_mut().resource_mut::<Assets<Mesh>>().add(candidate_mesh);
    let world = app.world_mut();
    let morph = world.spawn(MorphWeights::new(vec![0.75], Some(original.clone())).unwrap()).id();
    let material = world.resource_mut::<Assets<StandardMaterial>>().add(StandardMaterial {
        base_color: Color::srgb(1., 0., 0.), unlit: true, ..default()
    });
    let bounds = Aabb::from_min_max(Vec3::new(-1.2, -0.3, -0.1), Vec3::new(1.2, 0.8, 0.1));
    let mut pair = [(Entity::PLACEHOLDER, None), (Entity::PLACEHOLDER, None)];
    for (layer, (entity, target)) in pair.iter_mut().enumerate() {
        let layers = RenderLayers::layer(layer);
        // 两种几何和形态都在这个夹具的共同范围内，原实体仍使用其原生裁剪组件。
        *entity = world.spawn((Mesh3d(original.clone()), MeshMaterial3d(material.clone()), NoAutomaticBatching,
            MeshMorphWeights::Reference(morph), NoAutoAabb, bounds, layers.clone())).id();
        *target = Some(camera(world, layers, layer as isize, 0., false));
    }
    let [(source, first), (control, second)] = pair;
    let targets = [("租约实例", first.unwrap()), ("同源旁路实例", second.unwrap())];
    {
        let mut versions = world.resource_mut::<MeshAssetVersions>();
        versions.watch(original.id());
        versions.watch(candidate.id());
    }
    wait_for_opaque(&mut app, [source, control], gpu);
    check_effective_gpu_mesh(&app, source, original.id(), gpu, false);
    let before = red_centroids(&mut app, &targets);
    let world = app.world_mut();
    let tick = world.get_entity(source).unwrap().get_ref::<Mesh3d>().unwrap().last_changed();
    let assets = world.resource::<MeshAssetVersions>().pair(original.id(), candidate.id()).unwrap();
    world.insert_resource(Lease { entity: source, original: original.clone(), tick, candidate: candidate.clone(),
        assets, generation: 1, enabled: true });
    wait_for_opaque(&mut app, [source, control], gpu);
    check_effective_gpu_mesh(&app, source, candidate.id(), gpu, true);
    check_effective_gpu_mesh(&app, control, original.id(), gpu, false);
    let after = red_centroids(&mut app, &targets);
    assert!(after[0].x - before[0].x > 20. && before[0].y - after[0].y > 7., "候选几何或 morph 未实际绘制：{before:?} → {after:?}");
    assert_eq!(before[1], after[1], "同源另一实例错误使用租约");
    let world = app.world_mut();
    assert_eq!(world.get_entity(source).unwrap().get_ref::<Mesh3d>().unwrap().last_changed(), tick);
    assert_eq!(world.get::<Mesh3d>(source).unwrap().id(), original.id());
    assert_eq!(world.get::<MeshMaterial3d<StandardMaterial>>(source).unwrap().id(), material.id());
    assert_eq!(world.get::<Aabb>(source), Some(&bounds));
    assert_eq!(world.get::<Transform>(source), Some(&Transform::IDENTITY));
    assert_eq!(world.get::<Visibility>(source), Some(&Visibility::Inherited));
    world.resource_mut::<Lease>().enabled = false;
    wait_for_opaque(&mut app, [source, control], gpu);
    check_effective_gpu_mesh(&app, source, original.id(), gpu, false);
    assert_eq!(red_centroids(&mut app, &targets), before);

    // 同一 Mesh 句柄被外部原位更新时，旧租约的组开关重开也必须保持撤销。
    {
        let world = app.world_mut();
        world.resource_mut::<Lease>().enabled = true;
        let mut assets = world.resource_mut::<Assets<Mesh>>();
        let mut mesh = assets.get_mut(&original).unwrap();
        let VertexAttributeValues::Float32x3(positions) = mesh.attribute_mut(Mesh::ATTRIBUTE_POSITION).unwrap()
            else { panic!("源图元位置格式已变") };
        for position in positions { position[1] += 0.22; }
    }
    wait_for_opaque(&mut app, [source, control], gpu);
    let lease = app.world().resource::<Lease>();
    let versions = app.world().resource::<MeshAssetVersions>();
    assert_ne!(versions.pair(original.id(), candidate.id()), Some(lease.assets));
    check_effective_gpu_mesh(&app, source, original.id(), gpu, false);
    let reloaded = red_centroids(&mut app, &targets);
    assert_eq!(reloaded[0], reloaded[1]);
    assert!((before[0].x - reloaded[0].x).abs() < 1. && before[0].y - reloaded[0].y > 3.,
        "源资产原位更新未显示实际改动：{before:?} → {reloaded:?}");
    println!("GPU 预处理 {gpu}，原生租约像素 {before:?} → {after:?}，撤销及原位热更新后 {reloaded:?}");
}

#[test]
#[ignore = "真实 GPU 离屏，检查 CPU 预处理的原生租约、形态和像素"]
fn native_mesh_lease_cpu_preserves_source_and_morph() { exercise(false); }

#[test]
#[ignore = "真实 GPU 离屏，检查 GPU 预处理的原生租约、元数据、形态和像素"]
fn native_mesh_lease_gpu_updates_input_metadata_and_morph() { exercise(true); }
