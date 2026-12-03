//! 地形实刷和预设样块共用的正式地表 GPU 层参数。

use bevy::prelude::*;
use feathrise_environment::terrain_surface::TerrainSurfaceIndexedLayer;
use feathrise_scene_content::SurfacePresetDescriptor;

/// 将作者预设转换成正式着色器的层表记录，切片由当前纹理数组的调用方提供。
pub fn indexed_surface_layer(
    preset: &SurfacePresetDescriptor,
    texture_slice: u32,
) -> TerrainSurfaceIndexedLayer {
    let [r, g, b, a] = preset.base_color_srgba;
    let color = Color::srgba(r, g, b, a).to_linear(); // 纹理乘色和地表混合使用线性空间。
    TerrainSurfaceIndexedLayer {
        base_color: Vec4::new(color.red, color.green, color.blue, color.alpha),
        pbr_and_texture: Vec4::new(
            preset.perceptual_roughness,
            preset.metallic,
            preset.tile_meters,
            texture_slice as f32,
        ),
        normal_height_projection: Vec4::new(
            preset.normal_strength,
            preset.height_blend_strength,
            preset.projection.code() as f32,
            if preset.normal_y_flip { 1.0 } else { 0.0 },
        ),
    }
}
