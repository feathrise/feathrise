//! 按当前水网列出可选端点和名称，几何派生由水域插件完成。

use feathrise_scene_content::{SceneWaterAsset, SceneWaterEndpoint}; // 冻结水网结构是连接同步的唯一输入和输出。

/// 返回空连接、全部静水体和全部非空河流首尾端点的固定循环序列。
pub(super) fn waterfall_endpoint_choices(water: &SceneWaterAsset) -> Vec<Option<SceneWaterEndpoint>> {
    let mut choices = vec![None]; // 第一项明确表示断开连接。
    choices.extend(water.layers.iter().map(|layer| {
        Some(SceneWaterEndpoint::StillWater {
            layer_id: layer.id.clone(),
        })
    }));
    for river in water.rivers.iter().filter(|river| !river.points.is_empty()) {
        choices.push(Some(SceneWaterEndpoint::RiverStart {
            river_id: river.id.clone(),
        }));
        choices.push(Some(SceneWaterEndpoint::RiverEnd {
            river_id: river.id.clone(),
        }));
    }
    choices
}

/// 从固定选项中返回当前值后一项；旧坏引用会安全回到第一项。
#[cfg(test)]
pub(super) fn next_endpoint_choice(
    choices: &[Option<SceneWaterEndpoint>],
    current: &Option<SceneWaterEndpoint>,
) -> Option<SceneWaterEndpoint> {
    let index = choices.iter().position(|choice| choice == current);
    choices
        .get(index.map_or(0, |index| (index + 1) % choices.len()))
        .cloned()
        .flatten()
}

/// 返回端点紧凑中文名称，状态栏不暴露内部枚举调试格式。
pub(super) fn endpoint_label(water: &SceneWaterAsset, endpoint: &Option<SceneWaterEndpoint>) -> String {
    let Some(endpoint) = endpoint else {
        return "未连接".to_owned();
    };
    match endpoint {
        SceneWaterEndpoint::StillWater { layer_id } => water
            .layers
            .iter()
            .find(|layer| &layer.id == layer_id)
            .map_or_else(
                || format!("失效静水:{layer_id}"),
                |layer| format!("静水:{}", layer.label),
            ),
        SceneWaterEndpoint::RiverStart { river_id } => water
            .rivers
            .iter()
            .find(|river| &river.id == river_id)
            .map_or_else(
                || format!("失效河首:{river_id}"),
                |river| format!("河首:{}", river.label),
            ),
        SceneWaterEndpoint::RiverEnd { river_id } => water
            .rivers
            .iter()
            .find(|river| &river.id == river_id)
            .map_or_else(
                || format!("失效河尾:{river_id}"),
                |river| format!("河尾:{}", river.label),
            ),
    }
}

/// 判断瀑布端点是否引用待删除河流。
pub(super) fn endpoint_references_river(
    endpoint: &Option<SceneWaterEndpoint>,
    river_id: &str,
) -> bool {
    matches!(
        endpoint,
        Some(SceneWaterEndpoint::RiverStart { river_id: value })
            | Some(SceneWaterEndpoint::RiverEnd { river_id: value }) if value == river_id
    )
}
