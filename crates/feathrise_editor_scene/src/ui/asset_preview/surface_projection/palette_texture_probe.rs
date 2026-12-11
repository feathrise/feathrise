//! 离屏实验：校验原生材质通道的矩阵纹理布局，以及临时宽关节属性的实际变形。

#![allow(unexpected_cfgs, reason = "仅隔离 GPU 构建启用的本地补丁实验条件")]

#[path = "texture_pixels_probe.rs"]
mod texture_pixels;
#[path = "native_skin_pass_pixels.rs"]
pub(super) mod native_skin_pass_pixels;
#[path = "skin_compute_limits_probe.rs"]
mod skin_compute_limits;
#[cfg(feathrise_native_geometry)]
#[path = "native_skin_texture_parts_probe.rs"]
mod native_skin_texture_parts;
#[cfg(feathrise_native_instance_hold)]
#[path = "native_instance_render_hold_probe.rs"]
mod native_instance_render_hold;

use bevy::{
    camera::{ClearColorConfig, RenderTarget, primitives::Aabb, visibility::{NoFrustumCulling, RenderLayers, ViewVisibility}},
    core_pipeline::{
        core_3d::{AlphaMask3d, Opaque3d, Transparent3d},
        deferred::{AlphaMask3dDeferred, Opaque3dDeferred},
        prepass::{AlphaMask3dPrepass, DeferredPrepass, DepthPrepass, MotionVectorPrepass,
            NormalPrepass, Opaque3dPrepass},
    },
    material::OpaqueRendererMethod,
    mesh::{VertexAttributeValues, VertexFormat, morph::{MeshMorphWeights, MorphAttributes, MorphWeights},
        skinning::{SkinnedMesh, SkinnedMeshInverseBindposes}},
    pbr::{RenderMeshInstances, ScreenSpaceTransmission, Shadow, Transmissive3d, skins_use_uniform_buffers},
    prelude::*,
    render::{
        RenderApp, RenderPlugin, batching::{NoAutomaticBatching,
            gpu_preprocessing::{GpuPreprocessingMode, GpuPreprocessingSupport}},
        error_handler::RenderErrorHandler, pipelined_rendering::PipelinedRenderingPlugin,
        gpu_readback::{Readback, ReadbackComplete},
        render_phase::{BinnedPhaseItem, CachedRenderPipelinePhaseItem, PhaseItemExtraIndex,
            SortedPhaseItem, ViewBinnedRenderPhases, ViewSortedRenderPhases},
        render_resource::{BindingType, CachedRenderPipelineId, PipelineCache, PipelineDescriptor,
            RenderPipelineDescriptor, ShaderStages, TextureFormat, TextureSampleType, TextureUsages,
            TextureViewDimension},
        renderer::{RenderAdapter, RenderDevice},
        settings::{WgpuLimits, WgpuSettings, WgpuSettingsPriority},
        view::Msaa,
    },
    shader::{Shader, ShaderDefVal, Source},
    window::ExitCondition,
    winit::WinitPlugin,
};
use std::{collections::HashSet, sync::mpsc, thread, time::{Duration, Instant}};

const LIBRARY: &str = "embedded://bevy_pbr/render/skinning.wesl";
const DEFINE: &str = "FEATHRISE_PROBE_SKIN_TEXTURE";
const SIZE: u32 = 64;
const MATRIX_LOOKUP: &str = r#"
fn probe_texel(source: texture_2d<f32>, index: u32) -> vec4<f32> {
    let width = textureDimensions(source).x;
    return textureLoad(source, vec2<i32>(i32(index % width), i32(index / width)), 0);
}

fn probe_joint(source: texture_2d<f32>, joint: u32) -> mat4x4<f32> {
    let first = joint * 4u;
    return mat4x4<f32>(probe_texel(source, first), probe_texel(source, first + 1u),
        probe_texel(source, first + 2u), probe_texel(source, first + 3u));
}

fn probe_skin_model(source: texture_2d<f32>, joints: vec4<u32>, weights: vec4<f32>) -> mat4x4<f32> {
    return probe_joint(source, joints.x) * weights.x + probe_joint(source, joints.y) * weights.y
        + probe_joint(source, joints.z) * weights.z + probe_joint(source, joints.w) * weights.w;
}
"#;

fn matrix_binding() -> BindingType {
    BindingType::Texture { sample_type: TextureSampleType::Float { filterable: false },
        view_dimension: TextureViewDimension::D2, multisampled: false }
}

/// 复用真正加载的 Bevy 模块及其 import 名称。对照管线仍编译原来的 uniform 分支。
fn texture_library(native: &Shader) -> Shader {
    let Source::Wesl(original) = &native.source else { panic!("预期 Bevy 蒙皮模块使用 WESL") };
    let mut rewritten = original.replace("\r\n", "\n");
    for (uniform, texture) in [("joint_matrices", "skin_texture"), ("prev_joint_matrices", "prev_skin_texture")] {
        let start = format!("@if(SKINS_USE_UNIFORM_BUFFERS)\n    return weights.x * {uniform}.data[indexes.x]");
        assert!(rewritten.contains(&start), "Bevy 蒙皮读取点已变更：{uniform}");
        rewritten = rewritten.replace(&start, &format!(
            "@if({DEFINE})\n    return probe_skin_model({texture}, indexes, weights);\n{start}"));
    }
    for condition in ["SKINNED && SKINS_USE_UNIFORM_BUFFERS", "SKINNED && !SKINS_USE_UNIFORM_BUFFERS",
        "SKINS_USE_UNIFORM_BUFFERS", "!SKINS_USE_UNIFORM_BUFFERS"] {
        rewritten = rewritten.replace(&format!("@if({condition})"), &format!("@if({condition} && !{DEFINE})"));
    }
    rewritten.push_str(r#"
@if(SKINNED && FEATHRISE_PROBE_SKIN_TEXTURE)
@group(2) @binding(1) var skin_texture: texture_2d<f32>;
@if(SKINNED && FEATHRISE_PROBE_SKIN_TEXTURE)
@group(2) @binding(6) var prev_skin_texture: texture_2d<f32>;
"#);
    rewritten.push_str(&format!("@if(SKINNED && {DEFINE}) {{\n{MATRIX_LOOKUP}\n}}\n"));
    let mut experimental = native.clone();
    experimental.source = Source::Wesl(rewritten.into());
    experimental
}

pub(super) fn binned<P: BinnedPhaseItem + CachedRenderPipelinePhaseItem>(world: &World) -> Vec<CachedRenderPipelineId> {
    world.resource::<ViewBinnedRenderPhases<P>>().values().flat_map(|phase| {
        phase.unbatchable_meshes.iter().map(|((batch, bin), instances)| {
            let (&main, &entity) = instances.entities.iter().next().expect("原生分箱为空");
            P::new(batch.clone(), bin.clone(), (entity, main), 0..1, PhaseItemExtraIndex::None).cached_pipeline()
        })
    }).collect()
}

fn sorted<P: SortedPhaseItem + CachedRenderPipelinePhaseItem>(world: &World) -> Vec<CachedRenderPipelineId> {
    world.resource::<ViewSortedRenderPhases<P>>().values()
        .flat_map(|phase| phase.items.values().map(P::cached_pipeline)).collect()
}

pub(crate) struct Fixture {
    pub(crate) driving_joint: Entity,
    morph: Entity,
    pub(crate) drawables: Vec<Entity>,
    pub(crate) targets: Vec<(&'static str, Handle<Image>)>,
}

pub(super) fn camera(world: &mut World, layers: RenderLayers, order: isize, height: f32, deferred: bool) -> Handle<Image> {
    let mut image = Image::new_target_texture(SIZE, SIZE, TextureFormat::Bgra8UnormSrgb, None);
    image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
    let target = world.resource_mut::<Assets<Image>>().add(image);
    let mut camera = world.spawn((Camera3d::default(), Camera {
        order, clear_color: ClearColorConfig::Custom(Color::BLACK), ..default()
    }, RenderTarget::from(target.clone()), Transform::from_xyz(0., height, 3.).looking_at(Vec3::ZERO, Vec3::Y),
        layers, Msaa::Off, ScreenSpaceTransmission { steps: 2, ..default() }, DepthPrepass,
        NormalPrepass, MotionVectorPrepass));
    if deferred { camera.insert(DeferredPrepass); }
    target
}

pub(crate) fn setup_fixture(world: &mut World, joint_index: u32) -> Fixture {
    let mut mesh = Mesh::from(Rectangle::new(0.7, 0.7));
    let vertices = mesh.count_vertices();
    let mut descriptor = Mesh::ATTRIBUTE_JOINT_INDEX;
    let vertex_joints = if let Ok(local) = u16::try_from(joint_index) {
        VertexAttributeValues::Uint16x4(vec![[local, 0, 0, 0]; vertices])
    } else {
        // 运行时草稿仍用原生蒙皮属性 id，实际顶点输入改用 u32，独立于 GLB 的落盘位宽。
        descriptor.format = VertexFormat::Uint32x4;
        VertexAttributeValues::Uint32x4(vec![[joint_index, 0, 0, 0]; vertices])
    };
    mesh.insert_attribute(descriptor, vertex_joints);
    mesh.insert_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT, vec![[1., 0., 0., 0.]; vertices]);
    mesh.set_morph_targets(vec![MorphAttributes::new(Vec3::Y * 0.48, Vec3::ZERO, Vec3::ZERO); vertices]);
    let mesh = world.resource_mut::<Assets<Mesh>>().add(mesh);
    let morph = world.spawn(MorphWeights::new(vec![0.15], Some(mesh.clone())).unwrap()).id();
    let rest = world.spawn(Transform::IDENTITY).id();
    let driving_joint = world.spawn(Transform::from_xyz(-0.75, 0., 0.)).id();
    let high = joint_index as usize;
    let mut joints = vec![rest; high + 1];
    joints[high] = driving_joint;
    let mut inverse = vec![Mat4::IDENTITY; joints.len()];
    inverse[high] = Mat4::from_translation(Vec3::Y * 0.05);
    let inverse_bindposes = world.resource_mut::<Assets<SkinnedMeshInverseBindposes>>()
        .add(SkinnedMeshInverseBindposes::from(inverse));
    let mut targets = Vec::new();
    let mut drawables = Vec::new();
    for (layer, (name, alpha_mode, transmission, deferred)) in [
        ("前向不透明", AlphaMode::Opaque, 0., false), ("前向遮罩", AlphaMode::Mask(0.2), 0., false),
        ("透明", AlphaMode::Blend, 0., false), ("透射", AlphaMode::Opaque, 0.6, false),
        ("延迟不透明", AlphaMode::Opaque, 0., true), ("延迟遮罩", AlphaMode::Mask(0.2), 0., true),
    ].into_iter().enumerate() {
        let material = world.resource_mut::<Assets<StandardMaterial>>().add(StandardMaterial {
            alpha_mode, specular_transmission: transmission, unlit: true,
            base_color: Color::srgba(1., 0., 0., 0.8),
            opaque_render_method: if deferred { OpaqueRendererMethod::Deferred }
                else { OpaqueRendererMethod::Forward },
            ..default()
        });
        let layers = RenderLayers::layer(layer);
        // 静置网格包围盒在视锥外，真实关节仍把变形后的表面带回视锥。
        let body = world.spawn((Mesh3d(mesh.clone()), MeshMaterial3d(material),
            Transform::from_xyz(100., 0., 0.), Aabb::from_min_max(Vec3::splat(-0.35), Vec3::splat(0.35)),
            NoFrustumCulling, NoAutomaticBatching, layers.clone(), MeshMorphWeights::Reference(morph),
            SkinnedMesh { joints: joints.clone(), inverse_bindposes: inverse_bindposes.clone() })).id();
        drawables.push(body);
        targets.push((name, camera(world, layers, layer as isize, 0.0, deferred)));
    }
    camera(world, RenderLayers::from_layers(&[2, 3]), drawables.len() as isize, 0.4, false);
    world.spawn((DirectionalLight { shadow_maps_enabled: true, ..default() },
        RenderLayers::from_layers(&[0, 1]),
        Transform::from_xyz(2., 4., 3.).looking_at(Vec3::ZERO, Vec3::Y)));
    Fixture { driving_joint, morph, drawables, targets }
}

pub(crate) fn start_app(constrained_limits: Option<WgpuLimits>) -> App {
    let mut app = build_probe_app(constrained_limits, false);
    app.finish();
    app.cleanup();
    app
}

pub(crate) fn build_probe_app(constrained_limits: Option<WgpuLimits>, pipelined: bool) -> App {
    let mut settings = WgpuSettings { constrained_limits, ..default() };
    if settings.constrained_limits.is_some() {
        // 只遮蔽实验指定的能力，其他能力仍读取适配器，避免默认 WebGPU 限额冒充设备限额。
        settings.priority = WgpuSettingsPriority::Functionality;
    }
    let mut app = App::new();
    let plugins = DefaultPlugins
        .set(WindowPlugin { primary_window: None, exit_condition: ExitCondition::DontExit, ..default() })
        .set(RenderPlugin { render_creation: settings.into(),
            synchronous_pipeline_compilation: true, ..default() })
        .disable::<WinitPlugin>().disable::<bevy::log::LogPlugin>();
    let plugins = if pipelined { plugins } else { plugins.disable::<PipelinedRenderingPlugin>() };
    app.add_plugins(plugins);
    app.insert_resource(RenderErrorHandler(|error, _, _| panic!("矩阵纹理实验 GPU 错误：{error:?}")));
    app
}

fn fragment_textures(descriptor: &RenderPipelineDescriptor) -> u32 {
    descriptor.layout.iter().flat_map(|layout| &layout.entries)
        .filter(|entry| entry.visibility.contains(ShaderStages::FRAGMENT)
            && matches!(entry.ty, BindingType::Texture { .. }))
        .map(|entry| entry.count.map_or(1, |count| count.get())).sum()
}

pub(crate) fn wait_for_native_passes(app: &mut App) -> HashSet<CachedRenderPipelineId> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        app.update();
        let world = app.sub_app(RenderApp).world();
        let pipelines = [binned::<Opaque3d>(world), binned::<AlphaMask3d>(world),
            sorted::<Transparent3d>(world), sorted::<Transmissive3d>(world), binned::<Shadow>(world),
            binned::<Opaque3dPrepass>(world), binned::<AlphaMask3dPrepass>(world),
            binned::<Opaque3dDeferred>(world), binned::<AlphaMask3dDeferred>(world)];
        let cache = world.resource::<PipelineCache>();
        if pipelines.iter().all(|pass|
            !pass.is_empty() && pass.iter().all(|id| cache.get_render_pipeline(*id).is_some())) {
            assert!(pipelines[2].len() >= 2 && pipelines[3].len() >= 2, "两个视图均须进入排序通道");
            for (name, ids) in ["不透明", "遮罩", "透明", "透射", "阴影", "前置不透明",
                "前置遮罩", "延迟不透明", "延迟遮罩"].into_iter().zip(&pipelines) {
                let counts = ids.iter().map(|&id| fragment_textures(cache.get_render_pipeline_descriptor(id)))
                    .collect::<std::collections::BTreeSet<_>>();
                println!("{name} 原生片元纹理数 {counts:?}");
            }
            return pipelines.into_iter().flatten().collect();
        }
        assert!(Instant::now() < deadline, "原生对照管线未完成：{pipelines:?}");
        thread::sleep(Duration::from_millis(5));
    }
}

pub(crate) fn matrix_limits() -> WgpuLimits {
    let mut limits = WgpuLimits::default();
    limits.max_storage_buffers_per_shader_stage = 0;
    limits.max_storage_textures_per_shader_stage = 0;
    // 固定 16 个片元纹理槽时，未改动的 Bevy 混合视图已经报 17>16。
    // 这里让设备保留适配器实际的片元纹理预算，只验证无 storage/compute 组合。
    limits.max_sampled_textures_per_shader_stage = WgpuLimits::unlimited().max_sampled_textures_per_shader_stage;
    // Bevy 检查实际设备的 compute 工作组大小才退出 GPU 预处理。保留 Vulkan 设备，
    // 同时模拟下行设备没有 storage/compute 的合同，交给原生 CPU 预处理。
    limits.max_compute_workgroup_storage_size = 0;
    limits.max_compute_invocations_per_workgroup = 0;
    limits.max_compute_workgroup_size_x = 0;
    limits.max_compute_workgroup_size_y = 0;
    limits.max_compute_workgroup_size_z = 0;
    limits.max_compute_workgroups_per_dimension = 0;
    limits
}

#[test]
#[ignore = "真实 GPU 离屏实验，验证原生着色器各通道接受矩阵纹理布局"]
fn matrix_texture_compiles_with_native_material_shadow_motion_and_morph_passes() {
    let mut app = start_app(Some(matrix_limits()));
    setup_fixture(app.world_mut(), 299);
    let library = app.world().resource::<AssetServer>().load::<Shader>(LIBRARY);
    let ids = wait_for_native_passes(&mut app);
    let render_world = app.sub_app(RenderApp).world();
    let limits = render_world.resource::<RenderDevice>().limits();
    assert!(skins_use_uniform_buffers(&limits), "必须从实际无 storage 设备的原生通道取描述符");
    assert!(matches!(render_world.resource::<RenderMeshInstances>(), RenderMeshInstances::CpuBuilding(_)));
    assert!(matches!(render_world.resource::<GpuPreprocessingSupport>().max_supported_mode, GpuPreprocessingMode::None));
    let adapter = render_world.resource::<RenderAdapter>();
    assert_eq!(limits.max_sampled_textures_per_shader_stage, adapter.limits().max_sampled_textures_per_shader_stage);
    let format = adapter.get_texture_format_features(TextureFormat::Rgba32Float);
    assert!(format.allowed_usages.contains(TextureUsages::COPY_DST | TextureUsages::TEXTURE_BINDING));
    println!("设备 storage bindings={}，compute 工作组 X={}，片元纹理上限={}，矩阵纹理最大边长={}，原生描述符数={}",
        limits.max_storage_buffers_per_shader_stage, limits.max_compute_workgroup_size_x,
        limits.max_sampled_textures_per_shader_stage, limits.max_texture_dimension_2d, ids.len());
    let shader = texture_library(app.world().resource::<Assets<Shader>>().get(&library).unwrap());
    let mut cache = app.sub_app_mut(RenderApp).world_mut().resource_mut::<PipelineCache>();
    for pipeline in cache.pipelines() {
        if let PipelineDescriptor::RenderPipelineDescriptor(descriptor) = &pipeline.descriptor
            && fragment_textures(descriptor) > 16 {
            println!("原生组合超过 16 个片元纹理槽：{:?}，片元纹理 {}，view layout {:?}",
                descriptor.label, fragment_textures(descriptor), descriptor.layout[0].label);
        }
    }
    let mut has_morph_and_previous_skin = false;
    let probes = ids.into_iter().map(|id| {
        let mut descriptor = cache.get_render_pipeline_descriptor(id).clone();
        let native_fragment_textures = fragment_textures(&descriptor);
        let entries = &mut descriptor.layout[2].entries;
        assert!(entries.iter().any(|entry| entry.binding == 1));
        assert!(entries.iter().any(|entry| entry.binding == 3), "探针必须保留实际形态位移绑定");
        has_morph_and_previous_skin |= entries.iter().any(|entry| entry.binding == 6);
        for entry in entries.iter_mut().filter(|entry| matches!(entry.binding, 1 | 6)) {
            assert!(matches!(entry.ty, BindingType::Buffer { has_dynamic_offset: true, .. }));
            entry.ty = matrix_binding();
        }
        assert_eq!(fragment_textures(&descriptor), native_fragment_textures,
            "矩阵纹理应只消耗顶点槽，不能增加材料的片元纹理数量");
        descriptor.vertex.shader_defs.push(ShaderDefVal::Bool(DEFINE.into(), true));
        if let Some(fragment) = descriptor.fragment.as_mut() {
            fragment.shader_defs.push(ShaderDefVal::Bool(DEFINE.into(), true));
        }
        (descriptor.label.clone(), cache.queue_render_pipeline(descriptor))
    }).collect::<Vec<_>>();
    assert!(has_morph_and_previous_skin, "必须包含形态与前一帧蒙皮的动态向量变体");
    cache.set_shader(library.id(), shader);
    for (label, id) in probes {
        cache.block_on_render_pipeline(id);
        assert!(cache.get_render_pipeline(id).is_some(), "矩阵纹理管线 {label:?}：{:?}", cache.get_render_pipeline_state(id));
    }
}

pub(crate) fn red_centroids(app: &mut App, targets: &[(&'static str, Handle<Image>)]) -> Vec<Vec2> {
    read_target_pixels(app, targets).into_iter().zip(targets).map(|(pixels, &(name, _))|
        color_centroid(&pixels, 2).unwrap_or_else(|| panic!("{name}未从实际渲染目标读回红色网格"))
    ).collect()
}

pub(super) fn read_target_pixels(app: &mut App, targets: &[(&'static str, Handle<Image>)]) -> Vec<Vec<u8>> {
    let (send, receive) = mpsc::channel();
    for (index, (_, target)) in targets.iter().enumerate() {
        let send = send.clone();
        app.world_mut().spawn(Readback::texture(target.clone())).observe(
            move |event: On<ReadbackComplete>, mut commands: Commands| {
                let _ = send.send((index, event.data.clone()));
                commands.entity(event.entity).try_despawn();
            });
    }
    let mut result = vec![None; targets.len()];
    let deadline = Instant::now() + Duration::from_secs(7);
    while result.iter().any(Option::is_none) {
        app.update();
        while let Ok((index, data)) = receive.try_recv() {
            result[index] = Some(data);
        }
        assert!(Instant::now() < deadline, "离屏材质通道像素回读超时");
        thread::sleep(Duration::from_millis(5));
    }
    result.into_iter().map(Option::unwrap).collect()
}

pub(crate) fn color_centroid(pixels: &[u8], channel: usize) -> Option<Vec2> {
    let mut sum = Vec2::ZERO;
    let mut count = 0;
    let others = [(channel + 1) % 3, (channel + 2) % 3];
    for (pixel_index, bgra) in pixels.chunks_exact(4).enumerate() {
        if bgra[channel] > 90 && bgra[channel] > 2 * bgra[others[0]].max(bgra[others[1]]).min(127) {
            let (x, y) = (pixel_index as u32 % SIZE, pixel_index as u32 / SIZE);
            sum += Vec2::new(x as f32, y as f32);
            count += 1;
        }
    }
    (count >= 12).then(|| sum / count as f32)
}

#[test]
#[ignore = "真实 GPU 离屏回归，验证作者宽关节属性通过 Bevy storage 路径实际变形"]
fn native_pbr_uses_runtime_joint_index_above_glb_u16_range() {
    let mut app = start_app(None);
    let fixture = setup_fixture(app.world_mut(), 70_000);
    let ids = wait_for_native_passes(&mut app);
    let render = app.sub_app(RenderApp).world();
    assert!(!skins_use_uniform_buffers(&render.resource::<RenderDevice>().limits()));
    let cache = render.resource::<PipelineCache>();
    for id in ids {
        let descriptor = cache.get_render_pipeline_descriptor(id);
        assert!(descriptor.vertex.buffers.iter().flat_map(|buffer| &buffer.attributes)
            .any(|attribute| attribute.format == VertexFormat::Uint32x4), "{:?}", descriptor.label);
    }
    assert_wide_joint_pixels(&mut app, &fixture);
}

#[test]
#[ignore = "只用本地 bevy_pbr 纹理补丁运行，真实原生材质和高位关节 GPU 像素"]
fn patched_native_pbr_texture_draws_wide_skin_and_morph() {
    let mut app = start_app(Some(matrix_limits()));
    let fixture = setup_fixture(app.world_mut(), 70_000);
    let ids = wait_for_native_passes(&mut app);
    let world = app.sub_app(RenderApp).world();
    let limits = world.resource::<RenderDevice>().limits();
    assert_eq!(limits.max_storage_buffers_per_shader_stage, 0);
    assert_eq!(limits.max_storage_textures_per_shader_stage, 0);
    assert_eq!(limits.max_compute_workgroup_size_x, 0);
    assert!(matches!(world.resource::<RenderMeshInstances>(), RenderMeshInstances::CpuBuilding(_)));
    println!("原生 PBR 纹理：storage buffers/textures=0/0，compute X=0，纹理 2D 尺寸 {}，数组层 {}",
        limits.max_texture_dimension_2d, limits.max_texture_array_layers);

    let cache = world.resource::<PipelineCache>();
    let mut previous_with_morph = false;
    for id in ids {
        let descriptor = cache.get_render_pipeline_descriptor(id);
        assert!(descriptor.vertex.buffers.iter().flat_map(|buffer| &buffer.attributes)
            .any(|attribute| attribute.format == VertexFormat::Uint32x4), "{:?}", descriptor.label);
        let bindings = &descriptor.layout[2].entries;
        let matrix_binding = |binding| bindings.iter().find(|entry| entry.binding == binding);
        let current = matrix_binding(1).expect("原生蒙皮管线缺当前矩阵绑定");
        let expected = BindingType::Texture { sample_type: TextureSampleType::Float { filterable: false },
            view_dimension: TextureViewDimension::D2Array, multisampled: false };
        assert_eq!(current.ty, expected, "必须使用本地 PBR 补丁：{:?}", descriptor.label);
        assert_eq!(current.visibility, ShaderStages::VERTEX);
        if let Some(previous) = matrix_binding(6) {
            assert_eq!(previous.ty, expected, "{:?}", descriptor.label);
            assert_eq!(previous.visibility, ShaderStages::VERTEX);
            previous_with_morph |= matrix_binding(7).is_some();
        }
    }
    assert!(previous_with_morph, "原生管线须同时绑定前一帧蒙皮纹理和 morph 权重");
    native_skin_pass_pixels::wait_for_live_textures(&mut app, &fixture.drawables);
    assert_wide_joint_pixels(&mut app, &fixture);
}

fn assert_wide_joint_pixels(app: &mut App, fixture: &Fixture) {
    assert!(fixture.drawables.iter().all(|&entity| app.world().get::<ViewVisibility>(entity).unwrap().get()),
        "保守的可见性政策应让静置包围盒在视锥外的实际变形继续绘制");
    let before = red_centroids(app, &fixture.targets);
    app.world_mut().get_mut::<Transform>(fixture.driving_joint).unwrap().translation.x = 0.75;
    app.world_mut().get_mut::<MorphWeights>(fixture.morph).unwrap().weights_mut()[0] = 0.9;
    app.update();
    let after = red_centroids(app, &fixture.targets);
    for ((name, _), (before, after)) in fixture.targets.iter().zip(before.into_iter().zip(after)) {
        assert!(before.x < 30.0 && after.x > 34.0 && before.y - after.y > 2.0,
            "{name}的像素没有同时跟随关节槽 70000 和形态权重：{before:?} → {after:?}");
        println!("{name} 实际像素中心 {before:?} → {after:?}");
    }
}
