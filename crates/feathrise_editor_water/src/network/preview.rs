//! 仅在原水域后台槽构建静水、河流和瀑布，任一失败都不发布部分几何。
use super::validation::validate_intermediate_water;
use feathrise_editor_scene_queries::water::WaterPreviewInput;
use feathrise_scene::PreparedWaterSurface;
use feathrise_scene_water::{
    BuiltWaterSurface, PaintedWaterTerrainInput, build_painted_water_mesh_with_depth,
    prepare_water_surfaces,
};

pub(super) fn build(input: WaterPreviewInput) -> Result<Vec<PreparedWaterSurface>, String> {
    let WaterPreviewInput {
        scene_id,
        water,
        layers: layer_inputs,
        heights,
        terrain_resolution,
        world_min,
        world_max,
        base_height,
        height_scale,
    } = input;
    let Some(water) = water else {
        return Ok(Vec::new());
    };
    validate_intermediate_water(&water, &scene_id)?;
    let layer_inputs = layer_inputs?;
    let mut builds =
        Vec::with_capacity(layer_inputs.len() + water.rivers.len() + water.waterfalls.len());
    if !layer_inputs.is_empty() {
        let heights = heights
            .ok_or_else(|| "当前场景缺少GLB派生内存高度，不能构建静水真实预览".to_owned())?;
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
    // 未完成的样条允许继续编辑。实际几何、合计检查、分块和网格编码与运行时共用。
    prepare_water_surfaces(
        builds,
        water.rivers.iter().filter(|river| river.points.len() >= 2),
        water
            .waterfalls
            .iter()
            .filter(|waterfall| waterfall.points.len() >= 2),
    )
}
