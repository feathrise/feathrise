//! 真实离屏像素校验当前和上一帧矩阵纹理，包括宽关节索引和跨行的矩阵四列。

use bevy::{
    prelude::*,
    render::{
        RenderApp,
        render_resource::{
            BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntry, BufferDescriptor,
            BufferUsages, ColorTargetState, ColorWrites, CommandEncoderDescriptor, Extent3d,
            FragmentState, LoadOp, MapMode, Operations, PipelineCache, PollType,
            RenderPassColorAttachment, RenderPassDescriptor, RenderPipelineDescriptor, ShaderStages,
            StoreOp, TexelCopyBufferInfo, TexelCopyBufferLayout, Texture, TextureDataOrder,
            TextureDescriptor, TextureDimension, TextureFormat, TextureUsages, VertexState,
        },
        renderer::{RenderDevice, RenderQueue},
    },
    shader::Shader,
};
use std::{sync::mpsc, time::Duration};

use super::{MATRIX_LOOKUP, matrix_binding, matrix_limits, start_app};

const JOINT: u32 = 70_032;
const WIDTH: u32 = 257;
const FIRST_TEXEL: u32 = JOINT * 4;
const HEIGHT: u32 = (FIRST_TEXEL + 4).div_ceil(WIDTH);
const PIXEL_FORMAT: TextureFormat = TextureFormat::Rgba8Unorm;
const TARGET: Extent3d = Extent3d { width: 2, height: 1, depth_or_array_layers: 1 };
const POINT: Vec4 = Vec4::new(0.2, 0.35, 0.4, 1.0);

fn matrix_texture(device: &RenderDevice, queue: &RenderQueue, matrix: Mat4) -> Texture {
    // 前两列位于一行末尾，其余两列位于下一行。上传顺序和着色器读取都遵从列主序。
    let offset = FIRST_TEXEL as usize * 16;
    let mut bytes = vec![0; (WIDTH * HEIGHT * 16) as usize];
    for (index, value) in matrix.to_cols_array().into_iter().enumerate() {
        let start = offset + index * 4;
        bytes[start..start + 4].copy_from_slice(&value.to_le_bytes());
    }
    device.create_texture_with_data(queue, &TextureDescriptor {
        label: Some("关节纹理像素探针"),
        size: Extent3d { width: WIDTH, height: HEIGHT, depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: TextureDimension::D2,
        format: TextureFormat::Rgba32Float,
        usage: TextureUsages::COPY_DST | TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    }, TextureDataOrder::LayerMajor, &bytes)
}

fn pixel_shader() -> Shader {
    let source = r#"
@group(0) @binding(0) var current_skin: texture_2d<f32>;
@group(0) @binding(1) var previous_skin: texture_2d<f32>;

struct Output {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
}

@vertex
fn vertex(@builtin(vertex_index) corner: u32, @builtin(instance_index) frame: u32) -> Output {
    let vertices = array(vec2(-1.0, -1.0), vec2(1.0, -1.0), vec2(1.0, 1.0),
        vec2(-1.0, -1.0), vec2(1.0, 1.0), vec2(-1.0, 1.0));
    let local = vertices[corner];
    let joints = vec4<u32>(JOINT_NUMBERu, 0u, 0u, 0u);
    let weights = vec4<f32>(1.0, 0.0, 0.0, 0.0);
    let point = vec4<f32>(0.2, 0.35, 0.4, 1.0);
    var output: Output;
    output.position = vec4(0.5 * local.x + f32(frame) - 0.5, local.y, 0.0, 1.0);
    if frame == 0u {
        output.color = probe_skin_model(current_skin, joints, weights) * point;
    } else {
        output.color = probe_skin_model(previous_skin, joints, weights) * point;
    }
    return output;
}

@fragment
fn fragment(input: Output) -> @location(0) vec4<f32> { return input.color; }
"#.replace("JOINT_NUMBER", &JOINT.to_string());
    Shader::from_wgsl(format!("{MATRIX_LOOKUP}\n{source}"), "matrix_texture_pixels.wgsl")
}

#[test]
#[ignore = "真实 GPU 离屏回归，着色器读取宽关节下标、跨行矩阵及两帧纹理"]
fn matrix_texture_reads_cross_row_joint_above_u16_for_both_frames() {
    let mut app = start_app(Some(matrix_limits()));
    app.update();
    let shader = app.world().resource::<Assets<Shader>>().reserve_handle();
    let world = app.sub_app_mut(RenderApp).world_mut();
    let device = world.resource::<RenderDevice>().clone();
    let queue = world.resource::<RenderQueue>().clone();
    let limits = device.limits();
    assert_eq!(limits.max_storage_buffers_per_shader_stage, 0);
    assert_eq!(limits.max_compute_workgroup_size_x, 0);
    assert!(limits.max_texture_dimension_2d >= HEIGHT);
    assert_eq!((FIRST_TEXEL % WIDTH, (FIRST_TEXEL + 3) % WIDTH), (255, 1));

    // 两组矩阵的列和最终颜色都不同，读到错列、错误页或另一帧时会有明确像素差异。
    let current = Mat4::from_cols_array(&[
        0.15, 0.03, 0.02, 0.05, 0.05, 0.2, 0.04, 0.08,
        0.11, 0.07, 0.21, 0.1, 0.13, 0.3, 0.46, 0.62,
    ]);
    let previous = Mat4::from_cols_array(&[
        0.3, 0.07, 0.05, 0.06, 0.12, 0.15, 0.12, 0.02,
        0.1, 0.15, 0.07, 0.15, 0.52, 0.13, 0.1, 0.24,
    ]);
    let current_texture = matrix_texture(&device, &queue, current);
    let previous_texture = matrix_texture(&device, &queue, previous);
    let current_view = current_texture.create_view(&default());
    let previous_view = previous_texture.create_view(&default());
    let layout = BindGroupLayoutDescriptor::new("关节纹理像素探针", &[0, 1].map(|binding| BindGroupLayoutEntry {
        binding, visibility: ShaderStages::VERTEX, ty: matrix_binding(), count: None,
    }));

    let mut cache = world.resource_mut::<PipelineCache>();
    cache.set_shader(shader.id(), pixel_shader());
    let bind_group = device.create_bind_group("关节纹理像素探针", &cache.get_bind_group_layout(&layout),
        &BindGroupEntries::sequential((&current_view, &previous_view)));
    let pipeline = cache.queue_render_pipeline(RenderPipelineDescriptor {
        label: Some("关节纹理像素探针".into()), layout: vec![layout],
        vertex: VertexState { shader: shader.clone(), entry_point: Some("vertex".into()), ..default() },
        fragment: Some(FragmentState {
            shader, entry_point: Some("fragment".into()), targets: vec![Some(ColorTargetState {
                format: PIXEL_FORMAT, blend: None, write_mask: ColorWrites::ALL,
            })], ..default()
        }), ..default()
    });
    cache.block_on_render_pipeline(pipeline);
    let pipeline = cache.get_render_pipeline(pipeline).expect("矩阵纹理像素管线未能编译");
    let image = device.create_texture(&TextureDescriptor {
        label: Some("关节纹理两帧像素"), size: TARGET, mip_level_count: 1, sample_count: 1,
        dimension: TextureDimension::D2, format: PIXEL_FORMAT,
        usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC, view_formats: &[],
    });
    let image_view = image.create_view(&default());
    let buffer = device.create_buffer(&BufferDescriptor {
        label: Some("关节纹理像素回读"), size: 8, mapped_at_creation: false,
        usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
    });
    let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor::default());
    {
        let attachments = [Some(RenderPassColorAttachment {
            view: &image_view, depth_slice: None, resolve_target: None,
            ops: Operations { load: LoadOp::Clear(default()), store: StoreOp::Store },
        })];
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            color_attachments: &attachments, ..default()
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &*bind_group, &[]);
        pass.draw(0..6, 0..2);
    }
    encoder.copy_texture_to_buffer(image.as_image_copy(), TexelCopyBufferInfo {
        buffer: &buffer, layout: TexelCopyBufferLayout { offset: 0, bytes_per_row: None, rows_per_image: None },
    }, TARGET);
    let submission = queue.submit([encoder.finish()]);
    let (send, receive) = mpsc::sync_channel(1);
    let range = buffer.slice(..);
    range.map_async(MapMode::Read, move |result| { let _ = send.send(result); });
    device.poll(PollType::Wait { submission_index: Some(submission), timeout: Some(Duration::from_secs(10)) }).unwrap();
    receive.recv_timeout(Duration::from_secs(2)).unwrap().unwrap();
    let pixels = {
        let mapped = range.get_mapped_range().expect("关节纹理回读缓冲未获得映射");
        mapped.to_vec()
    };
    buffer.unmap();

    let expected = [current, previous].into_iter().flat_map(|matrix| (matrix * POINT).to_array())
        .map(|value| (255.0 * value).round() as u8).collect::<Vec<_>>();
    assert_eq!(pixels.len(), expected.len());
    assert!(pixels.iter().zip(&expected).all(|(&got, &want)| got.abs_diff(want) <= 1),
        "纹理跨行或帧绑定不正确，实际 {pixels:?}，预期 {expected:?}");
    println!("关节 {JOINT} 的实际 GPU 像素为当前 {:?}、上一帧 {:?}", &pixels[..4], &pixels[4..]);
}
