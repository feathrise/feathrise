//! 在真实渲染线程验证多附件形态权重和相机画面同帧回读；尚未接入生产入口。

use super::{CopyableMorph, configure_rigid_morph_fixture, copyable_before_first_extract, member, offset};
use crate::ui::asset_preview::surface_projection::palette_texture_probe::{
    build_probe_app, color_centroid, matrix_limits, setup_fixture,
};
use bevy::{
    mesh::morph::{MeshMorphWeights, MorphWeights},
    pbr::{MorphIndices, MorphUniforms, extract_morphs, skins_use_uniform_buffers},
    prelude::*,
    render::{
        Extract, ExtractSchedule, Render, RenderApp, RenderSystems,
        pipelined_rendering::RenderExtractApp,
        render_asset::RenderAssets,
        render_resource::{BufferDescriptor, BufferUsages, CommandEncoderDescriptor, MapMode, PollType,
            TexelCopyBufferInfo, TexelCopyBufferLayout, TextureFormat, WgpuLimits},
        renderer::{RenderDevice, RenderQueue},
        texture::GpuImage,
    },
};
use std::{sync::{Arc, atomic::{AtomicBool, Ordering}, mpsc::{self, Receiver, SyncSender}},
    thread::{self, ThreadId}, time::{Duration, Instant}};

const SIDE: u32 = 64;
const IMAGE_BYTES: u64 = SIDE as u64 * SIDE as u64 * 4;

#[derive(Clone, Resource)]
struct Request {
    serial: u64,
    entities: [Entity; 2],
    images: [AssetId<Image>; 2],
    cancelled: Arc<AtomicBool>,
}

struct Frame {
    serial: u64,
    render_thread: ThreadId,
    uniform: bool,
    storage: u32,
    compute: u32,
    weights: [f32; 2],
    centers: [Option<Vec2>; 2],
}

enum Event { Submitted(u64), Ready(Frame) }

#[derive(Resource)]
struct Sender(SyncSender<Event>);

fn extract_request(request: Extract<Option<Res<Request>>>, mut commands: Commands) {
    if let Some(request) = request.as_ref() { commands.insert_resource((**request).clone()); }
}

fn capture_frame(request: Option<Res<Request>>, mut captured: Local<u64>, sender: Res<Sender>,
    device: Res<RenderDevice>, queue: Res<RenderQueue>, uniforms: Res<MorphUniforms>, indices: Res<MorphIndices>,
    images: Res<RenderAssets<GpuImage>>)
{
    device.poll(PollType::Poll).unwrap();
    let Some(request) = request else { return; };
    if request.serial <= *captured { return; }
    let Some(source) = uniforms.current_buffer.buffer() else { return; };
    let (Some(first), Some(second)) = (offset(&indices, &uniforms, request.entities[0]),
        offset(&indices, &uniforms, request.entities[1])) else { return; };
    let (Some(first_image), Some(second_image)) = (images.get(request.images[0]), images.get(request.images[1]))
        else { return; };
    let targets = [first_image, second_image];
    if targets.iter().any(|image| image.texture_descriptor.format != TextureFormat::Bgra8UnormSrgb
        || image.texture_descriptor.size.width != SIDE || image.texture_descriptor.size.height != SIDE) { return; }
    assert!(source.usage().contains(BufferUsages::COPY_SRC));
    assert_ne!(first, second, "两个附件的原生权重槽必须各自定位");
    let output = device.create_buffer(&BufferDescriptor { label: Some("多线程形态画面证明"),
        size: IMAGE_BYTES * 2 + 8, usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
        mapped_at_creation: false });
    let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor::default());
    for (index, image) in targets.into_iter().enumerate() {
        encoder.copy_texture_to_buffer(image.texture.as_image_copy(), TexelCopyBufferInfo {
            buffer: &output, layout: TexelCopyBufferLayout { offset: IMAGE_BYTES * index as u64,
                bytes_per_row: Some(SIDE * 4), rows_per_image: Some(SIDE) },
        }, image.texture_descriptor.size);
    }
    for (index, source_offset) in [first, second].into_iter().enumerate() {
        encoder.copy_buffer_to_buffer(source, source_offset, &output, IMAGE_BYTES * 2 + index as u64 * 4, 4);
    }
    // 原生画面提交后，同一次拷贝提交冻结这两个视图与它们实际使用的权重槽。
    queue.submit([encoder.finish()]);
    let serial = request.serial;
    let render_thread = thread::current().id();
    let limits = device.limits();
    let (uniform, storage, compute) = (skins_use_uniform_buffers(&limits), limits.max_storage_buffers_per_shader_stage,
        limits.max_compute_workgroup_size_x);
    let _ = sender.0.try_send(Event::Submitted(serial));
    let callback_buffer = output.clone();
    let sender = sender.0.clone();
    output.slice(..).map_async(MapMode::Read, move |result| {
        result.expect("多线程形态回读失败");
        let frame = {
            let bytes = callback_buffer.slice(..).get_mapped_range().unwrap();
            let weights = [0, 1].map(|index| {
                let start = IMAGE_BYTES as usize * 2 + index * 4;
                f32::from_le_bytes(bytes[start..start + 4].try_into().unwrap())
            });
            let centers = [0, 1].map(|index| {
                let start = IMAGE_BYTES as usize * index;
                color_centroid(&bytes[start..start + IMAGE_BYTES as usize], 2)
            });
            Frame { serial, render_thread, uniform, storage, compute, weights, centers }
        };
        callback_buffer.unmap();
        let _ = sender.try_send(Event::Ready(frame));
    });
    *captured = serial;
}

fn issue(app: &mut App) -> u64 {
    let mut request = app.world_mut().resource_mut::<Request>();
    request.serial += 1;
    request.serial
}

fn next(app: &mut App, events: &Receiver<Event>, deadline: Instant) -> Event {
    loop {
        if let Ok(event) = events.try_recv() { return event; }
        assert!(Instant::now() < deadline, "真实渲染线程的形态帧回执超时");
        app.update();
        thread::sleep(Duration::from_millis(2));
    }
}

fn ready(app: &mut App, events: &Receiver<Event>, serial: u64) -> Frame {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Event::Ready(frame) = next(app, events, deadline) && frame.serial == serial { return frame; }
    }
}

fn submitted(app: &mut App, events: &Receiver<Event>, serial: u64) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Event::Submitted(submitted) = next(app, events, deadline) && submitted == serial { return; }
    }
}

fn weight(app: &mut App, parent: Entity, independent: Entity, values: [f32; 2]) {
    app.world_mut().get_mut::<MorphWeights>(parent).unwrap().weights_mut()[0] = values[0];
    let mut weights = app.world_mut().get_mut::<MeshMorphWeights>(independent).unwrap();
    let MeshMorphWeights::Value { weights } = &mut *weights else { panic!("第二个附件必须保留独立权重") };
    weights[0] = values[1];
}

fn probe(limits: Option<WgpuLimits>) {
    let uniform = limits.is_some();
    let mut app = build_probe_app(limits, true);
    let fixture = setup_fixture(app.world_mut(), 3);
    let entities = [fixture.drawables[0], fixture.drawables[1]];
    let parent = configure_rigid_morph_fixture(app.world_mut(), entities, false);
    app.world_mut().insert_resource(Request { serial: 0, entities,
        images: [fixture.targets[0].1.id(), fixture.targets[1].1.id()], cancelled: Arc::new(AtomicBool::new(false)) });
    let (sender, events) = mpsc::sync_channel(8);
    app.finish();
    app.sub_app_mut(RenderApp).init_resource::<CopyableMorph>().insert_resource(Sender(sender))
        .add_systems(ExtractSchedule, (copyable_before_first_extract.before(extract_morphs), extract_request))
        .add_systems(Render, capture_frame.in_set(RenderSystems::Cleanup));
    app.cleanup();
    assert!(app.get_sub_app(RenderApp).is_none() && app.get_sub_app(RenderExtractApp).is_some());

    let deadline = Instant::now() + Duration::from_secs(20);
    let initial = loop {
        let serial = issue(&mut app);
        let frame = ready(&mut app, &events, serial);
        if frame.centers.iter().all(Option::is_some) { break frame; }
        assert!(Instant::now() < deadline, "两张原生相机画面尚未绘制附件");
    };
    assert_ne!(initial.render_thread, thread::current().id());
    assert_eq!(initial.uniform, uniform);
    if uniform { assert_eq!((initial.storage, initial.compute), (0, 0)); }
    assert!((initial.weights[0] - 0.1).abs() < 1e-6 && (initial.weights[1] - 0.2).abs() < 1e-6);
    weight(&mut app, parent, entities[1], [0.9, 0.8]);
    let serial = issue(&mut app);
    let moved = ready(&mut app, &events, serial);
    assert!((moved.weights[0] - 0.9).abs() < 1e-6 && (moved.weights[1] - 0.8).abs() < 1e-6);
    for index in 0..2 {
        assert!((moved.centers[index].unwrap().y - initial.centers[index].unwrap().y).abs() > 3.0,
            "附件 {index} 实际像素没有跟随同帧权重移动");
    }

    let cancelled = Arc::new(AtomicBool::new(false));
    app.world_mut().resource_mut::<Request>().cancelled = cancelled.clone();
    let before_cancel = [member(app.world(), entities[0]), member(app.world(), entities[1])];
    assert!(before_cancel.iter().all(Option::is_some), "取消实验必须冻结两个真实可见附件");
    let serial = issue(&mut app);
    submitted(&mut app, &events, serial);
    cancelled.store(true, Ordering::Release);
    let cancelled_frame = ready(&mut app, &events, serial);
    let request = app.world().resource::<Request>();
    assert!((cancelled_frame.weights[0] - 0.9).abs() < 1e-6
        && (cancelled_frame.weights[1] - 0.8).abs() < 1e-6);
    assert!(Arc::ptr_eq(&cancelled, &request.cancelled));
    assert!(before_cancel == [member(app.world(), entities[0]), member(app.world(), entities[1])]);
    assert!(request.cancelled.load(Ordering::Acquire) && request.serial == cancelled_frame.serial,
        "相机和附件均未换代时也必须拒绝已取消的迟到结果");

    let before = [member(app.world(), entities[0]), member(app.world(), entities[1])];
    assert!(before.iter().all(Option::is_some), "换代实验必须冻结两个真实可见附件");
    app.world_mut().resource_mut::<Request>().cancelled = Arc::new(AtomicBool::new(false));
    let serial = issue(&mut app);
    submitted(&mut app, &events, serial);
    weight(&mut app, parent, entities[1], [0.3, 0.4]);
    let stale = ready(&mut app, &events, serial);
    assert!((stale.weights[0] - 0.9).abs() < 1e-6 && (stale.weights[1] - 0.8).abs() < 1e-6,
        "主世界换代后，已提交的 GPU 回读仍应保留实际截图时的值");
    for index in 0..2 {
        assert!(stale.centers[index].unwrap().distance(moved.centers[index].unwrap()) < 1.0,
            "主世界换代不能改变已经提交的相机画面");
    }
    let current = app.world().resource::<Request>();
    let same_source = before == [member(app.world(), entities[0]), member(app.world(), entities[1])];
    assert!(!same_source, "原位形态修改应使原来源凭据失效");
    assert!(!current.cancelled.load(Ordering::Acquire), "本次通过来源换代单独验证失效");
    assert!(!(current.serial == stale.serial && !current.cancelled.load(Ordering::Acquire) && same_source),
        "取消或来源换代后的迟到结果不能采用");
}

#[test]
#[ignore = "真实 GPU 与 PipelinedRendering：storage 多附件形态与画面同帧"]
fn pipelined_storage_morph_group_matches_the_rendered_frame() { probe(None); }

#[test]
#[ignore = "真实 GPU 与 PipelinedRendering：无 storage/compute 多附件形态与画面同帧"]
fn pipelined_uniform_morph_group_matches_the_rendered_frame() { probe(Some(matrix_limits())); }
