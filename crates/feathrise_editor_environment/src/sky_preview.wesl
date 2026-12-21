// 环境卡直接读取工程主 Cube。未运行的动态方案按本卡时刻和天气在 GPU 绘制天空，不写入工程资源。
import bevy_ui_render::ui_vertex_output::UiVertexOutput;
import bevy_render::globals::Globals;

@group(0) @binding(1) var<uniform> globals: Globals;
@group(1) @binding(0) var<uniform> atmosphere: vec4<f32>;
@group(1) @binding(1) var<uniform> skybox: vec4<f32>;
@group(1) @binding(2) var sky_texture: texture_cube<f32>;
@group(1) @binding(3) var sky_sampler: sampler;

fn hash(p: vec2<f32>) -> f32 {
    let q = fract(p * vec2(0.1031, 0.1030));
    return fract((q.x + q.y) * (dot(q, q.yx + 33.33) + 1.0));
}

fn noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let t = fract(p);
    let w = t * t * (3.0 - 2.0 * t);
    return mix(mix(hash(i), hash(i + vec2(1.0, 0.0)), w.x),
               mix(hash(i + vec2(0.0, 1.0)), hash(i + vec2(1.0)), w.x), w.y);
}

@fragment
fn fragment(in: UiVertexOutput) -> @location(0) vec4<f32> {
    let aspect = in.size.x / max(in.size.y, 1.0);
    let ray = normalize(vec3((in.uv.x - 0.5) * aspect * 0.92, (0.90 - in.uv.y) * 0.92, -1.0));
    if skybox.x > 0.5 {
        // 与 Bevy Skybox 相同：先逆转作者的 Y 轴旋转，再换成立方体的左手纹理坐标。
        let direction = vec3(skybox.z * ray.x - skybox.y * ray.z, ray.y,
                             -skybox.y * ray.x - skybox.z * ray.z);
        let color = textureSampleLevel(sky_texture, sky_sampler, direction, 0.0).rgb * skybox.w;
        return vec4(color / max(1.0, max(color.r, max(color.g, color.b))), 1.0);
    }

    let day = smoothstep(0.15, 0.85, atmosphere.x);
    let dusk = 1.0 - smoothstep(0.04, 0.27, abs(atmosphere.x - 0.5));
    let height = max(ray.y, 0.0);
    let horizon = mix(mix(vec3(0.022, 0.035, 0.081), vec3(0.69, 0.84, 0.94), day),
                      vec3(0.98, 0.45, 0.20), dusk * 0.85);
    let zenith = mix(vec3(0.004, 0.009, 0.029), vec3(0.055, 0.28, 0.62), day);
    var color = mix(horizon, zenith, pow(clamp(height * 1.6, 0.0, 1.0), 0.64));
    let phase = atmosphere.w * 6.2831853;
    let sun = normalize(vec3(0.8 * sin(phase), -0.9 * cos(phase), -1.0));
    let alignment = max(dot(ray, sun), 0.0);
    color += vec3(1.0, 0.80, 0.48) * (0.2 * pow(alignment, 28.0) + smoothstep(0.9995, 0.9999, alignment));
    let moon = normalize(vec3(-sun.x, -sun.y, -1.0));
    color += vec3(0.58, 0.70, 0.90) * (1.0 - day) * smoothstep(0.9996, 0.99995, dot(ray, moon));

    let uv = ray.xz / (0.18 + height) * 1.3 + vec2(globals.time * 0.013, globals.time * 0.003) * atmosphere.z;
    let cloud = noise(uv) * 0.55 + noise(uv * 2.07 + 7.0) * 0.30 + noise(uv * 4.2 + 15.0) * 0.15;
    let cover = atmosphere.y;
    let body = smoothstep(0.77 - 0.51 * cover, 0.93 - 0.49 * cover, cloud);
    let cloud_color = mix(vec3(0.048, 0.059, 0.092), mix(vec3(0.91, 0.94, 0.95), vec3(0.33, 0.39, 0.46), cover), day);
    color = mix(color, mix(cloud_color, horizon, (1.0 - height) * 0.24), body * smoothstep(0.0, 0.12, height));
    return vec4(color, 1.0);
}
