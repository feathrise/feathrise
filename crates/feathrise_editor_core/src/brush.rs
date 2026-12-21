//! 地表、植被和水域笔刷共用的世界范围相交与离散网格裁剪。

use bevy::prelude::Vec3;

pub const MAX_INTERPOLATED_DABS_PER_FRAME: u32 = 32; // 极端鼠标跳跃仍保持有界，不让一帧复制无界笔刷工作。

pub fn interpolated_dab_count(from: Vec3, to: Vec3, radius: f32) -> u32 {
    brush_path_dab_count(from, to, radius).min(MAX_INTERPOLATED_DABS_PER_FRAME as usize) as u32
}

/// 共用圆刷轨迹采样距离；后台点位散布消费完整路径，不继承R8每帧工作预算。
pub fn brush_path_dab_count(from: Vec3, to: Vec3, radius: f32) -> usize {
    // 小半径也按刷宽补点；0.25米下限会让0.1米细刷自身断成圆斑。毫厘托底仅防非法零半径除零。
    feathrise_author_tools::brush_path_dab_count(from.distance(to), radius)
}

/// 一次笔刷换算后的离散包围盒与世界步长；具名字段避免调用侧依赖长元组顺序。
#[derive(Clone, Copy)]
pub struct BrushBounds {
    pub min_x: i32,
    pub max_x: i32,
    pub min_z: i32,
    pub max_z: i32,
    pub step_x: f32,
    pub step_z: f32,
    pub center_x: f32,
    pub center_z: f32,
}

/// 判断世界X/Z中的圆形笔刷是否与场景矩形相交；圆心允许位于场景外。
///
/// 【功能设计】视口、地表、植被、地形和水域必须共用同一条边缘契约：只要可见圆仍覆盖
/// 场景的一部分，就裁剪到场景内继续绘制；圆与矩形完全分离时才拒绝本次dab。
pub fn brush_overlaps_world_bounds(
    world: Vec3,
    radius: f32,
    world_min: [f32; 2],
    world_max: [f32; 2],
) -> bool {
    if !world.x.is_finite()
        || !world.z.is_finite()
        || !radius.is_finite()
        || radius <= 0.0
        || !world_min.iter().all(|value| value.is_finite())
        || !world_max.iter().all(|value| value.is_finite())
        || world_min[0] >= world_max[0]
        || world_min[1] >= world_max[1]
    {
        return false; // 坏范围、非有限圆心和空半径不得进入坐标夹紧或像素索引。
    }
    let nearest_x = world.x.clamp(world_min[0], world_max[0]); // 场景矩形上距圆心最近点的X。
    let nearest_z = world.z.clamp(world_min[1], world_max[1]); // 场景矩形上距圆心最近点的Z。
    let dx = world.x - nearest_x; // 圆心在矩形轴投影内时该轴距离为零。
    let dz = world.z - nearest_z; // 角部越界时两个轴距离共同参与精确圆角判定。
    dx * dx + dz * dz <= radius * radius // 最近点位于圆内或圆周上即存在几何交集。
}

/// 保留亚格圆心，返回裁剪后的闭区间索引和真实世界步长。
pub fn brush_bounds(
    world: Vec3,
    radius: f32,
    resolution: [u32; 2],
    world_min: [f32; 2],
    world_max: [f32; 2],
) -> Option<BrushBounds> {
    if resolution[0] < 2
        || resolution[1] < 2
        || !brush_overlaps_world_bounds(world, radius, world_min, world_max)
    {
        return None;
    }
    let step_x = (world_max[0] - world_min[0]) / (resolution[0] - 1) as f32;
    let step_z = (world_max[1] - world_min[1]) / (resolution[1] - 1) as f32;
    if !step_x.is_finite() || !step_z.is_finite() || step_x <= 0.0 || step_z <= 0.0 {
        return None; // 非法世界跨度不能换算到规则作者网格。
    }
    let center_x = (world.x - world_min[0]) / step_x; // 保留亚格圆心，避免绘制位置吸附到最近纹素。
    let center_z = (world.z - world_min[1]) / step_z; // Z轴同样保留连续网格坐标。
    let min_x = (center_x - radius / step_x).floor().max(0.0) as i32;
    let max_x = (center_x + radius / step_x)
        .ceil()
        .min(resolution[0] as f32 - 1.0) as i32;
    let min_z = (center_z - radius / step_z).floor().max(0.0) as i32;
    let max_z = (center_z + radius / step_z)
        .ceil()
        .min(resolution[1] as f32 - 1.0) as i32;
    if min_x > max_x || min_z > max_z {
        return None; // 连续圆虽接近场景，但没有可访问的离散样本时保持零修改。
    }
    Some(BrushBounds {
        min_x,
        max_x,
        min_z,
        max_z,
        step_x,
        step_z,
        center_x,
        center_z,
    })
}
