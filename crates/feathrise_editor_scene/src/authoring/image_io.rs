//! 现有场景PNG数值作者源的解码与编码。
//!
//! 【功能设计】旧场景继续直接编辑既有PNG；新场景仍可使用R8+KTX2。两条输入格式只在IO边界
//! 归一成内存R8，笔刷、撤销、预览和正式运行时不复制第二套逻辑。

use std::path::Path; // 扩展名只决定作者容器，不参与密度语义。

use feathrise_editor_scene_model::io::load::decode_png;
use bevy::render::render_resource::TextureFormat; // 明确校验RGBA8植被密度。
use image::ImageEncoder; // Rust原生PNG编码，不调用Python或外部编辑器。

/// 判断作者源是否是可直接绘制的PNG。
pub(super) fn is_png_path(path: &Path) -> bool {
    path.extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| value.eq_ignore_ascii_case("png"))
}

/// 把RGB/RGBA密度PNG的红通道读成编辑器统一R8草稿。
pub(super) fn read_density_png(path: &Path, resolution: [u32; 2]) -> Result<Vec<u8>, String> {
    let image = decode_png(path, "植被密度PNG")?;
    if image.texture_descriptor.format != TextureFormat::Rgba8Unorm
        || image.texture_descriptor.size.width != resolution[0]
        || image.texture_descriptor.size.height != resolution[1]
        || image.texture_descriptor.size.depth_or_array_layers != 1
    {
        return Err(format!(
            "植被密度PNG{}不是声明尺寸的线性8位RGB/RGBA图",
            path.display()
        ));
    }
    let pixels = image
        .data
        .as_deref()
        .ok_or_else(|| format!("植被密度PNG{}没有CPU像素", path.display()))?;
    let expected = resolution[0] as usize * resolution[1] as usize * 4;
    if pixels.len() != expected {
        return Err(format!(
            "植被密度PNG{}解码为{}字节，期望{}字节",
            path.display(),
            pixels.len(),
            expected
        ));
    }
    Ok(pixels.chunks_exact(4).map(|pixel| pixel[0]).collect())
}

/// 编码为灰度外观的RGB8 PNG；三个颜色通道一致，Windows画图等工具可直接查看和继续编辑。
pub(crate) fn encode_density_png(density: &[u8], resolution: [u32; 2]) -> Result<Vec<u8>, String> {
    let expected = resolution[0] as usize * resolution[1] as usize;
    if density.len() != expected {
        return Err(format!(
            "密度R8为{}字节，声明尺寸需要{}字节",
            density.len(),
            expected
        ));
    }
    let mut rgb = Vec::with_capacity(expected * 3);
    for &value in density {
        rgb.extend_from_slice(&[value, value, value]);
    }
    let mut encoded = Vec::new();
    image::codecs::png::PngEncoder::new(&mut encoded)
        .write_image(
            &rgb,
            resolution[0],
            resolution[1],
            image::ExtendedColorType::Rgb8,
        )
        .map_err(|error| format!("编码植被密度PNG失败：{error}"))?;
    Ok(encoded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::{asset::RenderAssetUsages, image::{CompressedImageFormats, ImageSampler, ImageType}, prelude::Image};

    #[test]
    fn density_png_round_trip_keeps_r8_values() {
        let encoded = encode_density_png(&[0, 32, 128, 255], [2, 2]).unwrap();
        let image = Image::from_buffer(
            &encoded,
            ImageType::Extension("png"),
            CompressedImageFormats::NONE,
            false,
            ImageSampler::nearest(),
            RenderAssetUsages::MAIN_WORLD,
        )
        .unwrap();
        let red = image
            .data
            .unwrap()
            .chunks_exact(4)
            .map(|pixel| pixel[0])
            .collect::<Vec<_>>();
        assert_eq!(red, [0, 32, 128, 255]);
    }
}
