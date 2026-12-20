//! 地表索引/权重与植被R8局部笔刷；植被层只能引用已登记正式profile。

use feathrise_editor_surface_model::layers::BrushBounds;
use std::collections::BTreeMap; // 单笔划只保存首次触及字节。

use super::resources::ByteChange; // 原局部差分算法继续供地表、植被与水域共用。
mod surface_brush; // 地表共享写侧等待、输入采样与历史收口单独维护。
use crate::components::SceneEditorViewport;
use bevy::prelude::*; // 输入、时间、ECS资源和世界坐标。
use bevy::ui::RelativeCursorPosition; // 引入地表作者层事务所需类型和纯助手。
pub(crate) use surface_brush::apply_surface_brush; // 保持原插件注册路径和四槽笔刷算法边界。 // 左键只在中央编辑视口内绘制。

pub(super) const PAINT_RESPONSE_PER_SECOND: f32 = 4.0;
/// 返回首次刷印与持续曝光；后台只能累加曝光，不能把已饱和的中心强度乘到笔刷边缘。
pub(super) fn vegetation_paint_exposure(
    strength: f32,
    delta_seconds: f32,
    starting: bool,
) -> (f32, f32) {
    if starting {
        (strength.clamp(0.0, 1.0), 0.0)
    } else {
        (
            0.0,
            strength.max(0.0) * delta_seconds.clamp(0.0, 0.05) * PAINT_RESPONSE_PER_SECOND,
        )
    }
}
pub(super) const MAX_INTERPOLATED_DABS_PER_FRAME: u32 = 32; // 极端鼠标跳跃仍保持有界，不让一帧复制无界笔刷工作。

pub(super) fn interpolated_dab_count(from: Vec3, to: Vec3, radius: f32) -> u32 {
    brush_path_dab_count(from, to, radius).min(MAX_INTERPOLATED_DABS_PER_FRAME as usize) as u32
}

/// 共用圆刷轨迹采样距离；后台点位散布消费完整路径，不继承R8每帧工作预算。
pub fn brush_path_dab_count(from: Vec3, to: Vec3, radius: f32) -> usize {
    // 小半径也按刷宽补点；0.25米下限会让0.1米细刷自身断成圆斑。毫厘托底仅防非法零半径除零。
    feathrise_author_tools::brush_path_dab_count(from.distance(to), radius)
}

pub(super) fn hovered(viewport: &Query<&RelativeCursorPosition, With<SceneEditorViewport>>) -> bool {
    viewport.single().is_ok_and(|cursor| cursor.cursor_over())
}

/// 判断世界X/Z中的圆形笔刷是否与场景矩形相交；圆心允许位于场景外。
///
/// 【功能设计】视口、地表、植被、地形和水域必须共用同一条边缘契约：只要可见圆仍覆盖
/// 场景的一部分，就裁剪到场景内继续绘制；圆与矩形完全分离时才拒绝本次dab。
pub(crate) fn brush_overlaps_world_bounds(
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

fn brush_bounds(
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

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_density_neighborhood(
    density: &mut [u8],
    resolution: [u32; 2],
    world_min: [f32; 2],
    world_max: [f32; 2],
    world: Vec3,
    radius: f32,
    erase: bool,
    amount: f32,
    before: &mut BTreeMap<usize, u8>,
) -> bool {
    paint_density_neighborhood_with_flow(
        density, resolution, world_min, world_max, world, radius, erase, amount, 0.0, before,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn paint_density_neighborhood_with_flow(
    density: &mut [u8],
    resolution: [u32; 2],
    world_min: [f32; 2],
    world_max: [f32; 2],
    world: Vec3,
    radius: f32,
    erase: bool,
    amount: f32,
    flow_exposure: f32,
    before: &mut BTreeMap<usize, u8>,
) -> bool {
    let Some(bounds) = brush_bounds(world, radius, resolution, world_min, world_max) else {
        return false;
    };
    let mut changed = false;
    for z in bounds.min_z..=bounds.max_z {
        for x in bounds.min_x..=bounds.max_x {
            let dx = (x as f32 - bounds.center_x) * bounds.step_x;
            let dz = (z as f32 - bounds.center_z) * bounds.step_z;
            let distance = (dx * dx + dz * dz).sqrt();
            if distance > radius {
                continue;
            }
            let index = (z as u32 * resolution[0] + x as u32) as usize;
            let old = density[index];
            let target = if erase { 0.0 } else { 255.0 };
            let factor = feathrise_terrain::volume::sparse::paged::field_paint_response(
                amount,
                flow_exposure,
                1.0 - distance / radius,
            );
            let next = (old as f32 + (target - old as f32) * factor).round() as u8;
            if next != old {
                before.entry(index).or_insert(old);
                density[index] = next;
                changed = true;
            }
        }
    }
    changed
}

pub(super) fn byte_changes(before: &BTreeMap<usize, u8>, current: &[u8]) -> Vec<ByteChange> {
    before
        .iter()
        .filter_map(|(&index, &before)| {
            let after = *current.get(index)?;
            (before != after).then_some(ByteChange {
                index,
                before,
                after,
            })
        })
        .collect()
}

#[cfg(test)]
#[path = "paint_tests.rs"]
mod tests;
