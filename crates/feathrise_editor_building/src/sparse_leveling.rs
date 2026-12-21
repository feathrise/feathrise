//! Clipmap 受检平台只处理已预取的基础格点，返回尚未装入地形的差分。
use bevy::prelude::*;
use feathrise_editor_scene_model::foundation::PlatformGrid;
use feathrise_scene_content::{
    MAX_SPARSE_BRUSH_CANDIDATES, SparseHeightSpec, SparseTerrainAuthorSession,
    SparseTerrainHeightChange,
};
use std::sync::Arc;

/// 旋转占地外扩一格对角线作平台，再外扩一格过渡，包含承托三角全部顶点。
pub(super) fn grid_bounds(
    spec: &SparseHeightSpec,
    footprint: feathrise_scene_content::BuildingWorldQuad,
) -> Result<PlatformGrid, String> {
    spec.validate()?;
    let padding = spec.actual_spacing_meters[0].hypot(spec.actual_spacing_meters[1]) as f32;
    let aabb = footprint.aabb();
    if !aabb.min.is_finite() || !aabb.max.is_finite() {
        return Err("建筑整平占地无效".into());
    }
    if !footprint.inside(Rect::from_corners(Vec2::from_array(spec.world_min), Vec2::from_array(spec.world_max))) {
        return Err("建筑地基超出当前承托对象的基础作者范围，不能只整平截断部分".into());
    }
    let mut min = [0; 2];
    let mut max = [0; 2];
    for axis in 0..2 {
        min[axis] = ((f64::from(aabb.min[axis] - 2. * padding) - f64::from(spec.world_min[axis]))
            / spec.actual_spacing_meters[axis])
            .floor()
            .clamp(0., spec.cells[axis] as f64) as u64;
        max[axis] = ((f64::from(aabb.max[axis] + 2. * padding) - f64::from(spec.world_min[axis]))
            / spec.actual_spacing_meters[axis])
            .ceil()
            .clamp(0., spec.cells[axis] as f64) as u64;
    }
    let count = (max[0] - min[0] + 1)
        .checked_mul(max[1] - min[1] + 1)
        .ok_or("整平格点预算溢出")?;
    if count > MAX_SPARSE_BRUSH_CANDIDATES {
        return Err("单栋整平超过262144个基础格点预算，请使用更小占地".into());
    }
    Ok((min, max, padding))
}

/// 米制高度决定只抬不削；历史保留原始位模式，不能对负高度的浮点位模式直接排序。
pub(super) fn build(
    author: &mut SparseTerrainAuthorSession,
    footprint: feathrise_scene_content::BuildingWorldQuad,
    (min, max, padding): PlatformGrid,
) -> Result<(feathrise_scene_content::SparseTerrainPreparedEdit, f32), String> {
    let spec = author.spec().clone();
    let mut candidates = Vec::new();
    let mut platform = None::<f32>;
    for z in min[1]..=max[1] {
        for x in min[0]..=max[0] {
            let world = spec.grid_point_world(x, z).unwrap();
            let distance = super::leveling::distance_to_quad(
                Vec2::new(world[0] as f32, world[1] as f32),
                footprint,
            );
            if distance > 2. * padding {
                continue;
            }
            let before = author
                .sample_grid_encoded(x, z)?
                .ok_or("整平基础页尚未完整预取")?;
            let before_height = spec.decode_height(before);
            if !before_height.is_finite() {
                return Err("整平作者页包含非有限高度".into());
            }
            if distance <= padding {
                platform = Some(platform.map_or(before_height, |highest| highest.max(before_height)));
            }
            candidates.push((x, z, distance, before, before_height));
        }
    }
    let platform = platform.ok_or("建筑占地内没有基础地形承托格点")?;
    let mut changes = Vec::new();
    for (x, z, distance, before, before_height) in candidates {
        if before_height >= platform {
            continue;
        } // 外圈原有高点不削低。
        let factor = (1. - (distance - padding).max(0.) / padding).clamp(0., 1.);
        // 先用宽精度插值再编码，极端有限正负高度相减也不能溢出，更不能把bits差当作米数。
        let after_height = (f64::from(before_height)
            + (f64::from(platform) - f64::from(before_height)) * f64::from(factor))
            .min(f64::from(platform)) as f32;
        let after = spec.encode_height(after_height)?;
        if after != before {
            changes.push(SparseTerrainHeightChange {
                x,
                z,
                before,
                after,
            });
        }
    }
    Ok((
        author.prepare_changes_loaded(Arc::new(changes), true)?,
        platform,
    ))
}

#[cfg(test)]
mod tests;
