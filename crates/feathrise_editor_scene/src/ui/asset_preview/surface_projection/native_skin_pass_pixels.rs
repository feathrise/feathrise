//! 读取原生前置和方向光附件，覆盖实际深度、法线、阴影和连续帧的运动矢量。

#[path = "native_wide_skin_bounds_probe.rs"]
mod wide_skin_bounds;
#[path = "pipelined_skin_texture_probe.rs"]
mod pipelined_skin_texture;

use super::{SIZE, Fixture, camera, color_centroid, matrix_limits, read_target_pixels, red_centroids, setup_fixture, start_app, wait_for_native_passes};
use bevy::{
    camera::{NormalizedRenderTarget, visibility::{NoFrustumCulling, RenderLayers}},
    core_pipeline::prepass::ViewPrepassTextures,
    light::{CascadeShadowConfigBuilder, DirectionalLightShadowMap, PointLightShadowMap},
    mesh::{VertexAttributeValues, VertexFormat, morph::MeshMorphWeights, skinning::{SkinnedMesh, SkinnedMeshInverseBindposes}},
    pbr::{SkinUniforms, ViewShadowBindings, prepare_skins},
    prelude::*,
    render::{
        Render, RenderApp, RenderSystems, camera::ExtractedCamera,
        render_resource::{
            BindGroupEntries, BindGroupLayout, BindGroupLayoutEntry, BindingType, BufferDescriptor, BufferUsages,
            ColorTargetState, ColorWrites, CommandEncoderDescriptor, Extent3d, LoadOp, MapMode,
            Operations, PipelineLayoutDescriptor, PollType, RawFragmentState, RawRenderPipelineDescriptor,
            RawVertexState, RenderPassColorAttachment, RenderPassDescriptor, RenderPipeline, ShaderModuleDescriptor,
            ShaderSource, ShaderStages, StoreOp, TexelCopyBufferInfo, TexelCopyBufferLayout,
            Texture, TextureDescriptor, TextureDimension, TextureFormat, TextureSampleType, TextureUsages,
            TextureViewDescriptor, TextureViewDimension,
        },
        renderer::{RenderDevice, RenderQueue},
        sync_world::MainEntity,
    },
};
use std::{sync::mpsc, time::{Duration, Instant}};

pub(in super::super) const SHADOW_SIDE: u32 = 128;
const LABEL: &str = "真实 PBR 前置和阴影像素回读";
const PIXEL_FORMAT: TextureFormat = TextureFormat::Rgba8Unorm;
const SHADER: &str = r#"
@group(0) @binding(0) var motion: texture_2d<f32>;
@group(0) @binding(1) var depth: texture_depth_2d;
@group(0) @binding(2) var normals: texture_2d<f32>;
@group(0) @binding(3) var shadow: texture_depth_2d;

@vertex
fn sample_vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let vertices = array(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
    return vec4(vertices[index], 0.0, 1.0);
}

@fragment
fn sample_fragment(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let xy = vec2<i32>(position.xy);
    let casts_shadow = select(0.0, 1.0, textureLoad(shadow, xy, 0) > 0.0);
    if any(vec2<u32>(xy) >= textureDimensions(motion)) {
        return vec4(0.5, 0.5, 0.0, casts_shadow);
    }
    let direction = textureLoad(motion, xy, 0).xy * 0.5 + 0.5;
    let scene_depth = select(0.0, 0.5, textureLoad(depth, xy, 0) > 0.0);
    let scene_normal = select(0.0, 0.25, textureLoad(normals, xy, 0).z > 0.75);
    return vec4(direction, scene_depth + scene_normal, casts_shadow);
}
"#;

pub(in super::super) fn probe_pipeline(device: &RenderDevice) -> RenderPipeline {
    let layout = device.create_bind_group_layout(LABEL, &[
        TextureSampleType::Float { filterable: false }, TextureSampleType::Depth,
        TextureSampleType::Float { filterable: false }, TextureSampleType::Depth,
    ].into_iter().enumerate().map(|(binding, sample_type)| BindGroupLayoutEntry {
        binding: binding as u32,
        visibility: ShaderStages::FRAGMENT,
        ty: BindingType::Texture { sample_type, view_dimension: TextureViewDimension::D2, multisampled: false },
        count: None,
    }).collect::<Vec<_>>());
    let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
        label: Some(LABEL), bind_group_layouts: &[Some(&layout)], immediate_size: 0,
    });
    let shader = device.create_and_validate_shader_module(ShaderModuleDescriptor {
        label: Some(LABEL), source: ShaderSource::Wgsl(SHADER.into()),
    });
    device.create_render_pipeline(&RawRenderPipelineDescriptor {
        label: Some(LABEL), layout: Some(&layout),
        vertex: RawVertexState { module: &shader, entry_point: Some("sample_vertex"),
            compilation_options: default(), buffers: &[] },
        fragment: Some(RawFragmentState { module: &shader, entry_point: Some("sample_fragment"),
            compilation_options: default(), targets: &[Some(ColorTargetState {
                format: PIXEL_FORMAT, blend: None, write_mask: ColorWrites::ALL,
            })] }),
        primitive: default(), depth_stencil: None, multisample: default(), multiview_mask: None, cache: None,
    })
}

#[derive(Debug)]
pub(in super::super) struct PassPixels {
    pub(in super::super) depth_center: Vec2,
    pub(in super::super) shadow_center: Vec2,
    motion: Vec2,
}

pub(in super::super) fn read_attachments(app: &mut App, target: &Handle<Image>, probe: &RenderPipeline) -> PassPixels {
    let world = app.sub_app_mut(RenderApp).world_mut();
    let mut views = world.query::<(&ExtractedCamera, &ViewPrepassTextures, &ViewShadowBindings)>();
    let (_, prepass, shadows) = views.iter(world).find(|(camera, _, _)| {
        matches!(&camera.target, Some(NormalizedRenderTarget::Image(image)) if image.handle == *target)
    }).expect("绘制帧的目标相机未带原生附件");
    let device = world.resource::<RenderDevice>();
    let queue = world.resource::<RenderQueue>();
    let texture = &shadows.directional_light_depth_texture;
    assert_eq!((texture.width(), texture.height()), (SHADOW_SIDE, SHADOW_SIDE));
    let shadow = texture.create_view(&TextureViewDescriptor {
        dimension: Some(TextureViewDimension::D2), array_layer_count: Some(1), ..default()
    });
    let layout = BindGroupLayout::from(probe.get_bind_group_layout(0));
    let bindings = device.create_bind_group(LABEL, &layout, &BindGroupEntries::sequential((
        prepass.motion_vectors_view().unwrap(), prepass.depth_only_view().unwrap(), prepass.normal_view().unwrap(), &shadow,
    )));
    let size = Extent3d { width: SHADOW_SIDE, height: SHADOW_SIDE, depth_or_array_layers: 1 };
    let output = device.create_texture(&TextureDescriptor {
        label: Some(LABEL), size, mip_level_count: 1, sample_count: 1, dimension: TextureDimension::D2,
        format: PIXEL_FORMAT, usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC, view_formats: &[],
    });
    let out_view = output.create_view(&default());
    let bytes_per_row = size.width * 4;
    let readback = device.create_buffer(&BufferDescriptor {
        label: Some(LABEL), size: u64::from(bytes_per_row) * u64::from(size.height),
        usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST, mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor::default());
    {
        let attachments = [Some(RenderPassColorAttachment {
            view: &out_view, depth_slice: None, resolve_target: None,
            ops: Operations { load: LoadOp::Clear(default()), store: StoreOp::Store },
        })];
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor { color_attachments: &attachments, ..default() });
        pass.set_pipeline(probe);
        pass.set_bind_group(0, &*bindings, &[]);
        pass.draw(0..3, 0..1);
    }
    encoder.copy_texture_to_buffer(output.as_image_copy(), TexelCopyBufferInfo {
        buffer: &readback, layout: TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(bytes_per_row), rows_per_image: None },
    }, size);
    let submission = queue.submit([encoder.finish()]);
    let (send, receive) = mpsc::sync_channel(1);
    let slice = readback.slice(..);
    slice.map_async(MapMode::Read, move |result| { let _ = send.send(result); });
    device.poll(PollType::Wait { submission_index: Some(submission), timeout: Some(Duration::from_secs(10)) }).unwrap();
    receive.recv_timeout(Duration::from_secs(2)).unwrap().unwrap();
    let mut depth = (0_u32, Vec2::ZERO);
    let mut shadow = (0_u32, Vec2::ZERO);
    let mut motion = Vec2::ZERO;
    {
        let bytes = slice.get_mapped_range().unwrap();
        for (index, rgba) in bytes.chunks_exact(4).enumerate() {
            let x = index as u32 % SHADOW_SIDE;
            let y = index as u32 / SHADOW_SIDE;
            let coordinates = Vec2::new(x as f32, y as f32);
            if rgba[3] != 0 {
                shadow.0 += 1;
                shadow.1 += coordinates;
            }
            if x < SIZE && y < SIZE && rgba[2] >= 127 {
                assert!(rgba[2] >= 189, "前置深度像素缺少法线 ({x},{y})");
                depth.0 += 1;
                depth.1 += coordinates;
                motion += Vec2::new(f32::from(rgba[0]), f32::from(rgba[1])) / 127.5 - Vec2::ONE;
            }
        }
    }
    readback.unmap();
    assert!(depth.0 >= 12, "没有实际前置深度和法线像素");
    assert!(shadow.0 >= 8, "没有实际方向光阴影深度像素");
    PassPixels { depth_center: depth.1 / depth.0 as f32, shadow_center: shadow.1 / shadow.0 as f32,
        motion: motion / depth.0 as f32 }
}

// 公开锁当前仍选用上游 PBR。编译时可见本地补丁的原生方法时，Rust 优先使用它。
#[allow(dead_code)]
struct PublicSkinProbeFrame<'a> { texture: &'a Texture, epoch: u64, uploaded_bytes: usize, resident_joints: usize }

#[allow(dead_code)]
struct PublicSkinProbePose<'a> {
    first_joint: u32,
    joint_count: usize,
    source_epoch: u64,
    current: PublicSkinProbeFrame<'a>,
    previous: Option<PublicSkinProbeFrame<'a>>,
}

#[allow(dead_code)]
trait PublicSkinProbeCompatibility {
    fn skin_texture_pose(&self, _: MainEntity) -> Option<PublicSkinProbePose<'_>> {
        // 返回 None 会把缺少补丁误报成 GPU 迟迟未交帧。真实补丁的固有方法仍可正常等待。
        panic!("本次构建未接入本机 bevy_pbr 蒙皮纹理补丁，请通过专项验收入口使用对应依赖")
    }
}

impl PublicSkinProbeCompatibility for SkinUniforms {}

pub(super) fn wait_for_live_textures(app: &mut App, actors: &[Entity]) {
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        let skins = app.sub_app(RenderApp).world().resource::<SkinUniforms>();
        if actors.iter().all(|&entity| skins.skin_texture_pose(entity.into()).is_some_and(|pose| pose.previous.is_some())) {
            return;
        }
        assert!(Instant::now() < deadline, "真实本地矩阵纹理仍未提交当前和上一帧");
        app.update();
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[derive(Default, Resource)]
struct PrepareSample {
    start: Option<Instant>,
    last: Duration,
}

fn begin_prepare_sample(mut sample: ResMut<PrepareSample>) {
    sample.start = Some(Instant::now());
}

fn end_prepare_sample(mut sample: ResMut<PrepareSample>) {
    sample.last = sample.start.take().expect("prepare_skins 测量起点缺失").elapsed();
}

fn measure_matrix_upload(app: &mut App, entity: Entity, control: Entity) {
    app.sub_app_mut(RenderApp).init_resource::<PrepareSample>().add_systems(Render,
        (begin_prepare_sample.before(prepare_skins), end_prepare_sample.after(prepare_skins))
            .in_set(RenderSystems::PrepareResources));
    let mut full_update = Vec::with_capacity(20);
    let mut prepare = Vec::with_capacity(20);
    for _ in 0..20 {
        let start = Instant::now();
        app.update();
        full_update.push(start.elapsed());
        prepare.push(app.sub_app(RenderApp).world().resource::<PrepareSample>().last);
    }
    full_update.sort_unstable();
    prepare.sort_unstable();
    let render = app.sub_app(RenderApp).world();
    let skins = render.resource::<SkinUniforms>();
    let pose = skins.skin_texture_pose(entity.into()).expect("独立测试须启用本地 PBR 纹理补丁");
    let control_pose = skins.skin_texture_pose(control.into()).expect("同网格第二实例未进入原生皮肤纹理");
    assert_ne!(pose.first_joint, control_pose.first_joint);
    assert_eq!(pose.joint_count, 70_001);
    let latest = pose.current;
    let previous = pose.previous.expect("连续绘图后的上一帧纹理缺失");
    assert_eq!(previous.epoch + 1, latest.epoch);
    assert_ne!(previous.texture.id(), latest.texture.id());
    let texture_info = [latest.texture, previous.texture].map(|texture| {
        let size = texture.size();
        let bytes = u64::from(size.width) * u64::from(size.height) * u64::from(size.depth_or_array_layers) * 16;
        (texture.id(), size, bytes)
    });
    assert!(texture_info.iter().all(|(_, extent, _)| extent.depth_or_array_layers > 1), "夹具须跨真实纹理层");
    let staging_bytes = latest.resident_joints * size_of::<Mat4>();
    assert_eq!(latest.uploaded_bytes, 0, "两份物理纹理追平后，稳定姿态不应再次上传");
    assert_eq!(previous.uploaded_bytes, 0);
    println!("皮肤代次 {}，当前和上一帧的纹理 ID/范围/逻辑字节 {texture_info:?}，staging {staging_bytes} 字节，稳定帧实际上传 {} 字节；20 帧中位/P95，prepare_skins 调度窗 {:?}/{:?}，完整 app.update {:?}/{:?}",
        pose.source_epoch, latest.uploaded_bytes, prepare[10], prepare[18], full_update[10], full_update[18]);
}

#[test]
#[ignore = "只用本地 bevy_pbr 纹理补丁运行，真实前置深度/法线、阴影、上帧姿态和运动矢量"]
fn patched_native_skin_textures_drive_depth_shadow_and_motion() {
    let mut app = start_app(Some(matrix_limits()));
    let fixture = setup_fixture(app.world_mut(), 70_000);
    let scene = app.world_mut();
    let separate_joint = scene.spawn(Transform::from_xyz(-0.55, 0., 0.)).id();
    let separate_drawable = fixture.drawables[2];
    scene.get_mut::<SkinnedMesh>(separate_drawable).unwrap().joints[70_000] = separate_joint;
    scene.insert_resource(DirectionalLightShadowMap { size: SHADOW_SIDE as usize });
    let mut light = scene.query_filtered::<Entity, With<DirectionalLight>>();
    let light = light.single(scene).unwrap();
    scene.entity_mut(light).insert((RenderLayers::layer(0), CascadeShadowConfigBuilder {
        num_cascades: 1, maximum_distance: 8., ..default()
    }.build()));
    wait_for_native_passes(&mut app);
    wait_for_live_textures(&mut app, &fixture.drawables);
    let separate_before = red_centroids(&mut app, &fixture.targets[2..3])[0];
    app.update();
    let probe = probe_pipeline(app.sub_app(RenderApp).world().resource::<RenderDevice>());
    let target = &fixture.targets[0].1;
    let still = read_attachments(&mut app, target, &probe);
    app.world_mut().get_mut::<Transform>(fixture.driving_joint).unwrap().translation.x = 0.75;
    app.world_mut().get_mut::<MorphWeights>(fixture.morph).unwrap().weights_mut()[0] = 0.9;
    app.update();
    let moving = read_attachments(&mut app, target, &probe);
    let skins = app.sub_app(RenderApp).world().resource::<SkinUniforms>();
    let uploaded = skins.skin_texture_pose(fixture.drawables[0].into()).unwrap().current.uploaded_bytes;
    assert!((1..=6 * 4096).contains(&uploaded), "驱动高位关节应只上传少量真实脏页：{uploaded}");
    println!("高位关节移动帧实际上传 {uploaded} 字节");
    app.update();
    let settled = read_attachments(&mut app, target, &probe);
    assert!(still.motion.length() < 0.03 && settled.motion.length() < 0.03, "静止姿态出现速度：{still:?} / {settled:?}");
    let displacement = (moving.depth_center - still.depth_center) / SIZE as f32;
    assert!(displacement.x > 0.25 && displacement.y < -0.05, "深度姿态不匹配：{still:?} → {moving:?}");
    assert!((moving.motion - displacement).length() < 0.05, "运动矢量未读取上一帧实际姿态：{moving:?}，期望 {displacement:?}");
    assert!(moving.shadow_center.distance(still.shadow_center) > 3., "阴影深度未跟随高位关节：{still:?} → {moving:?}");
    assert_eq!(moving.depth_center, settled.depth_center);
    assert_eq!(moving.shadow_center, settled.shadow_center);
    println!("原生附件像素 {still:?} → {moving:?} → {settled:?}");
    let separate_after = red_centroids(&mut app, &fixture.targets[2..3])[0];
    assert!((separate_before.x - separate_after.x).abs() < 1. && separate_before.y - separate_after.y > 2.,
        "同一网格另一实例应保留自己的关节并共享作者形态输入：{separate_before:?} → {separate_after:?}");
    measure_matrix_upload(&mut app, fixture.drawables[0], separate_drawable);
    assert_history_across_growth(&mut app, &fixture, &probe);
}

fn assert_history_across_growth(app: &mut App, fixture: &Fixture, probe: &RenderPipeline) {
    let layers = RenderLayers::layer(31);
    let _second_view = camera(app.world_mut(), layers.clone(), 15, 0., false);
    app.update();
    let target = &fixture.targets[0].1;
    let mut previous_pixels = read_attachments(app, target, probe);
    let source = fixture.drawables[0];
    let skins = app.sub_app(RenderApp).world().resource::<SkinUniforms>();
    let original = skins.skin_texture_pose(source.into()).unwrap();
    let extent = original.current.texture.size();
    let texture_capacity = (extent.width / 4) as usize * extent.height as usize * extent.depth_or_array_layers as usize;
    let needed = texture_capacity - original.current.resident_joints + 1;

    let world = app.world_mut();
    let mesh = world.get::<Mesh3d>(source).unwrap().clone();
    let material = world.get::<MeshMaterial3d<StandardMaterial>>(source).unwrap().clone();
    let mut skin = world.get::<SkinnedMesh>(source).unwrap().clone();
    let padding_joint = skin.joints[0];
    skin.joints.resize(needed.max(skin.joints.len()), padding_joint);
    let added = world.spawn((mesh, material, skin, layers,
        MeshMorphWeights::Reference(fixture.morph), NoFrustumCulling)).id();

    let deadline = Instant::now() + Duration::from_secs(12);
    let mut x = -0.75;
    loop {
        let skins = app.sub_app(RenderApp).world().resource::<SkinUniforms>();
        let prior = skins.skin_texture_pose(source.into()).unwrap().current;
        let previous_identity = (prior.texture.id(), prior.epoch);
        app.world_mut().get_mut::<Transform>(fixture.driving_joint).unwrap().translation.x = x;
        app.update();

        let skins = app.sub_app(RenderApp).world().resource::<SkinUniforms>();
        let live = skins.skin_texture_pose(source.into()).unwrap();
        let previous = live.previous.expect("纹理申请期间和接管后应保留原来源上一帧数据");
        assert_eq!((previous.texture.id(), previous.epoch), previous_identity);
        let added_pose = skins.skin_texture_pose(added.into());
        let expanded = added_pose.is_some();
        if let Some(fresh) = added_pose {
            assert_ne!(live.current.texture.size(), extent);
            assert!(fresh.previous.is_none(), "新来源不可错误采用上一帧其他槽位的矩阵");
        }

        let moved = read_attachments(app, target, probe);
        let displacement = (moved.depth_center - previous_pixels.depth_center) / SIZE as f32;
        assert!(displacement.x.abs() > 0.25 && (moved.motion - displacement).length() < 0.05,
            "申请或接管期间丢失真实运动矢量：{previous_pixels:?} → {moved:?}，预期 {displacement:?}");
        if expanded {
            println!("异步纹理增长时保留真实上一帧 {previous_identity:?}，原生附件像素 {previous_pixels:?} → {moved:?}");
            break;
        }
        assert!(Instant::now() < deadline, "异步纹理扩容未发布新来源");
        x = -x;
        previous_pixels = moved;
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn read_instance_markers(app: &mut App, target: &[(&'static str, Handle<Image>)]) -> [Vec2; 2] {
    let pixels = read_target_pixels(app, target).pop().unwrap();
    [2, 1].map(|channel| color_centroid(&pixels, channel).expect("应在同一实际视图看到红色蒙皮和绿色刚性附件"))
}

#[test]
#[ignore = "只用本地 bevy_pbr 纹理补丁运行，实际单数组容量用尽时现有实例继续同帧运动并恢复"]
fn patched_native_skin_keeps_resident_instances_live_when_texture_capacity_is_exhausted() {
    let mut limits = matrix_limits();
    // 保留原生默认色彩纹理和立方阴影资源，同时选取可在离屏测试触发的实际数组容量。
    limits.max_texture_dimension_2d = 640;
    limits.max_texture_array_layers = 8;
    let mut app = start_app(Some(limits));
    let fixture = setup_fixture(app.world_mut(), 299);
    let world = app.world_mut();
    world.insert_resource(PointLightShadowMap { size: 128 });
    world.insert_resource(DirectionalLightShadowMap { size: 128 });
    let rigid = world.resource_mut::<Assets<Mesh>>().add(Rectangle::new(0.32, 0.32));
    let green = world.resource_mut::<Assets<StandardMaterial>>().add(StandardMaterial {
        base_color: Color::srgb(0., 1., 0.), unlit: true, ..default()
    });
    world.spawn((Mesh3d(rigid), MeshMaterial3d(green), Transform::from_xyz(0., -0.72, 0.05),
        ChildOf(fixture.driving_joint), RenderLayers::layer(0)));
    wait_for_native_passes(&mut app);
    wait_for_live_textures(&mut app, &fixture.drawables);
    let source = fixture.drawables[0];
    let target = &fixture.targets[..1];
    let before = read_instance_markers(&mut app, target);
    let render = app.sub_app(RenderApp).world();
    let limits = render.resource::<RenderDevice>().limits();
    assert_eq!((limits.max_texture_dimension_2d, limits.max_texture_array_layers), (640, 8));
    let capacity = (limits.max_texture_dimension_2d / 4) as usize
        * limits.max_texture_dimension_2d as usize * limits.max_texture_array_layers as usize;
    let old_epoch = render.resource::<SkinUniforms>().skin_texture_pose(source.into()).unwrap().current.epoch;

    let world = app.world_mut();
    let rest = world.spawn(Transform::from_xyz(0., 0., 0.15)).id();
    let original = world.get::<SkinnedMesh>(source).unwrap();
    let inverse_bindposes = original.inverse_bindposes.clone();
    let mesh = world.get::<Mesh3d>(source).unwrap().clone();
    let material = world.get::<MeshMaterial3d<StandardMaterial>>(source).unwrap().clone();
    let oversized = world.spawn((mesh, material, NoFrustumCulling, RenderLayers::layer(0),
        SkinnedMesh { inverse_bindposes, joints: vec![rest; capacity + 1] })).id();
    world.get_mut::<Transform>(fixture.driving_joint).unwrap().translation.x = 0.75;
    world.get_mut::<MorphWeights>(fixture.morph).unwrap().weights_mut()[0] = 0.9;
    let during = read_instance_markers(&mut app, target);
    let skins = app.sub_app(RenderApp).world().resource::<SkinUniforms>();
    assert!(skins.skin_index(oversized.into()).is_none(), "设备放不下一个完整范围时不能发布局部索引");
    assert!(skins.skin_texture_pose(oversized.into()).is_none(), "越过纹理容量的外部皮肤不能继承旧矩阵槽");
    let held = skins.skin_texture_pose(source.into()).expect("在位皮肤应继续提交完整姿态");
    assert!(held.current.epoch > old_epoch && held.previous.is_some());
    let red = during[0] - before[0];
    let green = during[1] - before[1];
    assert!(red.x > 20. && red.y < -5. && (red.x - green.x).abs() < 3. && green.y.abs() < 2.,
        "不足期间同一画面的关节、形态和刚性附件应同步：{before:?} → {during:?}");

    app.world_mut().despawn(oversized);
    app.world_mut().get_mut::<Transform>(fixture.driving_joint).unwrap().translation.x = -0.55;
    app.world_mut().get_mut::<MorphWeights>(fixture.morph).unwrap().weights_mut()[0] = 0.3;
    let after = read_instance_markers(&mut app, target);
    let skins = app.sub_app(RenderApp).world().resource::<SkinUniforms>();
    assert!(skins.skin_texture_pose(oversized.into()).is_none());
    assert!(skins.skin_texture_pose(source.into()).unwrap().current.epoch > old_epoch);
    let red = after[0] - during[0];
    let green = after[1] - during[1];
    assert!(red.x < -20. && red.y > 5. && (red.x - green.x).abs() < 3. && green.y.abs() < 2.,
        "移除超出单数组容量的皮肤后两种实际像素应继续同步：{during:?} → {after:?}");
    println!("实际单纹理容量 {capacity}，同一视图的蒙皮和附件中心 {before:?} → {during:?} → {after:?}");
}

#[test]
#[ignore = "需要本地 PBR 补丁和真实离屏设备，两个完整蒙皮总量超过一份纹理"]
fn patched_native_skin_uses_distinct_arenas_for_the_same_morphed_mesh() {
    let mut limits = matrix_limits();
    limits.max_texture_dimension_2d = 640;
    limits.max_texture_array_layers = 8;
    let mut app = start_app(Some(limits));
    let fixture = setup_fixture(app.world_mut(), 299);
    app.world_mut().insert_resource(PointLightShadowMap { size: 128 });
    app.world_mut().insert_resource(DirectionalLightShadowMap { size: 128 });
    wait_for_native_passes(&mut app);
    let limits = app.sub_app(RenderApp).world().resource::<RenderDevice>().limits();
    assert_eq!((limits.max_storage_buffers_per_shader_stage, limits.max_compute_workgroup_size_x), (0, 0));
    let capacity = (limits.max_texture_dimension_2d / 4) as usize
        * limits.max_texture_dimension_2d as usize * limits.max_texture_array_layers as usize;
    let count = capacity / 2 + 1;
    let high_joint = u32::try_from(count - 1).unwrap();

    let world = app.world_mut();
    let source_mesh = world.get::<Mesh3d>(fixture.drawables[0]).unwrap().0.clone();
    let mut mesh = world.resource::<Assets<Mesh>>().get(&source_mesh).unwrap().clone();
    let mut joints = Mesh::ATTRIBUTE_JOINT_INDEX;
    joints.format = VertexFormat::Uint32x4;
    mesh.insert_attribute(joints, VertexAttributeValues::Uint32x4(vec![[high_joint, 0, 0, 0]; mesh.count_vertices()]));
    let mesh = world.resource_mut::<Assets<Mesh>>().add(mesh);
    let inverse_bindposes = world.resource_mut::<Assets<SkinnedMeshInverseBindposes>>()
        .add(SkinnedMeshInverseBindposes::from(vec![Mat4::IDENTITY; count]));
    let base = world.spawn(Transform::IDENTITY).id();
    let mut actors = Vec::new();
    let mut targets = Vec::new();
    for (index, x) in [-0.75, 0.75].into_iter().enumerate() {
        let joint = world.spawn(Transform::from_xyz(x, 0., 0.)).id();
        let morph = world.spawn(MorphWeights::new(vec![0.15], Some(mesh.clone())).unwrap()).id();
        let mut joints = vec![base; count];
        joints[count - 1] = joint;
        let layer = RenderLayers::layer(30 + index);
        let material = world.get::<MeshMaterial3d<StandardMaterial>>(fixture.drawables[2 + index]).unwrap().clone();
        let instance = world.spawn((Mesh3d(mesh.clone()), material, SkinnedMesh { joints, inverse_bindposes: inverse_bindposes.clone() },
            MeshMorphWeights::Reference(morph), NoFrustumCulling, layer.clone())).id();
        targets.push((["透明蒙皮", "透射蒙皮"][index], camera(world, layer, 30 + index as isize, 0., false)));
        actors.push((instance, joint, morph));
    }
    wait_for_live_textures(&mut app, &[actors[0].0, actors[1].0]);
    let before = red_centroids(&mut app, &targets);
    let textures = app.sub_app(RenderApp).world().resource::<SkinUniforms>();
    let [left, right] = [actors[0].0, actors[1].0].map(|actor| textures.skin_texture_pose(actor.into()).unwrap());
    assert_eq!((left.joint_count, right.joint_count), (count, count));
    assert_ne!(left.current.texture.id(), right.current.texture.id());
    assert!(left.current.resident_joints <= capacity && right.current.resident_joints <= capacity && count * 2 > capacity);
    assert!((right.first_joint as usize + count) <= right.current.resident_joints);
    assert!(before[1].x - before[0].x > 20.);

    app.world_mut().get_mut::<Transform>(actors[0].1).unwrap().translation.x = 0.65;
    app.world_mut().get_mut::<MorphWeights>(actors[0].2).unwrap().weights_mut()[0] = 0.9;
    let moved = red_centroids(&mut app, &targets);
    assert!(moved[0].x - before[0].x > 20. && moved[0].y - before[0].y < -5., "第一个纹理区的实际关节和形态应同时变化：{before:?} → {moved:?}");
    assert_eq!(moved[1], before[1], "同一 Mesh 的第二个纹理区不能读取第一个实例的矩阵或形态");
    app.world_mut().despawn(actors[0].0);
    let unaffected = red_centroids(&mut app, &targets[1..]);
    assert_eq!(unaffected[0], before[1]);
    println!("两个 {count} 关节的同网格实例超过单数组 {capacity}，两个材质从 {before:?} 到 {moved:?}");
}
