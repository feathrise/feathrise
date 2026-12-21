//! 静水、河流与瀑布共享的端点派生和精确水位修改。派生变化与源修改一起撤销。
use feathrise_editor_scene_model::water::{MAX_WATER_LEVEL_METERS, MIN_WATER_LEVEL_METERS, WaterLevelSetRequest};
use feathrise_scene_content::{SceneWaterAsset, SceneWaterEndpoint, SceneWaterSplinePoint};

/// 读取静水层或河流首尾端点的世界位置；静水只提供Y，XZ由调用方保留。
fn endpoint_position(water: &SceneWaterAsset, endpoint: &SceneWaterEndpoint) -> Option<[f32; 3]> {
    match endpoint {
        SceneWaterEndpoint::StillWater { layer_id } => water
            .layers
            .iter()
            .find(|layer| &layer.id == layer_id)
            .map(|layer| [0.0, layer.water_level, 0.0]), // 静水没有单一平面锚点，零XZ只是明确占位。
        SceneWaterEndpoint::RiverStart { river_id } => water
            .rivers
            .iter()
            .find(|river| &river.id == river_id)
            .and_then(|river| river.points.first())
            .map(|point| point.position),
        SceneWaterEndpoint::RiverEnd { river_id } => water
            .rivers
            .iter()
            .find(|river| &river.id == river_id)
            .and_then(|river| river.points.last())
            .map(|point| point.position),
    }
}

/// 读取静水层或河流首尾端点的世界Y；空路径没有可吸附高度。
pub(super) fn endpoint_height(water: &SceneWaterAsset, endpoint: &SceneWaterEndpoint) -> Option<f32> {
    endpoint_position(water, endpoint).map(|position| position[1])
}

/// 把瀑布控制点同步到连接端；静水只约束Y，河流端点约束完整XYZ以维持几何连续。
fn sync_waterfall_point(
    point: &mut SceneWaterSplinePoint,
    endpoint: &SceneWaterEndpoint,
    endpoint_position: [f32; 3],
) {
    match endpoint {
        SceneWaterEndpoint::StillWater { .. } => {
            point.position[1] = endpoint_position[1]; // 湖泊或池塘没有唯一XZ锚点，只同步绝对水位。
        }
        SceneWaterEndpoint::RiverStart { .. } | SceneWaterEndpoint::RiverEnd { .. } => {
            point.position = endpoint_position; // 河流首尾是唯一三维锚点，瀑布必须无缝跟随完整位置。
        }
    }
}

/// 统一维护静水、河流与瀑布连接连续性；所有作者事务在校验和快照提交前调用。
pub(crate) fn sync_water_network_connections(water: &mut SceneWaterAsset) {
    let layers = &water.layers; // 河流只引用静水层，可与河流数组进行不相交字段借用。
    for river in &mut water.rivers {
        if river
            .source_layer_id
            .as_ref()
            .is_some_and(|layer_id| !layers.iter().any(|layer| &layer.id == layer_id))
        {
            river.source_layer_id = None; // 删除或损坏的静水源必须显式断开，不能留下悬空ID。
        }
        if river
            .target_layer_id
            .as_ref()
            .is_some_and(|layer_id| !layers.iter().any(|layer| &layer.id == layer_id))
        {
            river.target_layer_id = None; // 下游静水目标与上游使用相同悬空清理规则。
        }
        let source_height = river.source_layer_id.as_ref().and_then(|layer_id| {
            layers
                .iter()
                .find(|layer| &layer.id == layer_id)
                .map(|layer| layer.water_level)
        });
        let target_height = river.target_layer_id.as_ref().and_then(|layer_id| {
            layers
                .iter()
                .find(|layer| &layer.id == layer_id)
                .map(|layer| layer.water_level)
        });
        match river.points.as_mut_slice() {
            [] => {} // 空河流保留合法编辑中间态，未来首点会在加入时立即同步。
            [point] => {
                if let Some(height) = source_height {
                    point.position[1] = height; // 单点同时有两端时源连接优先，避免同一点被目标二次覆盖。
                } else if let Some(height) = target_height {
                    point.position[1] = height; // 只有目标连接时单点仍跟随该静水位。
                }
            }
            points => {
                if let Some(height) = source_height {
                    points[0].position[1] = height; // 多点河流首点持续跟随上游静水位。
                }
                if let Some(height) = target_height {
                    let last = points.len() - 1;
                    points[last].position[1] = height; // 多点河流末点持续跟随下游静水位。
                }
            }
        }
    }

    for index in 0..water.waterfalls.len() {
        let source = water.waterfalls[index].source.clone(); // 先冻结端点，随后才能可变借用当前瀑布点数组。
        let target = water.waterfalls[index].target.clone();
        let source_position = source
            .as_ref()
            .and_then(|endpoint| endpoint_position(water, endpoint));
        let target_position = target
            .as_ref()
            .and_then(|endpoint| endpoint_position(water, endpoint));
        let waterfall = &mut water.waterfalls[index];
        if source.is_some() && source_position.is_none() {
            waterfall.source = None; // 被删空河流或失效静水端点必须在同一事务内显式断开。
        }
        if target.is_some() && target_position.is_none() {
            waterfall.target = None; // 目标端点同样不能保留到宽松草稿或正式保存链路中。
        }
        match waterfall.points.as_mut_slice() {
            [] => {} // 空瀑布可以先选择端点，首点加入时再同步。
            [point] => {
                if let (Some(endpoint), Some(position)) = (source.as_ref(), source_position) {
                    sync_waterfall_point(point, endpoint, position); // 单点两端并存时优先上游瀑布口。
                } else if let (Some(endpoint), Some(position)) = (target.as_ref(), target_position)
                {
                    sync_waterfall_point(point, endpoint, position); // 只有目标时单点跟随落水端。
                }
            }
            points => {
                if let (Some(endpoint), Some(position)) = (source.as_ref(), source_position) {
                    sync_waterfall_point(&mut points[0], endpoint, position); // 多点瀑布首点持续连接上游。
                }
                if let (Some(endpoint), Some(position)) = (target.as_ref(), target_position) {
                    let last = points.len() - 1;
                    sync_waterfall_point(&mut points[last], endpoint, position); // 末点持续连接下游完整端点或静水位。
                }
            }
        }
    }
}

/// 按场景与稳定层ID修改一份水域描述；失败时保证任何层均不发生变化。
pub(super) fn set_water_level(
    water: &mut SceneWaterAsset,
    request: &WaterLevelSetRequest,
) -> Result<(String, f32, f32), String> {
    if !request.water_level.is_finite()
        || !(MIN_WATER_LEVEL_METERS..=MAX_WATER_LEVEL_METERS).contains(&request.water_level)
    {
        return Err(format!(
            "水位必须是{MIN_WATER_LEVEL_METERS:.0}～{MAX_WATER_LEVEL_METERS:.0}m之间的有限数字"
        ));
    }
    if water.scene_id != request.target.scene_id {
        return Err(format!(
            "水位输入属于场景{}，当前水域文件属于{}；过期请求已丢弃",
            request.target.scene_id, water.scene_id
        ));
    }
    let (label, before) = {
        let layer = water
            .layers
            .iter_mut()
            .find(|layer| layer.id == request.target.layer_id)
            .ok_or_else(|| format!("水域层{}已不存在，水位请求已丢弃", request.target.layer_id))?;
        let before = layer.water_level;
        if before != request.water_level {
            layer.water_level = request.water_level; // 真实位级变化才写作者描述。
        }
        (layer.label.clone(), before) // 先结束层可变借用，再同步引用该层的全部连接端点。
    };
    if before != request.water_level {
        sync_water_network_connections(water); // 精确输入、取地形水位和实时scrub共用这一原子派生步骤。
    }
    Ok((label, before, request.water_level))
}
