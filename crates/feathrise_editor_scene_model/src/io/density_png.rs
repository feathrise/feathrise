//! 快照和正式保存共用数值 PNG 编码，避免两个出口产生不同的密度。
use image::ImageEncoder; // Rust原生PNG编码，不调用Python或外部编辑器。

/// 编码为灰度外观的RGB8 PNG；三个颜色通道一致，Windows画图等工具可直接查看和继续编辑。
pub fn encode_density_png(density: &[u8], resolution: [u32; 2]) -> Result<Vec<u8>, String> {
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
