//! 资产预览和地表平铺示意共用的二维图像采样检查。

use bevy::{
    asset::RenderAssetUsages,
    image::ImageSampler,
    prelude::{Image, Vec2},
    render::render_resource::{TextureDimension, TextureSampleType, TextureUsages, TextureViewDimension},
};

/// 同时检查视图和采样器，避免把整数、深度或数组纹理绑定到普通颜色材质。
pub fn sample_compatible(image: &Image) -> bool {
    let descriptor = &image.texture_descriptor;
    let view = image.texture_view_descriptor.as_ref();
    let format = view.and_then(|view| view.format).unwrap_or(descriptor.format);
    let comparison = matches!(&image.sampler, ImageSampler::Descriptor(sampler) if sampler.compare.is_some());
    flat_size(image).is_ok()
        && !comparison
        && image.asset_usage.contains(RenderAssetUsages::RENDER_WORLD)
        && descriptor.usage.contains(TextureUsages::TEXTURE_BINDING)
        && format.sample_type(view.map(|view| view.aspect), None)
            == Some(TextureSampleType::Float { filterable: true })
}

pub fn flat_size(image: &Image) -> Result<Vec2, String> {
    let descriptor = &image.texture_descriptor;
    let view = image.texture_view_descriptor.as_ref();
    if descriptor.dimension != TextureDimension::D2
        || descriptor.size.depth_or_array_layers != 1
        || !matches!(view.and_then(|view| view.dimension), None | Some(TextureViewDimension::D2))
        || view.is_some_and(|view| view.base_array_layer != 0 || view.array_layer_count.is_some_and(|layers| layers != 1))
        || descriptor.sample_count != 1
        || descriptor.size.width == 0
        || descriptor.size.height == 0
    {
        return Err(format!(
            "{:?} · Cube、数组或多重采样纹理不能作为普通二维图片预览",
            descriptor.format
        ));
    }
    Ok(Vec2::new(descriptor.size.width as f32, descriptor.size.height as f32))
}
