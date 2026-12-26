//! 仅在原水域后台槽构建静水、河流和瀑布，任一失败都不发布部分几何。
use super::validation::validate_intermediate_water;
use feathrise_editor_scene_queries::water::WaterPreviewInput;
use feathrise_scene::{
    BuiltWaterSurface, PaintedWaterTerrainInput, chunk_water_surfaces,
    build_painted_water_mesh_with_depth, build_river_water_surface, build_waterfall_water_surface,
};

/// 编辑期只构建已经拥有至少两个点的样条；空路径和单点路径是合法的逐点绘制中间态。
fn append_completed_spline_builds(
    water: &feathrise_scene_content::SceneWaterAsset,
    builds: &mut Vec<BuiltWaterSurface>,
) -> Result<(), String> {
    let mut triangle_count = 0usize;
    for river in water.rivers.iter().filter(|river| river.points.len() >= 2) {
        let build = build_river_water_surface(river)?;
        triangle_count = triangle_count
            .checked_add(build.mesh.triangle_count())
            .ok_or_else(|| "场景样条水三角形总数溢出".to_owned())?;
        builds.push(build);
    }
    for waterfall in water
        .waterfalls
        .iter()
        .filter(|waterfall| waterfall.points.len() >= 2)
    {
        let build = build_waterfall_water_surface(waterfall)?;
        triangle_count = triangle_count
            .checked_add(build.mesh.triangle_count())
            .ok_or_else(|| "场景样条水三角形总数溢出".to_owned())?;
        builds.push(build);
    }
    Ok(())
}

pub(super) fn build(input: WaterPreviewInput) -> Result<Vec<BuiltWaterSurface>, String> {
    let WaterPreviewInput {
        scene_id, water, layers: layer_inputs, heights, terrain_resolution,
        world_min, world_max, base_height, height_scale,
    } = input;
    let Some(water) = water else {
        return Ok(Vec::new());
    };
    validate_intermediate_water(&water, &scene_id)?;
    let layer_inputs = layer_inputs?;
    let mut builds = Vec::with_capacity(
        layer_inputs.len() + water.rivers.len() + water.waterfalls.len(),
    );
    if !layer_inputs.is_empty() {
        let heights = heights.ok_or_else(|| {
            "当前场景缺少GLB派生内存高度，不能构建静水真实预览".to_owned()
        })?;
        let terrain = PaintedWaterTerrainInput::from_shared_vec(
            heights,
            terrain_resolution,
            world_min,
            world_max,
            base_height,
            height_scale,
        )?;
        for (layer, mask, descriptor) in layer_inputs {
            let minimum_depth = descriptor.minimum_stable_depth();
            let mesh = build_painted_water_mesh_with_depth(
                mask.as_ref(),
                layer.resolution,
                world_min,
                world_max,
                &terrain,
                layer.water_level,
                minimum_depth,
            )?;
            builds.push(BuiltWaterSurface { descriptor, mesh });
        }
    }
    append_completed_spline_builds(&water, &mut builds)?;
    chunk_water_surfaces(builds)
}
