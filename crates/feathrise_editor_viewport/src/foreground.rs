//! 在作者相机输出中合成手柄、约束线和可见顶点。坐标仍来自原拾取相机。

use super::resources::{ForegroundBuffer, ForegroundPipeline};
use bevy::{
    asset::{embedded_asset, load_embedded_asset},
    core_pipeline::{Core3dSystems, schedule::Core3d, tonemapping::tonemapping, upscaling::upscaling},
    mesh::VertexBufferLayout,
    prelude::*,
    render::{
        Render, RenderApp, RenderStartup, RenderSystems,
        extract_component::ExtractComponentPlugin,
        render_resource::*,
        renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery},
        view::{ViewDepthStencilTexture, ViewTarget},
    },
    shader::ShaderDefVal,
};
use feathrise_editor_core::viewport::{ExtractedForeground, SceneEditorCamera, ViewportCamera, ViewportHost};

pub(super) fn install(app: &mut App) {
    if app.get_sub_app(RenderApp).is_none() { return; }
    embedded_asset!(app, "foreground.wesl");
    app.add_plugins((ExtractComponentPlugin::<SceneEditorCamera>::default(),
        ExtractComponentPlugin::<ViewportCamera>::default()));
    app.add_systems(PostUpdate, enable_marker_depth);
    app.sub_app_mut(RenderApp)
        .init_resource::<ExtractedForeground>()
        .init_resource::<SpecializedRenderPipelines<ForegroundPipeline>>()
        .add_systems(RenderStartup, init_pipeline)
        .add_systems(Render, prepare.in_set(RenderSystems::PrepareResources))
        // 色调映射后合成。圆点读取真实深度，工具手柄仍显示在前景。
        .add_systems(Core3d, draw.in_set(Core3dSystems::PostProcess).after(tonemapping).before(upscaling));
}

fn enable_marker_depth(mut cameras: Query<
    &mut Camera3d,
    Or<(With<SceneEditorCamera>, With<ViewportCamera>)>,
>) {
    for mut camera in &mut cameras {
        let usages = TextureUsages::from(camera.depth_texture_usages);
        // 复用作者相机的主深度纹理，不另外绘制或拷贝深度。
        if !usages.contains(TextureUsages::TEXTURE_BINDING) {
            camera.depth_texture_usages = (usages | TextureUsages::TEXTURE_BINDING).into();
        }
    }
}

fn init_pipeline(mut commands: Commands, assets: Res<AssetServer>) {
    use binding_types::{texture_depth_2d, texture_depth_2d_multisampled};
    commands.insert_resource(ForegroundPipeline {
        shader: load_embedded_asset!(assets.as_ref(), "foreground.wesl"),
        depth_layouts: [
            BindGroupLayoutDescriptor::new("editor_marker_depth",
                &BindGroupLayoutEntries::single(ShaderStages::VERTEX, texture_depth_2d())),
            BindGroupLayoutDescriptor::new("editor_marker_depth_multisampled",
                &BindGroupLayoutEntries::single(ShaderStages::VERTEX, texture_depth_2d_multisampled())),
        ],
    });
    commands.insert_resource(ForegroundBuffer(RawBufferVec::new(BufferUsages::VERTEX)));
}

impl SpecializedRenderPipeline for ForegroundPipeline {
    type Key = (TextureFormat, bool);

    fn specialize(&self, (format, multisampled): Self::Key) -> RenderPipelineDescriptor {
        let shader_defs = vec![ShaderDefVal::Bool("DEPTH_MULTISAMPLED".into(), multisampled)];
        RenderPipelineDescriptor {
            label: Some("editor_transform_foreground".into()),
            layout: vec![self.depth_layouts[usize::from(multisampled)].clone()],
            vertex: VertexState {
                shader: self.shader.clone(), entry_point: Some("vertex".into()),
                shader_defs: shader_defs.clone(),
                buffers: vec![VertexBufferLayout::from_vertex_formats(VertexStepMode::Vertex,
                    vec![VertexFormat::Float32x2, VertexFormat::Float32x4, VertexFormat::Float32x4, VertexFormat::Float32x3])],
                ..default()
            },
            fragment: Some(FragmentState {
                shader: self.shader.clone(), entry_point: Some("fragment".into()),
                shader_defs,
                targets: vec![Some(ColorTargetState {
                    format, blend: Some(BlendState::ALPHA_BLENDING), write_mask: ColorWrites::ALL,
                })],
                ..default()
            }),
            ..default()
        }
    }
}

fn prepare(frame: Res<ExtractedForeground>, mut buffer: ResMut<ForegroundBuffer>, device: Res<RenderDevice>, queue: Res<RenderQueue>) {
    if !frame.is_changed() { return; }
    buffer.0.clear();
    // 只上传本帧前景投影。没有地形、对象遍历或临时网格资产。
    for vertex in &frame.vertices { buffer.0.push(*vertex); }
    buffer.0.write_buffer(&device, &queue);
}

fn draw(
    view: ViewQuery<(&ViewTarget, &ViewDepthStencilTexture, Option<&ViewportCamera>), Or<(With<SceneEditorCamera>, With<ViewportCamera>)>>,
    frame: Res<ExtractedForeground>,
    buffer: Res<ForegroundBuffer>,
    pipeline: Res<ForegroundPipeline>,
    mut variants: ResMut<SpecializedRenderPipelines<ForegroundPipeline>>,
    cache: Res<PipelineCache>,
    mut depth_binding: Local<Option<(TextureId, BindGroup)>>,
    mut context: RenderContext,
) {
    if buffer.0.len() == 0 { return; }
    let (target, depth, owner) = view.into_inner();
    if owner.map_or(ViewportHost::Scene, |owner| owner.0) != frame.host { return; }
    let multisampled = depth.texture().sample_count() > 1;
    let key = (target.main_texture_format(), multisampled);
    let pipeline_id = variants.specialize(&cache, &pipeline, key);
    let (Some(render_pipeline), Some(vertices)) = (cache.get_render_pipeline(pipeline_id), buffer.0.buffer()) else { return; };
    let texture_id = depth.texture().id();
    // 按底层纹理身份缓存。中途换尺寸或切换 MSAA 时重新绑定。
    if depth_binding.as_ref().is_none_or(|(id, _)| *id != texture_id) {
        let Some(depth_view) = depth.attachment.depth_stencil_views().depth_only_view() else { return; };
        let layout = cache.get_bind_group_layout(&pipeline.depth_layouts[usize::from(multisampled)]);
        let group = context.render_device().create_bind_group("editor_marker_depth", &layout,
            &BindGroupEntries::sequential((depth_view,)));
        *depth_binding = Some((texture_id, group));
    }
    let Some((_, group)) = depth_binding.as_ref() else { return; };
    let attachments = [Some(target.get_unsampled_color_attachment())];
    let mut pass = context.begin_tracked_render_pass(RenderPassDescriptor {
        label: Some("editor_transform_foreground"),
        color_attachments: &attachments,
        ..default()
    });
    pass.set_render_pipeline(render_pipeline);
    pass.set_bind_group(0, group, &[]);
    pass.set_vertex_buffer(0, vertices.slice(..));
    pass.draw(0..buffer.0.len() as u32, 0..1);
}
