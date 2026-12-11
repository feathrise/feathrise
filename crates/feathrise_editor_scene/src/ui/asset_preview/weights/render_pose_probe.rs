//! 离屏实验：预录局部蒙皮复制，验证同一原生渲染帧的 GPU 回读；不接入正式权重入口。

use std::{sync::{mpsc, Arc, atomic::{AtomicBool, Ordering}}, thread, time::{Duration, Instant}};

use bevy::{
    camera::visibility::ViewVisibility,
    ecs::change_detection::Tick,
    mesh::skinning::{SkinnedMesh, SkinnedMeshInverseBindposes},
    pbr::{MAX_JOINTS, SkinUniforms, prepare_skins, skins_use_uniform_buffers},
    prelude::*,
    render::{
        Render, RenderApp, RenderSystems,
        render_asset::RenderAssets,
        render_resource::{Buffer, BufferDescriptor, BufferUsages, CommandEncoder, CommandEncoderDescriptor,
            MapMode, TexelCopyBufferInfo, TexelCopyBufferLayout, TextureFormat, WgpuLimits},
        renderer::{RenderDevice, RenderQueue},
        texture::GpuImage,
    },
};

use super::super::surface_projection::palette_texture_probe::{
    matrix_limits, red_centroids, setup_fixture, start_app, wait_for_native_passes,
};

const MATRIX_BYTES: u64 = 64;

/// 实验只替换公开的原生缓冲；扩容时沿用 Bevy 的「上一帧取当前姿态」回退。
#[derive(Default, Resource)]
struct CopyableBuffers {
    seed_previous: bool,
    generations: usize,
}

fn prepare_copyable_buffers(device: Res<RenderDevice>, mut skins: ResMut<SkinUniforms>,
    mut probe: ResMut<CopyableBuffers>)
{
    if skins.current_staging_buffer.is_empty() { return; }
    let needed = (skins.current_staging_buffer.len() as u64 + MAX_JOINTS as u64) * MATRIX_BYTES;
    let ready = [&skins.current_buffer, &skins.prev_buffer].into_iter().all(|buffer|
        buffer.size() >= needed && buffer.usage().contains(BufferUsages::COPY_SRC));
    if ready { return; }
    let mut size = skins.current_buffer.size();
    while size < needed { size = (size + size / 2).next_multiple_of(4); }
    assert!(size <= device.limits().max_buffer_size);
    let usage = (if skins_use_uniform_buffers(&device.limits()) { BufferUsages::UNIFORM }
        else { BufferUsages::STORAGE }) | BufferUsages::COPY_DST | BufferUsages::COPY_SRC;
    let buffer = || device.create_buffer(&BufferDescriptor {
        label: Some("权重姿态回读实验缓冲"), size, usage, mapped_at_creation: false,
    });
    skins.current_buffer = buffer();
    skins.prev_buffer = buffer();
    probe.seed_previous = true;
    probe.generations += 1;
}

fn seed_previous_buffer(device: Res<RenderDevice>, queue: Res<RenderQueue>, skins: Res<SkinUniforms>,
    mut probe: ResMut<CopyableBuffers>)
{
    if !probe.seed_previous { return; }
    let size = skins.current_staging_buffer.len() as u64 * MATRIX_BYTES;
    let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor { label: Some("姿态历史回退实验") });
    encoder.copy_buffer_to_buffer(&skins.current_buffer, 0, &skins.prev_buffer, 0, size);
    // prepare_skins 的写入先入同一队列；此提交先于真实绘制和运动矢量读取。
    queue.submit([encoder.finish()]);
    probe.seed_previous = false;
}

fn install_copyable_buffers(app: &mut App) {
    app.sub_app_mut(RenderApp).init_resource::<CopyableBuffers>()
        .add_systems(Render, (prepare_copyable_buffers.before(prepare_skins),
            seed_previous_buffer.after(prepare_skins)).in_set(RenderSystems::PrepareResources));
}

/// 仅验证单目标；多目标仍须具备任一成员变更即可撤销的组级凭据。
struct Recording {
    entity: Entity,
    offset: u64,
    matrices: usize,
    skin_tick: Tick,
    visibility_tick: Tick,
    inverse_tick: Tick,
    sources: [Buffer; 2],
    encoders: [CommandEncoder; 2],
    output: Buffer,
}

impl Recording {
    fn new(app: &App, entity: Entity, matrices: usize) -> Self {
        let source = app.world().entity(entity);
        let skin_tick = source.get_ref::<SkinnedMesh>().expect("源蒙皮已失效").last_changed();
        let visibility = source.get_ref::<ViewVisibility>().expect("缺少可见性");
        assert!(visibility.get());
        let visibility_tick = visibility.last_changed();
        let inverse_tick = app.world().get_resource_ref::<Assets<SkinnedMeshInverseBindposes>>()
            .expect("缺少逆绑定资产").last_changed();
        let render = app.sub_app(RenderApp).world();
        let skins = render.resource::<SkinUniforms>();
        let device = render.resource::<RenderDevice>();
        let offset = u64::from(skins.skin_index(entity.into()).expect("目标蒙皮尚未提取")) * MATRIX_BYTES;
        let sources = [skins.current_buffer.clone(), skins.prev_buffer.clone()];
        assert!(sources.iter().all(|buffer| buffer.usage().contains(BufferUsages::COPY_SRC)));
        let output = device.create_buffer(&BufferDescriptor { label: Some("目标实例姿态实验回读"),
            size: matrices as u64 * MATRIX_BYTES, usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
            mapped_at_creation: false });
        let encoder = || device.create_command_encoder(&CommandEncoderDescriptor { label: Some("姿态预录实验") });
        Self { entity, offset, matrices, skin_tick, visibility_tick, inverse_tick,
            sources, encoders: [encoder(), encoder()], output }
    }

    fn record(&mut self, range: std::ops::Range<usize>) {
        assert!(range.start < range.end && range.end <= self.matrices);
        let start = range.start as u64 * MATRIX_BYTES;
        let size = (range.end - range.start) as u64 * MATRIX_BYTES;
        for (encoder, source) in self.encoders.iter_mut().zip(&self.sources) {
            encoder.copy_buffer_to_buffer(source, self.offset + start, &self.output, start, size);
        }
    }

    fn submit(self, app: &App, cancelled: bool, target: Option<&Handle<Image>>) -> Option<(Buffer, Option<Buffer>)> {
        if cancelled { return None; }
        let source = app.world().get_entity(self.entity).ok()?;
        let skin = source.get_ref::<SkinnedMesh>()?;
        let visibility = source.get_ref::<ViewVisibility>()?;
        if skin.last_changed() != self.skin_tick || visibility.last_changed() != self.visibility_tick
            || !visibility.get()
            || app.world().get_resource_ref::<Assets<SkinnedMeshInverseBindposes>>()?.last_changed() != self.inverse_tick
        { return None; }
        let render = app.sub_app(RenderApp).world();
        let skins = render.resource::<SkinUniforms>();
        let current = skins.current_buffer.id();
        let previous = skins.prev_buffer.id();
        if skins.skin_index(self.entity.into()).map(|index| u64::from(index) * MATRIX_BYTES) != Some(self.offset)
            || !self.sources.iter().any(|source| source.id() == current)
            || !self.sources.iter().any(|source| source.id() == previous)
        { return None; }
        let [first, second] = self.encoders;
        let mut encoder = if self.sources[0].id() == current { first } else { second };
        let image = if let Some(target) = target {
            let image = render.resource::<RenderAssets<GpuImage>>().get(target)?;
            let extent = image.texture_descriptor.size;
            let row = extent.width.checked_mul(4)?;
            if image.texture_descriptor.format != TextureFormat::Bgra8UnormSrgb || row % 256 != 0 { return None; }
            let output = render.resource::<RenderDevice>().create_buffer(&BufferDescriptor {
                label: Some("同帧画面实验回读"), size: u64::from(row) * u64::from(extent.height),
                usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ, mapped_at_creation: false,
            });
            encoder.copy_texture_to_buffer(image.texture.as_image_copy(), TexelCopyBufferInfo {
                buffer: &output, layout: TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row),
                    rows_per_image: Some(extent.height) },
            }, extent);
            Some(output)
        } else { None };
        // 矩阵与屏幕图从同一帧同一个 command buffer 复制；提交前不再推进 App。
        render.resource::<RenderQueue>().submit([encoder.finish()]);
        Some((self.output, image))
    }
}

pub(super) fn wait_map(app: &mut App, buffer: &Buffer) -> Vec<u8> {
    let (send, receive) = mpsc::channel();
    buffer.slice(..).map_async(MapMode::Read, move |result| { let _ = send.send(result); });
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        app.update();
        if let Ok(result) = receive.try_recv() { result.expect("姿态实验 map_async 失败"); break; }
        assert!(Instant::now() < deadline, "姿态实验回读超时");
        thread::sleep(Duration::from_millis(5));
    }
    // 这里只在离屏测试线程读取；正式实现须把大缓冲交后台，不在渲染回调复制。
    let bytes = buffer.slice(..).get_mapped_range().expect("姿态映射不可读").to_vec();
    buffer.unmap();
    bytes
}

fn matrix(bytes: &[u8], index: usize) -> Mat4 {
    let start = index * MATRIX_BYTES as usize;
    let mut values = [0.0; 16];
    for (value, chunk) in values.iter_mut().zip(bytes[start..start + 64].chunks_exact(4)) {
        *value = f32::from_le_bytes(chunk.try_into().unwrap());
    }
    Mat4::from_cols_array(&values)
}

fn current_and_previous(app: &mut App, entity: Entity, joint: usize) -> (Mat4, Mat4) {
    let output = {
        let render = app.sub_app(RenderApp).world();
        let skins = render.resource::<SkinUniforms>();
        let offset = (u64::from(skins.skin_index(entity.into()).unwrap()) + joint as u64) * MATRIX_BYTES;
        let device = render.resource::<RenderDevice>();
        let output = device.create_buffer(&BufferDescriptor { label: Some("蒙皮前后帧实验回读"),
            size: MATRIX_BYTES * 2, usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
            mapped_at_creation: false });
        let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor { label: Some("前后帧比较") });
        encoder.copy_buffer_to_buffer(&skins.current_buffer, offset, &output, 0, MATRIX_BYTES);
        encoder.copy_buffer_to_buffer(&skins.prev_buffer, offset, &output, MATRIX_BYTES, MATRIX_BYTES);
        render.resource::<RenderQueue>().submit([encoder.finish()]);
        output
    };
    let bytes = wait_map(app, &output);
    (matrix(&bytes, 0), matrix(&bytes, 1))
}

pub(super) fn red_center(bytes: &[u8], width: u32) -> Vec2 {
    let mut sum = Vec2::ZERO;
    let mut count = 0;
    for (index, bgra) in bytes.chunks_exact(4).enumerate() {
        if bgra[2] > 90 && bgra[2] > 2 * bgra[1].max(bgra[0]).min(127) {
            sum += Vec2::new((index as u32 % width) as f32, (index as u32 / width) as f32);
            count += 1;
        }
    }
    assert!(count >= 12, "原生渲染目标没有足够的红色像素");
    sum / count as f32
}

fn rendered_frame_snapshot(limits: Option<WgpuLimits>, joint_index: usize) {
    let mut app = start_app(limits);
    let fixture = setup_fixture(app.world_mut(), joint_index as u32);
    wait_for_native_passes(&mut app); // 真实原生各 pass 编译完成后才从目标纹理取像素。
    let original = red_centroids(&mut app, &fixture.targets[..1])[0];
    install_copyable_buffers(&mut app);
    app.update();
    let replaced = red_centroids(&mut app, &fixture.targets[..1])[0];
    assert!(original.distance(replaced) < 1.0, "接管前后原生画面变化：{original:?} → {replaced:?}");

    let count = joint_index + 1;
    let mut recording = Recording::new(&app, fixture.drawables[0], count);
    assert!(app.sub_app(RenderApp).world().resource::<SkinUniforms>().current_staging_buffer.len() > count,
        "只复制目标实例，不应包含其他图元的蒙皮缓冲");
    let chunk = count.div_ceil(3);
    for start in (0..count).step_by(chunk) {
        recording.record(start..(start + chunk).min(count));
        app.update(); // 预录跨帧；录制期间的矩阵不应成为最终快照。
    }

    let target = fixture.targets[0].1.clone();
    let width = app.world().resource::<Assets<Image>>().get(&target).unwrap().texture_descriptor.size.width;
    app.world_mut().get_mut::<Transform>(fixture.driving_joint).unwrap().translation.x = 0.75;
    app.update(); // 本帧实际渲染右侧姿态；随即复制仍属于该帧的两个 GPU 资源。
    let (output, image) = recording.submit(&app, false, Some(&target)).expect("目标缓冲在截图帧意外换代");
    app.world_mut().get_mut::<Transform>(fixture.driving_joint).unwrap().translation.x = -0.75;
    let data = wait_map(&mut app, &output);
    let image = wait_map(&mut app, &image.expect("同帧画面未复制"));
    let position = matrix(&data, joint_index).transform_point3(Vec3::ZERO);
    let pixel = red_center(&image, width);
    assert!((position.x - 0.75).abs() < 0.0001 && pixel.x > 34.0,
        "实际像素与同帧局部矩阵不一致：{pixel:?} / {position:?}");
    assert_eq!(app.world().get::<Transform>(fixture.driving_joint).unwrap().translation.x, -0.75,
        "回调迟到时不应把新姿态冒充已捕获帧");
}

#[test]
#[ignore = "真实 GPU 离屏实验：原生 storage 蒙皮的同帧局部异步回读"]
fn storage_skin_snapshot_matches_the_rendered_frame() { rendered_frame_snapshot(None, 299); }

#[test]
#[ignore = "真实 GPU 离屏实验：无 storage/compute 的原生 uniform 蒙皮回读"]
fn uniform_skin_snapshot_matches_the_rendered_frame() {
    // 共用真实零 storage / compute 的设备配置，包括 storage texture 能力。
    rendered_frame_snapshot(Some(matrix_limits()), 3);
}

#[test]
#[ignore = "真实 GPU 离屏实验：双缓冲扩容、原位换骨和取消时撤销旧预录"]
fn stale_recording_is_rejected_after_buffer_growth_skin_change_and_cancellation() {
    let mut app = start_app(None);
    let fixture = setup_fixture(app.world_mut(), 299);
    wait_for_native_passes(&mut app);
    let original = red_centroids(&mut app, &fixture.targets[..1])[0];
    install_copyable_buffers(&mut app);
    app.update();
    let mut old = Recording::new(&app, fixture.drawables[0], 300);
    old.record(0..300);
    let old_ids = old.sources.each_ref().map(Buffer::id);
    let old_offset = old.offset;

    // 让另一个图元增长，真实触发原生全局双缓冲扩容；被观察的目标槽不应搬迁。
    let other = fixture.drawables[5];
    let mut skin = app.world().get::<SkinnedMesh>(other).unwrap().clone();
    skin.joints.resize(5_000, fixture.driving_joint);
    skin.inverse_bindposes = app.world_mut().resource_mut::<Assets<SkinnedMeshInverseBindposes>>()
        .add(SkinnedMeshInverseBindposes::from(vec![Mat4::IDENTITY; skin.joints.len()]));
    app.world_mut().entity_mut(other).insert(skin);
    app.world_mut().get_mut::<Transform>(fixture.driving_joint).unwrap().translation.x = 0.75;
    app.update();
    let render = app.sub_app(RenderApp).world();
    let skins = render.resource::<SkinUniforms>();
    assert!(!old_ids.contains(&skins.current_buffer.id()) && !old_ids.contains(&skins.prev_buffer.id()));
    assert_eq!(u64::from(skins.skin_index(fixture.drawables[0].into()).unwrap()) * MATRIX_BYTES, old_offset);
    assert!(render.resource::<CopyableBuffers>().generations >= 2);
    assert!(old.submit(&app, false, None).is_none(), "扩容后的旧物理缓冲不得提交");
    let (current, previous) = current_and_previous(&mut app, fixture.drawables[0], 299);
    assert!(current.abs_diff_eq(previous, 0.0001)
        && (current.transform_point3(Vec3::ZERO).x - 0.75).abs() < 0.0001,
        "扩容当帧的前后缓冲没有按原生规则同姿态回退：{current:?} / {previous:?}");
    let moved = red_centroids(&mut app, &fixture.targets[..1])[0];
    assert!(moved.x > 34.0, "扩容后真实画面未跟随新姿态：{moved:?}");
    app.world_mut().get_mut::<Transform>(fixture.driving_joint).unwrap().translation.x = -0.75;
    let restored = red_centroids(&mut app, &fixture.targets[..1])[0];
    assert!(original.distance(restored) < 1.0, "扩容后原生画面变化：{original:?} → {restored:?}");

    let mut changed = Recording::new(&app, fixture.drawables[0], 300);
    changed.record(0..300);
    app.world_mut().get_mut::<SkinnedMesh>(fixture.drawables[0]).unwrap().joints.swap(0, 299);
    app.update();
    assert!(changed.submit(&app, false, None).is_none(), "同长度原位换骨不得沿用旧预录");

    let mut hidden = Recording::new(&app, fixture.drawables[0], 300);
    hidden.record(0..300);
    *app.world_mut().get_mut::<Visibility>(fixture.drawables[0]).unwrap() = Visibility::Hidden;
    app.update();
    assert!(hidden.submit(&app, false, None).is_none(), "隐藏后的目标不得沿用旧预录");
    *app.world_mut().get_mut::<Visibility>(fixture.drawables[0]).unwrap() = Visibility::Inherited;
    app.update();

    let mut inverse_changed = Recording::new(&app, fixture.drawables[0], 300);
    inverse_changed.record(0..300);
    let handle = app.world().get::<SkinnedMesh>(fixture.drawables[0]).unwrap().inverse_bindposes.clone();
    app.world_mut().resource_mut::<Assets<SkinnedMeshInverseBindposes>>()
        .insert(handle.id(), SkinnedMeshInverseBindposes::from(vec![Mat4::IDENTITY; 300])).unwrap();
    app.update();
    assert!(inverse_changed.submit(&app, false, None).is_none(), "同句柄逆绑定换代不得沿用旧预录");

    let mut cancelled = Recording::new(&app, fixture.drawables[0], 300);
    cancelled.record(0..300);
    assert!(cancelled.submit(&app, true, None).is_none(), "取消不得提交预录命令");

    let mut late = Recording::new(&app, fixture.drawables[0], 300);
    late.record(0..300);
    let (output, _) = late.submit(&app, false, None).unwrap();
    let cancelled = Arc::new(AtomicBool::new(false));
    let check = Arc::clone(&cancelled);
    let (send, receive) = mpsc::channel();
    output.slice(..).map_async(MapMode::Read, move |result| {
        let ready = result.is_ok();
        let _ = send.send((ready, ready && !check.load(Ordering::Acquire)));
    });
    cancelled.store(true, Ordering::Release);
    let deadline = Instant::now() + Duration::from_secs(10);
    let (ready, accepted) = loop {
        app.update();
        if let Ok(result) = receive.try_recv() { break result; }
        assert!(Instant::now() < deadline, "取消后的 map 回调未结束");
        thread::sleep(Duration::from_millis(5));
    };
    assert!(ready && !accepted, "迟到的映射结果不得采用");
    output.unmap();
}
