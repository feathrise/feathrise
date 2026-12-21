//! 轻量创建规格。输入预检和后台构造共用同一精度、范围与拓扑约束。
use feathrise_scene_content::{SceneTerrainKind, SparseHeightSpec};

// 添加网格公共输入从0.125m起；既有体素源文件仍保留自身0.010m格式下限。
pub const MIN_SPACING: f32 = 0.125;
pub const MAX_SPACING: f32 = 1_000_000.0;

pub struct CreationSpec {
    pub min: [f32; 2],
    pub max: [f32; 2],
    pub resolution: [u32; 2],
}

/// Clipmap按米制保存高度，不再把隐藏的旧高度域记忆当成创建规格或后端限制。
pub fn normalized(kind: SceneTerrainKind, mut values: [f32; 8]) -> [f32; 8] {
    if kind == SceneTerrainKind::SparseClipmap { values[4] = 16.0; }
    values
}

/// 仅计算标量和格式容量，不构建Mesh、作者块或碰撞布局，可供输入帧即时判定。
pub fn validate(kind: SceneTerrainKind, values: &[f32; 8]) -> Result<CreationSpec, String> {
    let normalized = normalized(kind, *values);
    let values = &normalized;
    if values[..7].iter().any(|value| !value.is_finite())
        || values[3..6].iter().any(|value| *value <= 0.0)
    {
        return Err("创建网格的位置和尺寸必须有限，尺寸必须大于零".into());
    }
    let min = [-values[3] * 0.5, -values[5] * 0.5];
    let max = [values[3] * 0.5, values[5] * 0.5];
    // 导入GLB沿用原资产几何；未使用的生成格距不得成为导入门槛。
    if kind == SceneTerrainKind::Gltf {
        return Ok(CreationSpec {
            min,
            max,
            resolution: [0, 0],
        });
    }
    if !values[7].is_finite() || values[7] <= 0.0 {
        return Err("源格距必须有限且大于零".into());
    }
    let cells = [values[3], values[5]].map(|extent| (extent / values[7]).ceil());
    if cells
        .iter()
        .any(|count| !count.is_finite() || *count >= u32::MAX as f32)
    {
        return Err("网格源分辨率超过安全整数范围".into());
    }
    let mut resolution = cells.map(|count| count as u32 + 1);
    match kind {
        SceneTerrainKind::SparseClipmap => {
            let spec = SparseHeightSpec::new(min, max, values[7], -values[4] * 0.5, values[4])?;
            resolution = spec.cells.map(|count| count as u32 + 1);
            // 清单按两轴格点数恢复同一拓扑；不整除边长的实际格距可略低于作者请求下限。
            let restored = SparseHeightSpec::from_resolution(
                min,
                max,
                resolution,
                -values[4] * 0.5,
                values[4],
            )?;
            if restored.cells.map(|count| count as u32 + 1) != resolution {
                return Err("Clipmap两轴分辨率与源范围、格距不一致".into());
            }
        }
        SceneTerrainKind::Voxel => {
            if !(0.01..=0.5).contains(&values[7]) {
                return Err("体素源格距必须在 0.010 至 0.500 米之间".into());
            }
            if min
                .into_iter()
                .chain(max)
                .chain([-values[4], 0.0])
                .any(|coordinate| (coordinate / values[7]).abs() > 32_000_000.0)
            {
                return Err("体素源坐标超出安全整数格点范围".into());
            }
        }
        _ => return Err("添加操作只接受高度地形或体素地形".into()),
    }
    Ok(CreationSpec {
        min,
        max,
        resolution,
    })
}

/// 公共添加入口只呈现实际可输入的范围；后端格式仍可读取既有厘米格距作者源。
pub fn validate_input(kind: SceneTerrainKind, values: &[f32; 8]) -> Result<CreationSpec, String> {
    if kind != SceneTerrainKind::Gltf {
        if !values[7].is_finite() || !(MIN_SPACING..=MAX_SPACING).contains(&values[7]) {
            return Err("本入口源格距必须从 0.125 米起，且不超过 1000000 米".into());
        }
        if kind == SceneTerrainKind::Voxel && values[7] > 0.5 {
            return Err("本入口体素源格距必须在 0.125 至 0.500 米之间".into());
        }
    }
    validate(kind, values)
}
