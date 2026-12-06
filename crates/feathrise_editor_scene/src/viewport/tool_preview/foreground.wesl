// 作者前景由原拾取相机投影，在视口颜色上混合。
@if(DEPTH_MULTISAMPLED) @group(0) @binding(0) var scene_depth: texture_depth_multisampled_2d;
@else @group(0) @binding(0) var scene_depth: texture_depth_2d;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) tint: vec4<f32>,
    // 依次为圆点局部坐标、内圆半径和线性灰阶描边。半径为零时维持普通实心图形。
    @location(1) marker: vec4<f32>,
}

fn marker_visible(center: vec3<f32>) -> bool {
    let size = vec2<i32>(textureDimensions(scene_depth));
    let corner = vec2<i32>(floor(center.xy * vec2<f32>(size) - vec2<f32>(0.5)));
    // 仅覆盖围住圆心的四个像素。圆点保持完整，斜面不会从同一个点的标记中间穿过去。
    // Bevy 使用反向 Z，较近的几何具有更大的深度。相对容差只处理浮点舍入。
    let depth = center.z * 1.0000005;
    for (var y = 0; y < 2; y += 1) {
        for (var x = 0; x < 2; x += 1) {
            let pixel = clamp(corner + vec2<i32>(x, y), vec2<i32>(0), size - vec2<i32>(1));
            @if(DEPTH_MULTISAMPLED) {
                let samples = textureNumSamples(scene_depth);
                for (var sample = 0u; sample < samples; sample += 1u) {
                    if textureLoad(scene_depth, pixel, i32(sample)) <= depth { return true; }
                }
            } @else {
                if textureLoad(scene_depth, pixel, 0) <= depth { return true; }
            }
        }
    }
    return false;
}

@vertex
fn vertex(
    @location(0) position: vec2<f32>,
    @location(1) tint: vec4<f32>,
    @location(2) marker: vec4<f32>,
    @location(3) marker_center: vec3<f32>,
) -> VertexOutput {
    if marker.z > 0.0 && !marker_visible(marker_center) {
        return VertexOutput(vec4<f32>(2.0, 2.0, 0.0, 1.0), tint, marker);
    }
    return VertexOutput(vec4<f32>(position, 0.0, 1.0), tint, marker);
}

@fragment
fn fragment(input: VertexOutput) -> @location(0) vec4<f32> {
    let distance = length(input.marker.xy);
    let edge = max(0.5 * fwidth(distance), 0.001);
    if input.marker.z > 0.0 {
        let coverage = 1.0 - smoothstep(1.0 - 2.0 * edge, 1.0, distance);
        let core = 1.0 - smoothstep(input.marker.z - edge, input.marker.z + edge, distance);
        return vec4<f32>(mix(vec3<f32>(input.marker.w), input.tint.rgb, core), input.tint.a * coverage);
    }
    return input.tint;
}
