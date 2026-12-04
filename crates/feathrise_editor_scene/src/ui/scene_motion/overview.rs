//! 场景通道组使用与正式场景选择相同的对象名称。

use feathrise_scene_content::{ScenePlacementAssetTarget, ScenePlacementRecord};

pub(super) fn name(record: &ScenePlacementRecord) -> &str {
    if !record.editor.name.is_empty() { &record.editor.name }
    else if let Some(label) = crate::authoring::builtin_effect_label(&record.asset_target) { label }
    else if matches!(record.asset_target, ScenePlacementAssetTarget::Cuboid { .. }) { "立方体" }
    else if record.asset_target.is_builtin() { "网格对象" }
    else { record.asset_path.rsplit('/').next().filter(|name| !name.is_empty()).unwrap_or(&record.id) }
}
