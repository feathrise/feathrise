//! 真实 native Camera 和 Shadow 裁剪使用同一个宽关节 bounds。

#[path = "native_wide_culling_budget_probe.rs"]
mod culling_budget;

use super::{color_centroid, matrix_limits, probe_pipeline, read_attachments, read_target_pixels,
    setup_fixture, start_app, wait_for_live_textures, wait_for_native_passes};
use bevy::{
    camera::{primitives::Aabb, visibility::{DynamicSkinnedMeshBounds, NoFrustumCulling, RenderLayers, ViewVisibility}},
    light::{CascadeShadowConfigBuilder, DirectionalLightShadowMap},
    pbr::RenderMeshInstances,
    prelude::*,
    render::{RenderApp, batching::gpu_preprocessing::{GpuPreprocessingMode, GpuPreprocessingSupport}, renderer::RenderDevice},
};

#[test]
#[ignore = "只用本地 bevy_mesh 和 bevy_pbr 补丁运行，高位关节 native 视锥、实际阴影及 morph"]
fn patched_native_wide_joint_bounds_keep_camera_and_shadows_visible() {
    exercise(false);
    exercise(true);
}

fn exercise(gpu_preprocessing: bool) {
    let mut app = start_app((!gpu_preprocessing).then(matrix_limits));
    let fixture = setup_fixture(app.world_mut(), 70_000);
    let world = app.world_mut();
    world.insert_resource(DirectionalLightShadowMap { size: super::SHADOW_SIDE as usize });
    let light = world.query_filtered::<Entity, With<DirectionalLight>>().single(world).unwrap();
    world.entity_mut(light).insert((RenderLayers::layer(0), CascadeShadowConfigBuilder {
        num_cascades: 1, maximum_distance: 8., ..default()
    }.build()));

    let source = fixture.drawables[0];
    let mesh = world.get::<Mesh3d>(source).unwrap().0.clone();
    {
        let mut meshes = world.resource_mut::<Assets<Mesh>>();
        let mut mesh = meshes.get_mut(&mesh).unwrap();
        mesh.generate_skinned_mesh_bounds().expect("须使用已扩宽原生 bounds 的本地 bevy_mesh 补丁");
        let mut bounds = mesh.skinned_mesh_bounds().unwrap().clone();
        assert_eq!(bounds.aabb_index_to_joint_index.len(), 1);
        assert_eq!(u64::from(bounds.aabb_index_to_joint_index[0].0), 70_000);
        // 夹具的单一正向 morph 位移为 0.48，两个采样权重都在 [0, 1] 内。
        bounds.aabbs[0].center.y += 0.24;
        bounds.aabbs[0].half_size.y += 0.24;
        mesh.set_skinned_mesh_bounds(Some(bounds));
    }
    for &entity in &fixture.drawables {
        world.entity_mut(entity).remove::<NoFrustumCulling>().insert(DynamicSkinnedMeshBounds);
    }
    wait_for_native_passes(&mut app);
    if !gpu_preprocessing { wait_for_live_textures(&mut app, &fixture.drawables); }
    let render = app.sub_app(RenderApp).world();
    assert_eq!(matches!(render.resource::<RenderMeshInstances>(), RenderMeshInstances::GpuBuilding(_)), gpu_preprocessing);
    let preprocessing = match render.resource::<GpuPreprocessingSupport>().max_supported_mode {
        GpuPreprocessingMode::None => "CPU 预处理",
        GpuPreprocessingMode::PreprocessingOnly => "GPU 预处理",
        GpuPreprocessingMode::Culling => "GPU 预处理和剔除",
    };
    let probe = probe_pipeline(render.resource::<RenderDevice>());
    let target = &fixture.targets[0].1;
    let before = read_attachments(&mut app, target, &probe);
    let before_local_x = app.world().get::<Aabb>(source).unwrap().center.x;
    assert!(before_local_x < -100., "原生 bounds 须以静置位置在视锥外的真实实体为局部原点");

    let world = app.world_mut();
    world.get_mut::<Transform>(fixture.driving_joint).unwrap().translation.x = 0.75;
    world.get_mut::<MorphWeights>(fixture.morph).unwrap().weights_mut()[0] = 0.9;
    app.update();
    let after = read_attachments(&mut app, target, &probe);
    let after_local_x = app.world().get::<Aabb>(source).unwrap().center.x;
    assert!((after_local_x - before_local_x - 1.5).abs() < 0.01);
    assert!(after.depth_center.x - before.depth_center.x > 20. && before.depth_center.y - after.depth_center.y > 5.,
        "真实蒙皮和 morph 位移须继续通过原生深度裁剪：{before:?} → {after:?}");
    assert!(after.shadow_center.distance(before.shadow_center) > 3., "真实阴影也应通过同一个高位关节 AABB");
    assert!(fixture.drawables.iter().all(|&entity| app.world().get::<ViewVisibility>(entity).unwrap().get()));

    app.world_mut().get_mut::<Transform>(fixture.driving_joint).unwrap().translation.x = 100.;
    let pixels = read_target_pixels(&mut app, &fixture.targets[..1]).pop().unwrap();
    assert!(color_centroid(&pixels, 2).is_none(), "高位关节确实离开视锥后，原生裁剪应屏蔽网格像素");
    assert!(!app.world().get::<ViewVisibility>(source).unwrap().get());
    println!("{preprocessing}，原生宽关节 AABB 局部 X {before_local_x} → {after_local_x}，实际深度与阴影 {before:?} → {after:?}");
}
