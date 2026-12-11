//! 在真正的 Bevy Render 线程上截取同一次提交的相机、当前和上一帧关节矩阵。

#[allow(unused_imports)]
use super::PublicSkinProbeCompatibility as _;
use super::{matrix_limits, setup_fixture};
use super::super::{SIZE, build_probe_app, camera, color_centroid};
use bevy::{
    camera::visibility::{NoFrustumCulling, RenderLayers},
    light::{DirectionalLightShadowMap, PointLightShadowMap},
    mesh::{morph::MeshMorphWeights, skinning::SkinnedMesh},
    pbr::SkinUniforms,
    prelude::*,
    render::{
        Extract, ExtractSchedule, Render, RenderApp, RenderSystems,
        pipelined_rendering::RenderExtractApp,
        render_asset::RenderAssets,
        render_resource::{
            Buffer, BufferDescriptor, BufferUsages, CommandEncoder, CommandEncoderDescriptor,
            Extent3d, MapMode, Origin3d, PollType, TexelCopyBufferInfo, TexelCopyBufferLayout,
            TexelCopyTextureInfo, Texture, TextureId,
        },
        renderer::{RenderDevice, RenderQueue},
        sync_world::MainEntity,
        texture::GpuImage,
    },
};
use std::{sync::mpsc::{self, Receiver, SyncSender}, thread::{self, ThreadId}, time::{Duration, Instant}};

const IMAGE_SIDE: u32 = SIZE;
const IMAGE_BYTES: u64 = IMAGE_SIDE as u64 * IMAGE_SIDE as u64 * 4;
const MATRIX_BYTES: u64 = 64;

#[derive(Resource, Clone)]
struct CaptureRequest {
    serial: u64,
    target: AssetId<Image>,
    live_skin: MainEntity,
    other_skin: Option<MainEntity>,
}

#[derive(Resource)]
struct CaptureSender(SyncSender<CaptureReceipt>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TextureFrame {
    id: TextureId,
    epoch: u64,
}

struct CaptureReceipt {
    serial: u64,
    render_thread: ThreadId,
    current: TextureFrame,
    previous: TextureFrame,
    preceding: Option<TextureFrame>,
    texture: Extent3d,
    capacity: usize,
    current_x: f32,
    previous_x: f32,
    marker: Option<Vec2>,
    other_first_joint: Option<u32>,
    other_ready: bool,
}

fn extract_capture(request: Extract<Option<Res<CaptureRequest>>>, mut commands: Commands) {
    if let Some(request) = request.as_ref() {
        commands.insert_resource((**request).clone());
    }
}

fn copy_joint(encoder: &mut CommandEncoder, texture: &Texture, joint: u32, output: &Buffer, offset: u64) {
    let stride = texture.width() / 4;
    let row = joint / stride;
    encoder.copy_texture_to_buffer(TexelCopyTextureInfo {
        origin: Origin3d { x: (joint % stride) * 4, y: row % texture.height(), z: row / texture.height() },
        ..texture.as_image_copy()
    }, TexelCopyBufferInfo {
        buffer: output,
        layout: TexelCopyBufferLayout { offset, bytes_per_row: None, rows_per_image: None },
    }, Extent3d { width: 4, height: 1, depth_or_array_layers: 1 });
}

fn capture_rendered_frame(
    request: Option<Res<CaptureRequest>>,
    mut captured: Local<u64>,
    mut last_frame: Local<Option<TextureFrame>>,
    sender: Res<CaptureSender>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    skins: Res<SkinUniforms>,
    images: Res<RenderAssets<GpuImage>>,
) {
    device.poll(PollType::Poll).unwrap();
    let Some(request) = request else { return; };
    let Some(pose) = skins.skin_texture_pose(request.live_skin) else { return; };
    // GPU 回执允许跨多个抽取帧返回。每个实际渲染帧都记下纹理，避免把上一个回执当成上一帧。
    let current = TextureFrame { id: pose.current.texture.id(), epoch: pose.current.epoch };
    let preceding = last_frame.replace(current);
    if request.serial <= *captured { return; }
    let Some(target) = images.get(request.target) else { return; };
    let Some(previous) = pose.previous else { return; };
    let buffer = device.create_buffer(&BufferDescriptor {
        label: Some("多线程矩阵纹理帧证明"), size: IMAGE_BYTES + 2 * MATRIX_BYTES,
        usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ, mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor::default());
    encoder.copy_texture_to_buffer(target.texture.as_image_copy(), TexelCopyBufferInfo {
        buffer: &buffer,
        layout: TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(IMAGE_SIDE * 4), rows_per_image: None },
    }, Extent3d { width: IMAGE_SIDE, height: IMAGE_SIDE, depth_or_array_layers: 1 });
    let joint = pose.first_joint + 299;
    copy_joint(&mut encoder, pose.current.texture, joint, &buffer, IMAGE_BYTES);
    copy_joint(&mut encoder, previous.texture, joint, &buffer, IMAGE_BYTES + MATRIX_BYTES);
    queue.submit([encoder.finish()]);

    let serial = request.serial;
    let render_thread = thread::current().id();
    let previous = TextureFrame { id: previous.texture.id(), epoch: previous.epoch };
    let texture = pose.current.texture.size();
    let limits = device.limits();
    let capacity = (limits.max_texture_dimension_2d / 4) as usize * limits.max_texture_dimension_2d as usize
        * limits.max_texture_array_layers as usize;
    let other_first_joint = request.other_skin.and_then(|skin| skins.skin_index(skin));
    let other_ready = request.other_skin.is_some_and(|skin| skins.skin_texture_pose(skin).is_some());
    let callback_buffer = buffer.clone();
    let sender = sender.0.clone();
    buffer.slice(..).map_async(MapMode::Read, move |result| {
        result.expect("绑定到同一渲染帧的回读失败");
        let receipt = {
            let bytes = callback_buffer.slice(..).get_mapped_range().unwrap();
            let x = |offset: u64| {
                let translation_x = offset as usize + 12 * size_of::<f32>();
                f32::from_le_bytes(bytes[translation_x..translation_x + 4].try_into().unwrap())
            };
            CaptureReceipt { serial, render_thread, current, previous, preceding, texture, capacity, other_first_joint, other_ready,
                current_x: x(IMAGE_BYTES), previous_x: x(IMAGE_BYTES + MATRIX_BYTES),
                marker: color_centroid(&bytes[..IMAGE_BYTES as usize], 2),
            }
        };
        callback_buffer.unmap();
        let _ = sender.try_send(receipt);
    });
    *captured = serial;
}

fn capture(app: &mut App, receive: &Receiver<CaptureReceipt>) -> CaptureReceipt {
    let serial = {
        let mut request = app.world_mut().resource_mut::<CaptureRequest>();
        request.serial += 1;
        request.serial
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        app.update();
        if let Ok(receipt) = receive.try_recv() && receipt.serial == serial { return receipt; }
        assert!(Instant::now() < deadline, "Render 线程没有返回帧证明 {serial}");
        thread::sleep(Duration::from_millis(2));
    }
}

fn assert_preceding_frame(receipt: &CaptureReceipt) {
    assert_eq!(Some(receipt.previous), receipt.preceding, "上一帧必须指向前一提交的纹理和姿态代次");
    assert_eq!(receipt.previous.epoch + 1, receipt.current.epoch);
    assert_ne!(receipt.previous.id, receipt.current.id);
}

#[test]
#[ignore = "本地 bevy_pbr 纹理补丁，启用原生 PipelinedRenderingPlugin 读实际帧和皮肤历史"]
fn pipelined_native_skin_texture_frame_history_and_capacity() {
    let mut limits = matrix_limits();
    limits.max_texture_dimension_2d = 640;
    limits.max_texture_array_layers = 8;
    let mut app = build_probe_app(Some(limits), true);
    let fixture = setup_fixture(app.world_mut(), 299);
    let world = app.world_mut();
    world.insert_resource(PointLightShadowMap { size: 128 });
    world.insert_resource(DirectionalLightShadowMap { size: 128 });
    let layer = RenderLayers::layer(31);
    let _additional_view = camera(world, layer.clone(), 15, 0., false);
    let source = fixture.drawables[0];
    world.insert_resource(CaptureRequest { serial: 0, target: fixture.targets[0].1.id(),
        live_skin: source.into(), other_skin: None });

    let (send, receive) = mpsc::sync_channel(1);
    app.finish();
    app.sub_app_mut(RenderApp).insert_resource(CaptureSender(send))
        .add_systems(ExtractSchedule, extract_capture)
        .add_systems(Render, capture_rendered_frame.in_set(RenderSystems::Cleanup));
    app.cleanup();
    assert!(app.get_sub_app(RenderApp).is_none() && app.get_sub_app(RenderExtractApp).is_some());

    let deadline = Instant::now() + Duration::from_secs(10);
    let before = loop {
        let frame = capture(&mut app, &receive);
        if frame.marker.is_some() { break frame; }
        assert!(Instant::now() < deadline, "原生 GPU 管线尚未完成首张相机画面");
    };
    assert_ne!(before.render_thread, thread::current().id());
    assert!((before.current_x + 0.75).abs() < 0.01 && (before.previous_x + 0.75).abs() < 0.01);
    app.world_mut().get_mut::<Transform>(fixture.driving_joint).unwrap().translation.x = 0.75;
    let moved = capture(&mut app, &receive);
    assert_preceding_frame(&moved);
    assert!((moved.current_x - 0.75).abs() < 0.01 && (moved.previous_x + 0.75).abs() < 0.01,
        "同一移动帧的两组矩阵必须不同：{} / {}", moved.current_x, moved.previous_x);
    assert!(moved.marker.unwrap().x - before.marker.unwrap().x > 20.);

    let world = app.world_mut();
    let mesh = world.get::<Mesh3d>(source).unwrap().clone();
    let material = world.get::<MeshMaterial3d<StandardMaterial>>(source).unwrap().clone();
    let mut skin = world.get::<SkinnedMesh>(source).unwrap().clone();
    skin.joints.resize(4096, fixture.driving_joint);
    let added = world.spawn((mesh.clone(), material.clone(), skin.clone(), layer.clone(), NoFrustumCulling,
        MeshMorphWeights::Reference(fixture.morph))).id();
    world.resource_mut::<CaptureRequest>().other_skin = Some(added.into());
    let deadline = Instant::now() + Duration::from_secs(10);
    let growth = loop {
        let frame = capture(&mut app, &receive);
        assert!((frame.current_x - 0.75).abs() < 0.01 && frame.marker == moved.marker);
        if frame.other_ready { break frame; }
        assert!(Instant::now() < deadline, "异步申请没有在 Render 线程落位");
    };
    assert_ne!(growth.texture, before.texture);
    assert_preceding_frame(&growth);

    let world = app.world_mut();
    let physical_capacity = growth.capacity;
    let required_joints = physical_capacity + 1;
    skin.joints.resize(required_joints, fixture.driving_joint);
    let too_large = world.spawn((mesh, material, skin, layer, NoFrustumCulling,
        MeshMorphWeights::Reference(fixture.morph))).id();
    world.resource_mut::<CaptureRequest>().other_skin = Some(too_large.into());
    world.get_mut::<Transform>(fixture.driving_joint).unwrap().translation.x = -0.75;
    let during = capture(&mut app, &receive);
    assert!(required_joints > physical_capacity);
    assert!(during.other_first_joint.is_none(), "超限新实例不能发布无对应纹理的局部索引");
    assert!(!during.other_ready);
    assert_preceding_frame(&during);
    assert_eq!(during.texture, growth.texture);
    assert!((during.current_x + 0.75).abs() < 0.01 && (during.previous_x - 0.75).abs() < 0.01);
    assert_eq!(during.marker, before.marker);
    app.world_mut().despawn(too_large);
    let after = capture(&mut app, &receive);
    assert_eq!(after.marker, during.marker);
    assert_preceding_frame(&after);
    println!("Render 线程 {:?} 同帧读取高位关节 299 和实际像素，经历纹理增长及容量不足后旧实例保持同步", before.render_thread);
}
