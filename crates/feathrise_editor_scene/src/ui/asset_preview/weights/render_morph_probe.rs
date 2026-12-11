//! 离屏实验：从原生 morph 缓冲局部读回多个附件，核对同一渲染帧；不接生产入口。

#[path = "render_morph_pipelined_probe.rs"]
mod pipelined;

use bevy::{
    camera::visibility::ViewVisibility,
    ecs::change_detection::{DetectChanges, Tick},
    mesh::{morph::{MeshMorphWeights, MorphWeights}, skinning::SkinnedMesh},
    pbr::{MorphIndices, MorphUniforms, extract_morphs, skins_use_uniform_buffers},
    prelude::*,
    render::{
        ExtractSchedule, RenderApp,
        render_asset::RenderAssets,
        render_resource::{Buffer, BufferDescriptor, BufferUsages, CommandEncoder,
            CommandEncoderDescriptor, MapMode, RawBufferVec, TexelCopyBufferInfo, TexelCopyBufferLayout,
            TextureFormat, WgpuLimits},
        renderer::{RenderDevice, RenderQueue},
        texture::GpuImage,
    },
};
use std::{sync::{Arc, atomic::{AtomicBool, Ordering}, mpsc}, thread, time::{Duration, Instant}};

use super::render_pose_probe::{red_center, wait_map};
use super::super::surface_projection::palette_texture_probe::{
    matrix_limits, setup_fixture, start_app, wait_for_native_passes,
};

#[derive(Default, Resource)]
struct ProbeFrame(u64);

#[derive(Default, Resource)]
struct CopyableMorph(bool);

/// 仅测试首次提取前替换空缓冲；不改变原生 morph 提取、描述符或绘制流程。
fn copyable_before_first_extract(device: Res<RenderDevice>, mut uniforms: ResMut<MorphUniforms>,
    mut initialized: ResMut<CopyableMorph>)
{
    if initialized.0 { return; }
    assert!(uniforms.current_buffer.is_empty() && uniforms.prev_buffer.is_empty());
    assert!(uniforms.current_buffer.buffer().is_none() && uniforms.prev_buffer.buffer().is_none());
    let usage = BufferUsages::COPY_SRC | BufferUsages::COPY_DST
        | if skins_use_uniform_buffers(&device.limits()) { BufferUsages::UNIFORM } else { BufferUsages::STORAGE };
    uniforms.current_buffer = RawBufferVec::new(usage);
    uniforms.prev_buffer = RawBufferVec::new(usage);
    initialized.0 = true;
}

fn install(app: &mut App) {
    app.init_resource::<ProbeFrame>().add_systems(Last, |mut frame: ResMut<ProbeFrame>| {
        frame.0 = frame.0.wrapping_add(1);
    });
    app.sub_app_mut(RenderApp).init_resource::<CopyableMorph>()
        .add_systems(ExtractSchedule, copyable_before_first_extract.before(extract_morphs));
}

#[derive(Clone, PartialEq)]
enum SourceStamp {
    Value { tick: Tick, values: Vec<f32> },
    Reference { tick: Tick, parent: Entity, parent_tick: Tick, values: Vec<f32> },
}

#[derive(Clone, PartialEq)]
struct MemberStamp {
    entity: Entity,
    source: SourceStamp,
    visibility: Tick,
    mesh: AssetId<Mesh>,
    world: Mat4,
}

fn member(world: &World, entity: Entity) -> Option<MemberStamp> {
    let entity_ref = world.get_entity(entity).ok()?;
    let visible = entity_ref.get_ref::<ViewVisibility>()?;
    if !visible.get() { return None; }
    let morph = entity_ref.get_ref::<MeshMorphWeights>()?;
    let source = match &*morph {
        MeshMorphWeights::Value { weights } => SourceStamp::Value { tick: morph.last_changed(), values: weights.clone() },
        MeshMorphWeights::Reference(parent) => {
            let parent_ref = world.get_entity(*parent).ok()?;
            let weights = parent_ref.get_ref::<MorphWeights>()?;
            SourceStamp::Reference { tick: morph.last_changed(), parent: *parent,
                parent_tick: weights.last_changed(), values: weights.weights().to_vec() }
        }
    };
    Some(MemberStamp { entity, source, visibility: visible.last_changed(),
        mesh: entity_ref.get::<Mesh3d>()?.0.id(), world: entity_ref.get::<GlobalTransform>()?.to_matrix() })
}

/// offset 每帧从原生提取结果查询；storage 是 float 下标，uniform 已是字节偏移。
fn offset(indices: &MorphIndices, uniforms: &MorphUniforms, entity: Entity) -> Option<u64> {
    let entity = bevy::render::sync_world::MainEntity::from(entity);
    match indices {
        MorphIndices::Uniform { current, .. } => Some(u64::from(current.get(&entity)?.index)),
        MorphIndices::Storage { gpu_descriptor_indices, .. } => {
            let index = gpu_descriptor_indices.get(&entity)?.0 as usize;
            let descriptor = uniforms.descriptors_buffer.as_ref()?.values().get(index)?;
            (descriptor.weight_count > 0).then_some(u64::from(descriptor.current_weights_offset) * 4)
        }
    }
}

struct FrameRecording {
    frame: u64,
    members: [MemberStamp; 2],
    mesh_tick: Tick,
    offsets: [u64; 2],
    source: Buffer,
    output: Buffer,
    images: [Buffer; 2],
    encoder: CommandEncoder,
}

impl FrameRecording {
    fn new(app: &App, entities: [Entity; 2], targets: [&Handle<Image>; 2]) -> Option<Self> {
        let members = [member(app.world(), entities[0])?, member(app.world(), entities[1])?];
        let render = app.sub_app(RenderApp).world();
        let uniforms = render.resource::<MorphUniforms>();
        let indices = render.resource::<MorphIndices>();
        let offsets = [offset(indices, uniforms, entities[0])?, offset(indices, uniforms, entities[1])?];
        assert_ne!(offsets[0], offsets[1], "不同附件必须使用各自的原生权重槽");
        let source = uniforms.current_buffer.buffer()?.clone();
        assert!(source.usage().contains(BufferUsages::COPY_SRC));
        assert!(uniforms.current_buffer.len() > 2, "实验只复制目标附件，不能读回全局缓冲");
        let device = render.resource::<RenderDevice>();
        let output = device.create_buffer(&BufferDescriptor { label: Some("形态附件权重实验"), size: 8,
            usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ, mapped_at_creation: false });
        let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor { label: Some("形态与画面同帧实验") });
        for (index, &source_offset) in offsets.iter().enumerate() {
            encoder.copy_buffer_to_buffer(&source, source_offset, &output, index as u64 * 4, 4);
        }
        let mut images = Vec::new();
        for target in targets {
            let image = render.resource::<RenderAssets<GpuImage>>().get(target)?;
            let size = image.texture_descriptor.size;
            let row = size.width.checked_mul(4)?;
            if image.texture_descriptor.format != TextureFormat::Bgra8UnormSrgb || row % 256 != 0 { return None; }
            let pixels = device.create_buffer(&BufferDescriptor { label: Some("形态画面实验"),
                size: u64::from(row) * u64::from(size.height), usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
                mapped_at_creation: false });
            encoder.copy_texture_to_buffer(image.texture.as_image_copy(), TexelCopyBufferInfo {
                buffer: &pixels, layout: TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row),
                    rows_per_image: Some(size.height) },
            }, size);
            images.push(pixels);
        }
        Some(Self { frame: app.world().resource::<ProbeFrame>().0, members,
            mesh_tick: app.world().get_resource_ref::<Assets<Mesh>>()?.last_changed(), offsets, source, output,
            images: images.try_into().ok()?, encoder })
    }

    fn submit(self, app: &App, cancelled: bool) -> Option<(Buffer, [Buffer; 2])> {
        if cancelled || app.world().resource::<ProbeFrame>().0 != self.frame { return None; }
        if self.members.iter().any(|stamp| member(app.world(), stamp.entity).as_ref() != Some(stamp)) { return None; }
        // 实验使用全局 tick 保守拒绝同句柄原位修改；生产环境仍需逐资产的组级失效票据。
        if app.world().get_resource_ref::<Assets<Mesh>>()?.last_changed() != self.mesh_tick { return None; }
        let render = app.sub_app(RenderApp).world();
        let uniforms = render.resource::<MorphUniforms>();
        let indices = render.resource::<MorphIndices>();
        if uniforms.current_buffer.buffer().is_none_or(|buffer| buffer.id() != self.source.id())
            || self.members.iter().zip(self.offsets).any(|(member, expected)| offset(indices, uniforms, member.entity) != Some(expected))
        { return None; }
        // 测试禁用 PipelinedRendering；同一命令缓冲复制目标权重和两张实际渲染图。
        render.resource::<RenderQueue>().submit([self.encoder.finish()]);
        Some((self.output, self.images))
    }
}

fn values(bytes: &[u8]) -> [f32; 2] {
    [f32::from_le_bytes(bytes[0..4].try_into().unwrap()), f32::from_le_bytes(bytes[4..8].try_into().unwrap())]
}

/// 各测试共用同一附件；保留共享原网格用于重现刚性与蒙皮实例的原生兼容问题。
fn configure_rigid_morph_fixture(world: &mut World, entities: [Entity; 2], shared_mesh: bool) -> Entity {
    let parent = match world.get::<MeshMorphWeights>(entities[0]).unwrap() {
        MeshMorphWeights::Reference(parent) => *parent,
        _ => panic!("夹具应包含引用式形态权重"),
    };
    let original = world.get::<Mesh3d>(entities[0]).unwrap().0.clone();
    assert_eq!(world.get::<Mesh3d>(entities[1]).unwrap().0.id(), original.id());
    let rigid = if shared_mesh { original } else {
        // 测试规模的副本仅隔离 morph 机制；正式路径不能在帧中复制整份作者网格。
        let mut mesh = world.resource::<Assets<Mesh>>().get(&original).unwrap().clone();
        assert!(mesh.remove_attribute(Mesh::ATTRIBUTE_JOINT_INDEX).is_some());
        assert!(mesh.remove_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT).is_some());
        world.resource_mut::<Assets<Mesh>>().add(mesh)
    };
    for entity in entities {
        world.entity_mut(entity).remove::<SkinnedMesh>().insert((Transform::IDENTITY, Mesh3d(rigid.clone())));
    }
    world.entity_mut(entities[1]).insert(MeshMorphWeights::Value { weights: vec![0.2] });
    world.get_mut::<MorphWeights>(parent).unwrap().weights_mut()[0] = 0.1;
    parent
}

fn rendered_morph_snapshot(limits: Option<WgpuLimits>, shared_mesh: bool) {
    let uniform = limits.is_some();
    let mut app = start_app(limits);
    install(&mut app);
    let fixture = setup_fixture(app.world_mut(), 3);
    let entities = [fixture.drawables[0], fixture.drawables[1]];
    let parent = configure_rigid_morph_fixture(app.world_mut(), entities, shared_mesh);
    wait_for_native_passes(&mut app);
    let actual = app.sub_app(RenderApp).world().resource::<RenderDevice>().limits();
    assert_eq!(skins_use_uniform_buffers(&actual), uniform, "实验必须使用预期的原生设备路径");
    if uniform { assert_eq!(actual.max_storage_buffers_per_shader_stage, 0); assert_eq!(actual.max_compute_workgroup_size_x, 0); }
    let targets = [&fixture.targets[0].1, &fixture.targets[1].1];
    let first = FrameRecording::new(&app, entities, targets).expect("首次形态缓冲尚未就绪");
    let (first_weights, first_images) = first.submit(&app, false).expect("首次形态帧已过期");
    let first_values = values(&wait_map(&mut app, &first_weights));
    let first_pixels = first_images.each_ref().map(|image| red_center(&wait_map(&mut app, image), 64));
    assert!((first_values[0] - 0.1).abs() < 1e-6 && (first_values[1] - 0.2).abs() < 1e-6);

    app.world_mut().get_mut::<MorphWeights>(parent).unwrap().weights_mut()[0] = 0.9;
    {
        let mut morph = app.world_mut().get_mut::<MeshMorphWeights>(entities[1]).unwrap();
        let MeshMorphWeights::Value { weights } = &mut *morph
            else { panic!("第二个附件应使用独立形态权重") };
        weights[0] = 0.8;
    }
    app.update();
    let second = FrameRecording::new(&app, entities, targets).expect("第二帧形态缓冲尚未就绪");
    let (second_weights, second_images) = second.submit(&app, false).expect("第二帧形态已过期");
    // 修改主世界后才等待映射，证明迟到回调不会把更新后的值冒充已捕获画面。
    app.world_mut().get_mut::<MorphWeights>(parent).unwrap().weights_mut()[0] = 0.3;
    {
        let mut morph = app.world_mut().get_mut::<MeshMorphWeights>(entities[1]).unwrap();
        let MeshMorphWeights::Value { weights } = &mut *morph else { unreachable!() };
        weights[0] = 0.4;
    }
    let second_values = values(&wait_map(&mut app, &second_weights));
    let second_pixels = second_images.each_ref().map(|image| red_center(&wait_map(&mut app, image), 64));
    assert!((second_values[0] - 0.9).abs() < 1e-6 && (second_values[1] - 0.8).abs() < 1e-6);
    for index in 0..2 {
        assert!((first_pixels[index].y - second_pixels[index].y).abs() > 3.0,
            "附件 {index} 的原生画面没有随同帧形态变化：{:?} → {:?}", first_pixels[index], second_pixels[index]);
    }

    app.update();
    let stale = FrameRecording::new(&app, entities, targets).unwrap();
    app.world_mut().get_mut::<MorphWeights>(parent).unwrap().weights_mut()[0] = 0.6;
    assert!(stale.submit(&app, false).is_none(), "引用源变化必须撤销整组");
    app.update();
    let stale = FrameRecording::new(&app, entities, targets).unwrap();
    {
        let mut morph = app.world_mut().get_mut::<MeshMorphWeights>(entities[1]).unwrap();
        let MeshMorphWeights::Value { weights } = &mut *morph else { unreachable!() };
        weights[0] = 0.6;
    }
    assert!(stale.submit(&app, false).is_none(), "独立权重变化必须撤销整组");
    app.update();
    let stale = FrameRecording::new(&app, entities, targets).unwrap();
    app.update();
    assert!(stale.submit(&app, false).is_none(), "跨帧预录不能冒充当前画面");
    let stale = FrameRecording::new(&app, entities, targets).unwrap();
    let mesh_handle = app.world().get::<Mesh3d>(entities[0]).unwrap().0.clone();
    app.world_mut().increment_change_tick();
    {
        let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
        let mut mesh = meshes.get_mut(&mesh_handle).unwrap();
        let Some(bevy::mesh::VertexAttributeValues::Float32x3(positions)) = mesh.attribute_mut(Mesh::ATTRIBUTE_POSITION)
            else { panic!("实验网格缺少三维位置") };
        positions[0][0] += 0.01;
    }
    assert_eq!(app.world().get::<Mesh3d>(entities[0]).unwrap().0.id(), mesh_handle.id());
    assert!(stale.submit(&app, false).is_none(), "同句柄网格原位修改必须撤销录制");
    app.update();
    let cancelled = FrameRecording::new(&app, entities, targets).unwrap();
    assert!(cancelled.submit(&app, true).is_none(), "取消不能提交回读");

    let late = FrameRecording::new(&app, entities, targets).unwrap();
    let (output, _) = late.submit(&app, false).unwrap();
    let cancelled = Arc::new(AtomicBool::new(false));
    let check = cancelled.clone();
    let (send, receive) = mpsc::channel();
    output.slice(..).map_async(MapMode::Read, move |result| {
        let ready = result.is_ok();
        let _ = send.send((ready, ready && !check.load(Ordering::Acquire)));
    });
    cancelled.store(true, Ordering::Release);
    let deadline = Instant::now() + Duration::from_secs(10);
    let (ready, adopted) = loop {
        app.update();
        if let Ok(result) = receive.try_recv() { break result; }
        assert!(Instant::now() < deadline, "取消后的 morph 回读未完成");
        thread::sleep(Duration::from_millis(5));
    };
    assert!(ready && !adopted, "已取消的迟到形态结果不能采用");
    output.unmap();
}

#[test]
#[ignore = "真实 GPU 离屏实验：storage 的多附件 morph 权重与像素同帧"]
fn storage_morph_group_matches_the_rendered_frame() { rendered_morph_snapshot(None, false); }

#[test]
#[ignore = "真实 GPU 离屏实验：无 storage/compute 的多附件 morph 权重与像素同帧"]
fn uniform_morph_group_matches_the_rendered_frame() { rendered_morph_snapshot(Some(matrix_limits()), false); }

#[test]
#[ignore = "真实 GPU 回归：同一网格被刚性与蒙皮节点共享，storage 必须显示两者"]
fn storage_shared_skin_and_rigid_morph_mesh_draws() { rendered_morph_snapshot(None, true); }

#[test]
#[ignore = "真实 GPU 回归：同一网格被刚性与蒙皮节点共享，uniform 必须显示两者"]
fn uniform_shared_skin_and_rigid_morph_mesh_draws() { rendered_morph_snapshot(Some(matrix_limits()), true); }
