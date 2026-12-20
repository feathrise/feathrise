//! 地表索引/权重与植被R8局部笔刷；植被层只能引用已登记正式profile。

use feathrise_editor_core::brush::brush_bounds;
pub(crate) use feathrise_editor_core::brush::brush_overlaps_world_bounds;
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
        &feathrise_editor_surface::VEGETATION_COMPILER,
        density, resolution, world_min, world_max, world, radius, erase, amount, 0.0, before,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn paint_density_neighborhood_with_flow(
    compiler: &feathrise_editor_surface_model::vegetation::VegetationCompiler,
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
    (compiler.paint)(feathrise_editor_surface_model::vegetation::DensityBrush {
        density, width: resolution[0], bounds, radius, erase, amount, flow_exposure, before,
    })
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
