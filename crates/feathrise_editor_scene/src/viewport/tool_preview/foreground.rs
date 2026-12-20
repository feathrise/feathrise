//! 在作者相机输出中合成手柄、约束线和可见顶点。坐标仍来自原拾取相机。

use crate::components::SceneEditorCamera;
use crate::viewport::{components::{ViewportCamera, ViewportHost}, placement_move::{MoveAxis, MoveCamera, plane_corners}};
use bevy::{
    asset::{embedded_asset, load_embedded_asset},
    core_pipeline::{Core3dSystems, schedule::Core3d, tonemapping::tonemapping, upscaling::upscaling},
    mesh::VertexBufferLayout,
    prelude::*,
    render::{
        Render, RenderApp, RenderStartup, RenderSystems,
        extract_component::ExtractComponentPlugin,
        extract_resource::{ExtractResource, ExtractResourcePlugin},
        render_resource::*,
        renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery},
        view::{ViewDepthStencilTexture, ViewTarget},
    },
    shader::ShaderDefVal,
};
use feathrise_author_tools::TransformPreview;

#[derive(Clone, Default, Resource, ExtractResource)]
#[extract_app(RenderApp)]
pub(crate) struct Foreground {
    vertices: Vec<[f32; 13]>,
    host: Option<ViewportHost>,
    /// 实窗验收只跟踪指定工具条目的箭头。切帧或清空前景时证据一同失效。
    #[cfg(feature = "validation")]
    pub(crate) move_sample: Option<(usize, u8)>,
}

impl Foreground {
    pub(crate) fn vertex_count(&self) -> usize { self.vertices.len() }

    pub(crate) fn clear(&mut self) {
        self.vertices.clear();
        self.host = None;
        #[cfg(feature = "validation")]
        { self.move_sample = None; }
    }

    /// 本帧的画布坐标只属于一个宿主，不能叠到同时存在的另一个视口。
    pub(crate) fn set_host(&mut self, host: ViewportHost) { self.host = Some(host); }

    pub(crate) fn canvas(&mut self, size: Vec2) -> Canvas<'_> { Canvas { vertices: &mut self.vertices, size } }

    #[cfg(test)]
    pub(crate) fn contains_viewport_guide(&self) -> bool {
        self.vertices.iter().any(|vertex| vertex[0].abs() > 1. || vertex[1].abs() > 1.)
    }
}

/// 所有尺寸使用视口逻辑像素，最终按真实离屏纹理大小投影。
pub(crate) struct Canvas<'a> {
    vertices: &'a mut Vec<[f32; 13]>,
    size: Vec2,
}

impl Canvas<'_> {
    pub(crate) fn point(&self, camera: MoveCamera, world: Vec3) -> Option<Vec2> {
        Some(camera.project(world)? * self.size)
    }

    pub(crate) fn quad_points(&self, camera: MoveCamera, [a, b, c, d]: [Vec3; 4]) -> Option<[Vec2; 4]> {
        Some([self.point(camera, a)?, self.point(camera, b)?, self.point(camera, c)?, self.point(camera, d)?])
    }

    pub(crate) fn triangle(&mut self, points: [Vec2; 3], tint: Color) {
        let [r, g, b, a] = tint.to_linear().to_f32_array();
        self.vertices.extend(points.map(|point| {
            let ndc = (point / self.size) * Vec2::new(2., -2.);
            [ndc.x, ndc.y, r, g, b, a, 0., 0., 0., 0., 0., 0., 0.]
        }));
    }

    pub(crate) fn quad(&mut self, [a, b, c, d]: [Vec2; 4], tint: Color) {
        self.triangle([a, b, c], tint);
        self.triangle([a, c, d], tint);
    }

    /// 圆点始终使用屏幕像素尺寸，深度只在真实顶点所在位置比较。
    pub(crate) fn point_marker(&mut self, camera: MoveCamera, world: Vec3, radius: f32, tint: Color, rim: f32, depth_bias: f32) {
        let clip = camera.clip(world);
        if !clip.is_finite() || clip.w <= 0. { return; }
        let center = clip.truncate() / clip.w;
        if !(0. ..=1.).contains(&center.z) { return; }
        // 颜色和深度都覆盖完整的离屏相机图像，UV 由同一个裁剪坐标得到。
        let uv = center.truncate() * Vec2::new(0.5, -0.5) + Vec2::splat(0.5);
        // 共用 Bevy Gizmo 线框的前置深度，避免同一个顶点的三条边写入深度后遮住圆点。
        // Bevy lines.wesl 在 clip.w / clip.z 中使用这个 epsilon 防止偏移越过近裁面。
        const GIZMO_DEPTH_EPSILON: f32 = 4.88e-4;
        let depth = if depth_bias < 0. && center.z > 0. {
            center.z * (-depth_bias * (center.z.recip() - GIZMO_DEPTH_EPSILON).log2()).exp2()
        } else {
            center.z * (1. - depth_bias)
        };
        let radius_ndc = Vec2::new(2., -2.) * radius / self.size;
        let [r, g, b, a] = tint.to_linear().to_f32_array();
        let core_radius = 1. - 1. / radius;
        let corners = [Vec2::NEG_ONE, Vec2::new(1., -1.), Vec2::ONE, Vec2::new(-1., 1.)];
        self.vertices.extend([0, 1, 2, 0, 2, 3].map(|index| {
            let local = corners[index];
            let ndc = center.truncate() + local * radius_ndc;
            [ndc.x, ndc.y, r, g, b, a, local.x, local.y, core_radius, rim, uv.x, uv.y, depth]
        }));
    }

    pub(crate) fn line(&mut self, start: Vec2, end: Vec2, width: f32, tint: Color) {
        if let Some(offset) = (end - start).perp().try_normalize() {
            let offset = offset * (width * 0.5);
            self.quad([start + offset, end + offset, end - offset, start - offset], tint);
        }
    }

    pub(crate) fn plane(&mut self, corners: [Vec2; 4], tint: Color) {
        self.quad(corners, tint.with_alpha(tint.alpha() * 0.5));
        for i in 0..4 { self.line(corners[i], corners[(i + 1) % 4], 1., tint); }
    }

    pub(crate) fn world_line(&mut self, camera: MoveCamera, start: Vec3, end: Vec3, width: f32, tint: Color) {
        if let Some((start, end)) = self.point(camera, start).zip(self.point(camera, end)) {
            self.line(start, end, width, tint);
        }
    }

    pub(crate) fn radial_scale_guide(&mut self, center: Vec2, pointer: Vec2, radius: f32) {
        let ray = pointer - center;
        let Some(direction) = ray.try_normalize() else { return; };
        let side = direction.perp() * 4.0;
        let outline = Color::srgb_u8(24, 24, 24);
        let dash_start = radius + 3.0;
        let dash_end = ray.length() - 12.0;
        // 一次仅有一条拖动线。普通视口保留短节奏，高分屏或移出视口时也只提交有界的线段。
        const MAX_DASHES: usize = 256;
        let period = 9.0_f32.max((dash_end - dash_start) / MAX_DASHES as f32);
        for index in 0..MAX_DASHES {
            let start = dash_start + index as f32 * period;
            if start >= dash_end { break; }
            let a = center + direction * start;
            let b = center + direction * (start + 5.0).min(dash_end);
            self.line(a, b, 3.0, outline);
            self.line(a, b, 1.0, Color::WHITE);
        }
        let inner = pointer - direction * 10.0;
        let outer = pointer + direction * 10.0;
        for (tint, width) in [(outline, 4.0), (Color::WHITE, 2.0)] {
            self.line(inner, outer, width, tint);
            for (tip, base) in [(inner, inner + direction * 5.0), (outer, outer - direction * 5.0)] {
                self.line(base + side, tip, width, tint);
                self.line(base - side, tip, width, tint);
            }
        }
    }

    pub(crate) fn guide(&mut self, camera: MoveCamera, origin: Vec3, axis: Vec3, length: f32, tint: Color) {
        let Some(start) = self.point(camera, origin) else { return; };
        let Some(end) = self.point(camera, origin + axis * length)
            .or_else(|| self.point(camera, origin - axis * length)) else { return; };
        let projected = end - start;
        if projected.length_squared() <= 1. { return; } // 端视轴不到一个逻辑像素，避免把浮点误差放大成斜线。
        // 透视投影的世界直线仍为屏幕直线，延伸到视口之外后由裁剪器收口。
        let span = projected.normalize() * (self.size.length() + start.length());
        self.line(start - span, start + span, 2., tint);
    }
}

pub(super) fn draw_scale_center(foreground: &mut Foreground, camera: MoveCamera, handle: &TransformPreview) {
    let TransformPreview::Scale { origin, right, up, half_size, color, .. } = *handle else { return; };
    let mut canvas = foreground.canvas(camera.size * camera.inverse_scale);
    let tint = LinearRgba::from_f32_array(color).into();
    feathrise_editor_animation_model::gizmo::scale::center_segments(origin.into(), Vec3::from_array(right) * half_size,
        Vec3::from_array(up) * half_size, |a, b| canvas.world_line(camera, a, b, 2., tint));
}

pub(super) fn draw_move(foreground: &mut Foreground, camera: MoveCamera, handle: &TransformPreview, _item: usize) {
    let TransformPreview::Move {
        origin, length, axes, active_axes, plane, plane_active, plane_cross,
        plane_color, color_active, axis_colors, anchor, marker_radius, ..
    } = *handle else { return; };
    let origin = Vec3::from_array(origin);
    let mut canvas = foreground.canvas(camera.size * camera.inverse_scale);
    let active = Color::from(LinearRgba::from_f32_array(color_active));
    #[cfg(feature = "validation")]
    let mut drawn = 0;
    for axis in MoveAxis::ALL {
        let bit = 1 << axis.index();
        if axes & bit == 0 { continue; }
        let Some(arrow) = feathrise_editor_animation_model::gizmo::MoveArrow::new(*camera, origin, axis, length) else { continue; };
        let [start, tip, left, right] = arrow.screen;
        let tint = if active_axes & bit != 0 { active } else { LinearRgba::from_f32_array(axis_colors[axis.index()]).into() };
        // 对象、网格与动画共用实心箭头，工程 3D 仍通过同一语义包读取姿态。
        #[cfg(feature = "validation")]
        let first = canvas.vertices.len();
        canvas.line(start, (left + right) * 0.5, 2., tint);
        canvas.triangle([tip, left, right], tint);
        // 轴杆的两个三角形和箭头的一个三角形必须同时生成。端视退化、平面和辅助线均不计入。
        #[cfg(feature = "validation")]
        if canvas.vertices.len() == first + 9 { drawn |= bit; }
    }
    if plane && let Some(corners) = camera.project_quad(plane_corners(origin, length)) {
        let tint = if plane_active { active } else { LinearRgba::from_f32_array(plane_color).into() };
        canvas.plane(corners, tint);
        if plane_cross {
            canvas.line(corners[0], corners[2], 1., tint);
            canvas.line(corners[1], corners[3], 1., tint);
        }
    }
    if let Some(anchor) = anchor { canvas.world_line(camera, anchor.into(), origin, 2., active); }
    if let Some(radius) = marker_radius {
        let circle = |index: u32| {
            let angle = index as f32 / 16. * std::f32::consts::TAU;
            origin + Vec3::new(angle.cos(), 0., angle.sin()) * radius
        };
        for i in 0..16 { canvas.world_line(camera, circle(i), circle(i + 1), 2., active); }
    }
    #[cfg(feature = "validation")]
    if let Some((item, axes)) = &mut foreground.move_sample && *item == _item { *axes = drawn; }
}

pub(super) fn install(app: &mut App) {
    app.init_resource::<Foreground>();
    if app.get_sub_app(RenderApp).is_none() { return; }
    embedded_asset!(app, "foreground.wesl");
    app.add_plugins((ExtractResourcePlugin::<Foreground>::default(), ExtractComponentPlugin::<SceneEditorCamera>::default(),
        ExtractComponentPlugin::<ViewportCamera>::default()));
    app.add_systems(PostUpdate, enable_marker_depth);
    app.sub_app_mut(RenderApp)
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

#[derive(Resource)]
struct ForegroundPipeline {
    shader: Handle<Shader>,
    depth_layouts: [BindGroupLayoutDescriptor; 2],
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

#[derive(Resource)]
struct ForegroundBuffer(RawBufferVec<[f32; 13]>);

#[cfg(test)]
#[path = "foreground_tests.rs"]
mod tests;

fn prepare(frame: Res<Foreground>, mut buffer: ResMut<ForegroundBuffer>, device: Res<RenderDevice>, queue: Res<RenderQueue>) {
    if !frame.is_changed() { return; }
    buffer.0.clear();
    // 只上传本帧前景投影。没有地形、对象遍历或临时网格资产。
    for vertex in &frame.vertices { buffer.0.push(*vertex); }
    buffer.0.write_buffer(&device, &queue);
}

fn draw(
    view: ViewQuery<(&ViewTarget, &ViewDepthStencilTexture, Option<&ViewportCamera>), Or<(With<SceneEditorCamera>, With<ViewportCamera>)>>,
    frame: Res<Foreground>,
    buffer: Res<ForegroundBuffer>,
    pipeline: Res<ForegroundPipeline>,
    mut variants: ResMut<SpecializedRenderPipelines<ForegroundPipeline>>,
    cache: Res<PipelineCache>,
    mut depth_binding: Local<Option<(TextureId, BindGroup)>>,
    mut context: RenderContext,
) {
    if buffer.0.len() == 0 { return; }
    let (target, depth, owner) = view.into_inner();
    if owner.map_or(ViewportHost::Scene, |owner| owner.0) != frame.host.unwrap_or(ViewportHost::Scene) { return; }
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
