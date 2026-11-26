//! 摆放碰撞是 Feathrise 的场景属性，建模回填和属性编辑读取同一个值。

use feathrise_scene_content::ScenePlacementAssetTarget;

pub(crate) fn mesh_collision_enabled(target: &ScenePlacementAssetTarget) -> Option<bool> {
    match target {
        ScenePlacementAssetTarget::Cuboid { collision, .. }
        | ScenePlacementAssetTarget::EditableCuboid { collision, .. }
        | ScenePlacementAssetTarget::EditableMesh { collision, .. }
        | ScenePlacementAssetTarget::Scene { collision, .. } => Some(*collision),
        _ => None,
    }
}

pub(crate) fn asset_target_with_mesh_collision(
    target: &ScenePlacementAssetTarget,
    enabled: bool,
) -> Option<ScenePlacementAssetTarget> {
    // 修改碰撞时保留同一摆放的控制器引用。
    let mut target = target.clone();
    match &mut target {
        ScenePlacementAssetTarget::Cuboid { collision, .. }
        | ScenePlacementAssetTarget::EditableCuboid { collision, .. }
        | ScenePlacementAssetTarget::EditableMesh { collision, .. }
        | ScenePlacementAssetTarget::Scene { collision, .. } => *collision = enabled,
        _ => return None,
    }
    Some(target)
}
