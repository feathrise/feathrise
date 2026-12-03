// 地表工作台的平面示意。一次采样在两轴按世界米数重复，源图保持原尺寸和格式。
import bevy_ui_render::ui_vertex_output::UiVertexOutput;

struct PreviewUniform {
    tint: vec4<f32>,
    repeats: f32,
    grid: u32,
}

@group(1) @binding(0) var<uniform> settings: PreviewUniform;
@group(1) @binding(1) var source: texture_2d<f32>;
@group(1) @binding(2) var source_sampler: sampler;

@fragment
fn fragment(in: UiVertexOutput) -> @location(0) vec4<f32> {
    let world_uv = in.uv * settings.repeats;
    let tile_uv = fract(world_uv);
    // 在重复边缘沿用连续坐标的导数，避免小尺寸纹理沿拼缝选用错误的 Mip。
    let pixel = max(fwidth(world_uv), vec2<f32>(0.000001));
    let surface = textureSampleGrad(source, source_sampler, tile_uv,
        dpdx(world_uv), dpdy(world_uv)) * settings.tint;
    let edge_distance = min(tile_uv, vec2<f32>(1.0) - tile_uv) / pixel;
    let edge = 1.0 - clamp(min(edge_distance.x, edge_distance.y), 0.0, 1.0);
    // 当边界密到不足几个屏幕像素时渐隐，避免格线把源纹理盖住。
    let resolved = 1.0 - smoothstep(0.10, 0.5, max(pixel.x, pixel.y));
    let grid = f32(settings.grid) * edge * resolved * 0.32;
    return vec4<f32>(mix(surface.rgb, vec3<f32>(1.0), grid), surface.a);
}
