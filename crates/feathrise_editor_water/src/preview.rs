//! 静水预设样品的细分网格与岸带权重。仅在场景的原异步构建任务中创建。

use bevy::{mesh::MeshBuilder, prelude::*};
use feathrise_editor_water_model::{PREVIEW_LENGTH_METERS, PREVIEW_WIDTH_METERS};

/// 构造固定米制细分水面；顶点色是正式水Shader的波谷与岸带输入契约。
pub(super) fn build_preview_water_mesh() -> Mesh {
    let mut mesh = Plane3d::default()
        .mesh()
        .size(PREVIEW_WIDTH_METERS, PREVIEW_LENGTH_METERS)
        .subdivisions_x(100) // 保持约零点一米的横向细分，避免放大后GPU波浪形成粗折面。
        .subdivisions_z(500) // 保持约零点一米的纵向细分，使五十米长轴仍连续起伏。
        .build();
    // 和正式水面一样，用顶点 alpha 表示岸带权重。距两侧河岸一米内逐渐恢复完整波幅。
    let Some(bevy::mesh::VertexAttributeValues::Float32x3(positions)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION)
    else { unreachable!("平面网格必须提供三维顶点坐标") };
    let colors: Vec<_> = positions.iter().map(|p| {
        let shore_weight = (PREVIEW_WIDTH_METERS * 0.5 - p[0].abs()).clamp(0.0, 1.0);
        [1.0, 1.0, 1.0, shore_weight]
    }).collect();
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::mesh::VertexAttributeValues;

    #[test]
    fn sample_mesh_is_exactly_ten_by_fifty_meters_and_has_vertex_colors() {
        let mesh = build_preview_water_mesh(); // 使用运行时同一网格入口。
        let Some(VertexAttributeValues::Float32x3(positions)) =
            mesh.attribute(Mesh::ATTRIBUTE_POSITION)
        else {
            panic!("样品水面必须使用Float32x3位置"); // 正式水Shader依赖三维位置。
        };
        let min_x = positions
            .iter()
            .map(|position| position[0])
            .fold(f32::INFINITY, f32::min); // 求真实X下界。
        let max_x = positions
            .iter()
            .map(|position| position[0])
            .fold(f32::NEG_INFINITY, f32::max); // 求真实X上界。
        let min_z = positions
            .iter()
            .map(|position| position[2])
            .fold(f32::INFINITY, f32::min); // 求真实Z下界。
        let max_z = positions
            .iter()
            .map(|position| position[2])
            .fold(f32::NEG_INFINITY, f32::max); // 求真实Z上界。
        assert_eq!((min_x, max_x), (-5.0, 5.0)); // X轴严格覆盖十米真实河宽。
        assert_eq!((min_z, max_z), (-25.0, 25.0)); // Z轴严格覆盖五十米真实河长。

        let Some(VertexAttributeValues::Float32x4(colors)) = mesh.attribute(Mesh::ATTRIBUTE_COLOR)
        else {
            panic!("样品水面必须提供Float32x4顶点色"); // 水Shader读取岸带与波谷权重。
        };
        assert_eq!(colors.len(), positions.len()); // 每个顶点都有完整颜色输入。
        assert!(colors.iter().any(|c| c[3] == 0.0)); // 岸边不再保留整幅波浪。
        assert!(colors.iter().any(|c| c[3] > 0.0 && c[3] < 1.0));
        assert!(colors.iter().zip(positions).all(|(c, p)|
            c[..3] == [1.0; 3] && (c[3] - (5.0 - p[0].abs()).clamp(0.0, 1.0)).abs() < 1e-5));
    }
}
