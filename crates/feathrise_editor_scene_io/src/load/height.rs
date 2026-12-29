//! 从旧式高度单元 PNG 恢复共享顶点。
use bevy::render::render_resource::TextureFormat;
use feathrise_editor_assets::files::read_source_bytes;
use feathrise_editor_scene_model::io::load::decode_png;
use std::path::Path;

/// 从正式NW/NE/SW/SE RGBA16单元PNG重建共享顶点高度，供贴地和编辑预览复用。
pub(super) fn read_height_vertices_png(
    path: &Path,
    terrain_resolution: [u32; 2],
) -> Result<Vec<u16>, String> {
    let [width, height] = terrain_resolution;
    if width < 2 || height < 2 {
        return Err("地形高度分辨率至少为2×2".to_owned());
    }
    let label = "地形高度单元PNG";
    let image = decode_png(&read_source_bytes(path, label)?, path, label)?;
    let cell_width = width - 1;
    let cell_height = height - 1;
    if image.texture_descriptor.format != TextureFormat::Rgba16Unorm
        || image.texture_descriptor.size.width != cell_width
        || image.texture_descriptor.size.height != cell_height
    {
        return Err(format!(
            "地形高度单元PNG{}必须为{}×{} RGBA16",
            path.display(),
            cell_width,
            cell_height
        ));
    }
    let data = image
        .data
        .as_deref()
        .ok_or_else(|| format!("地形高度单元PNG{}没有CPU像素", path.display()))?;
    let expected = cell_width as usize * cell_height as usize * 8;
    if data.len() != expected {
        return Err(format!(
            "地形高度单元PNG{}解码为{}字节，期望{}字节",
            path.display(),
            data.len(),
            expected
        ));
    }
    let channel = |cell_x: u32, cell_z: u32, index: usize| -> u16 {
        let offset = ((cell_z * cell_width + cell_x) as usize * 8) + index * 2;
        u16::from_ne_bytes([data[offset], data[offset + 1]])
    };
    let mut heights = Vec::with_capacity(width as usize * height as usize);
    for z in 0..height {
        for x in 0..width {
            heights.push(if x < cell_width && z < cell_height {
                channel(x, z, 0)
            } else if z < cell_height {
                channel(cell_width - 1, z, 1)
            } else if x < cell_width {
                channel(x, cell_height - 1, 2)
            } else {
                channel(cell_width - 1, cell_height - 1, 3)
            });
        }
    }
    Ok(heights)
}
