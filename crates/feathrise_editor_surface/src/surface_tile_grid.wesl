// 地表样块的可选水平平铺边界。地表 PBR 由下方的正式地表材质绘制。
import bevy_pbr::render::forward_io::VertexOutput;

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var<uniform> tile_meters: f32;

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    let tiles = in.world_position.xz / max(tile_meters, 0.01);
    let uv = fract(tiles);
    let pixel = max(fwidth(tiles), vec2<f32>(0.000001));
    let distance = min(uv, vec2<f32>(1.0) - uv) / pixel;
    let edge = 1.0 - clamp(min(distance.x, distance.y), 0.0, 1.0);
    // 密到不足几个像素时渐隐，避免格线盖住贴图。
    let resolved = 1.0 - smoothstep(0.10, 0.5, max(pixel.x, pixel.y));
    return vec4<f32>(1.0, 1.0, 1.0, edge * resolved * 0.55);
}
