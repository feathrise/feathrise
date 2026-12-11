//! 真实 PBR 离屏回归，核对网格存储属性数与着色器顶点输入槽的区别。

use super::palette_texture_probe::{
    binned, camera, color_centroid,
    native_skin_pass_pixels::{SHADOW_SIDE, probe_pipeline, read_attachments},
    read_target_pixels, start_app,
};
use bevy::{
    camera::visibility::RenderLayers,
    core_pipeline::{core_3d::Opaque3d, prepass::Opaque3dPrepass},
    light::{CascadeShadowConfigBuilder, DirectionalLightShadowMap, PointLightShadowMap},
    mesh::{MeshVertexAttribute, VertexAttributeValues, VertexFormat},
    pbr::Shadow,
    prelude::*,
    render::{
        RenderApp,
        batching::NoAutomaticBatching,
        render_resource::{CachedRenderPipelineId, PipelineCache},
        renderer::RenderDevice,
        settings::WgpuLimits,
    },
};
use std::time::{Duration, Instant};

const MAX_INPUTS: u32 = 16;
const EXTRA_ATTRIBUTES: u64 = 20;

fn wait_for_comparison_pipelines(app: &mut App) -> [Vec<CachedRenderPipelineId>; 2] {
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        app.update();
        let world = app.sub_app(RenderApp).world();
        let cache = world.resource::<PipelineCache>();
        let passes = [binned::<Opaque3d>(world), binned::<Opaque3dPrepass>(world)];
        let shadows = binned::<Shadow>(world);
        let ready = |ids: &[CachedRenderPipelineId]| {
            ids.iter()
                .all(|&id| cache.get_render_pipeline(id).is_some())
        };
        if passes.iter().all(|ids| ids.len() == 2 && ready(ids))
            && shadows.len() >= 2
            && ready(&shadows)
        {
            return passes;
        }
        assert!(
            Instant::now() < deadline,
            "两网格的原生主通道、前置或阴影未就绪：{passes:?}, {shadows:?}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
#[ignore = "真实 GPU 离屏：16 个顶点输入槽下核对 20 个未用属性的主通道和前置像素"]
fn native_pbr_draws_more_stored_vertex_attributes_than_device_inputs() {
    // 给设备请求真实顶点输入槽限制。保留适配器的片元纹理能力，隔离两个不同的设备限额。
    let mut app = start_app(Some(WgpuLimits {
        max_vertex_attributes: MAX_INPUTS,
        ..WgpuLimits::unlimited()
    }));
    let limits = app
        .sub_app(RenderApp)
        .world()
        .resource::<RenderDevice>()
        .limits();
    assert_eq!(limits.max_vertex_attributes, MAX_INPUTS);
    let world = app.world_mut();
    world.insert_resource(DirectionalLightShadowMap {
        size: SHADOW_SIDE as usize,
    });
    world.insert_resource(PointLightShadowMap {
        size: SHADOW_SIDE as usize,
    });

    let control = Mesh::from(Rectangle::new(0.7, 0.7));
    let mut augmented = control.clone();
    let vertex_count = augmented.count_vertices();
    for index in 0..EXTRA_ATTRIBUTES {
        let descriptor =
            MeshVertexAttribute::new("unused_custom", 10_000 + index, VertexFormat::Float32);
        let values = (0..vertex_count)
            .map(|vertex| (index * 10 + vertex as u64) as f32)
            .collect();
        augmented.insert_attribute(descriptor, VertexAttributeValues::Float32(values));
    }
    let stored = augmented.attributes().count();
    assert_eq!(
        stored,
        control.attributes().count() + EXTRA_ATTRIBUTES as usize
    );
    assert!(stored > MAX_INPUTS as usize);

    let material = world
        .resource_mut::<Assets<StandardMaterial>>()
        .add(StandardMaterial {
            base_color: Color::srgb(1., 0., 0.),
            unlit: true,
            ..default()
        });
    // 两个相机分别只读取一个网格。光源、变换和原生材质相同，使实际像素可直接比较。
    let targets = [control, augmented]
        .into_iter()
        .zip(["对照", "额外属性"])
        .enumerate()
        .map(|(index, (mesh, label))| {
            let layer = RenderLayers::layer(index);
            let mesh = world.resource_mut::<Assets<Mesh>>().add(mesh);
            world.spawn((
                Mesh3d(mesh),
                MeshMaterial3d(material.clone()),
                layer.clone(),
                NoAutomaticBatching,
            ));
            world.spawn((
                DirectionalLight {
                    shadow_maps_enabled: true,
                    ..default()
                },
                layer.clone(),
                Transform::from_xyz(2., 4., 3.).looking_at(Vec3::ZERO, Vec3::Y),
                CascadeShadowConfigBuilder {
                    num_cascades: 1,
                    maximum_distance: 8.,
                    ..default()
                }
                .build(),
            ));
            (label, camera(world, layer, index as isize, 0.0, false))
        })
        .collect::<Vec<_>>();

    let passes = wait_for_comparison_pipelines(&mut app);
    let render = app.sub_app(RenderApp).world();
    let cache = render.resource::<PipelineCache>();
    for (name, ids) in ["不透明主通道", "深度和法线前置"].into_iter().zip(passes) {
        let mut layouts = ids
            .into_iter()
            .map(|id| {
                let buffers = &cache.get_render_pipeline_descriptor(id).vertex.buffers;
                assert_eq!(buffers.len(), 1);
                &buffers[0]
            })
            .collect::<Vec<_>>();
        layouts.sort_by_key(|layout| layout.array_stride);
        let [control, augmented] = layouts.as_slice() else {
            unreachable!("每个通道均有两个对照项")
        };
        assert_eq!(
            augmented.attributes, control.attributes,
            "{name} 实际顶点输入布局改变"
        );
        assert!(!augmented.attributes.is_empty());
        assert!(augmented.attributes.len() <= limits.max_vertex_attributes as usize);
        assert!(
            augmented
                .attributes
                .iter()
                .all(|attribute| attribute.shader_location < limits.max_vertex_attributes)
        );
        assert_eq!(
            augmented.array_stride,
            control.array_stride + EXTRA_ATTRIBUTES * size_of::<f32>() as u64,
            "{name} 必须保留存储属性占用的实际顶点步长"
        );
        assert!(augmented.array_stride <= u64::from(limits.max_vertex_buffer_array_stride));
        println!(
            "{name}：{stored} 个存储属性，{} 个输入，步长 {} → {} 字节",
            augmented.attributes.len(),
            control.array_stride,
            augmented.array_stride
        );
    }

    let probe = probe_pipeline(render.resource::<RenderDevice>());
    let pixels = read_target_pixels(&mut app, &targets);
    let control = color_centroid(&pixels[0], 2).expect("主通道对照没有实际红色像素");
    let augmented = color_centroid(&pixels[1], 2).expect("主通道额外属性网格没有实际红色像素");
    assert!(
        pixels[0] == pixels[1],
        "主通道颜色像素不一致，对照 {control:?}，额外属性 {augmented:?}"
    );
    // 原有采样助手从原生附件实际读取深度像素并核对每个深度像素的法线。
    let control_prepass = read_attachments(&mut app, &targets[0].1, &probe);
    let augmented_prepass = read_attachments(&mut app, &targets[1].1, &probe);
    assert_eq!(augmented_prepass.depth_center, control_prepass.depth_center);
    assert!(augmented_prepass.depth_center.distance(augmented) <= 1.0);
    println!(
        "主通道实际红色重心 {augmented:?}，前置深度/法线重心 {:?}",
        augmented_prepass.depth_center
    );
}
