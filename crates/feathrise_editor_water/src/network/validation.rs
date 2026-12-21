//! 预览和作者编辑允许路径尚未画完，同时拒绝失效引用与无效参数。
use super::connections::endpoint_height;
use std::collections::BTreeSet;
use feathrise_scene_content::{
    MAX_SCENE_WATER_FLOW_SPEED, MAX_SCENE_WATER_SPLINE_DEPTH_METERS, MAX_SCENE_WATER_SPLINE_WIDTH_METERS, MIN_SCENE_WATER_SPLINE_DEPTH_METERS, MIN_SCENE_WATER_SPLINE_WIDTH_METERS, SceneId, SceneWaterAsset,
    SceneWaterSplinePoint,
}; // 编辑期仍严格复用正式预算和数值范围，只放宽未完成点数与连接。

/// 编辑期校验允许空路径、单点路径和未连接瀑布，但拒绝坏身份、坏引用、越界预算和NaN。
pub(crate) fn validate_intermediate_water(
    water: &SceneWaterAsset,
    expected_scene_id: &SceneId,
) -> Result<(), String> {
    if &water.scene_id != expected_scene_id {
        return Err("水网草稿场景身份已变化".to_owned());
    }
    let mut feature_ids = BTreeSet::new();
    for layer in &water.layers {
        if layer.id.is_empty() || !feature_ids.insert(layer.id.as_str()) {
            return Err("静水、河流与瀑布稳定ID必须非空且全局唯一".to_owned());
        }
    }
    for river in &water.rivers {
        if river.id.is_empty() || !feature_ids.insert(river.id.as_str()) {
            return Err("静水、河流与瀑布稳定ID必须非空且全局唯一".to_owned());
        }
        if !valid_water_material(river.base_color_srgba, river.perceptual_roughness) {
            return Err(format!("河流{}包含无效材质参数", river.label));
        }
        for layer_id in [
            river.source_layer_id.as_ref(),
            river.target_layer_id.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            if !water.layers.iter().any(|layer| &layer.id == layer_id) {
                return Err(format!("河流{}引用了不存在的静水体", river.label));
            }
        }
        validate_points(&river.points, &river.label)?;
    }
    for waterfall in &water.waterfalls {
        if waterfall.id.is_empty() || !feature_ids.insert(waterfall.id.as_str()) {
            return Err("静水、河流与瀑布稳定ID必须非空且全局唯一".to_owned());
        }
        if !waterfall.foam_strength.is_finite()
            || !(0.0..=1.0).contains(&waterfall.foam_strength)
            || !valid_water_material(waterfall.base_color_srgba, waterfall.perceptual_roughness)
        {
            return Err(format!("瀑布{}包含无效泡沫或材质参数", waterfall.label));
        }
        for endpoint in [waterfall.source.as_ref(), waterfall.target.as_ref()]
            .into_iter()
            .flatten()
        {
            if endpoint_height(water, endpoint).is_none() {
                return Err(format!(
                    "瀑布{}引用了不存在或尚无控制点的端点",
                    waterfall.label
                ));
            }
        }
        validate_points(&waterfall.points, &waterfall.label)?;
    }
    Ok(())
}

/// 校验标准水材质颜色和粗糙度范围。
fn valid_water_material(color: [f32; 4], roughness: f32) -> bool {
    color
        .iter()
        .all(|value| value.is_finite() && (0.0..=1.0).contains(value))
        && roughness.is_finite()
        && (0.0..=1.0).contains(&roughness)
}

/// 校验单条中间路径控制点身份和数值范围，不要求正式最少点数或相邻段长度。
fn validate_points(points: &[SceneWaterSplinePoint], label: &str) -> Result<(), String> {
    let mut ids = BTreeSet::new();
    for point in points {
        if point.id.is_empty() || !ids.insert(point.id.as_str()) {
            return Err(format!("{label}包含空白或重复控制点ID"));
        }
        if !point.position.iter().all(|value| value.is_finite())
            || !point.width.is_finite()
            || !(MIN_SCENE_WATER_SPLINE_WIDTH_METERS..=MAX_SCENE_WATER_SPLINE_WIDTH_METERS)
                .contains(&point.width)
            || !point.depth.is_finite()
            || !(MIN_SCENE_WATER_SPLINE_DEPTH_METERS..=MAX_SCENE_WATER_SPLINE_DEPTH_METERS)
                .contains(&point.depth)
            || !point.flow_speed.is_finite()
            || !(0.0..=MAX_SCENE_WATER_FLOW_SPEED).contains(&point.flow_speed)
        {
            return Err(format!("{label}包含无效控制点位置、宽度、深度或流速"));
        }
    }
    Ok(())
}
