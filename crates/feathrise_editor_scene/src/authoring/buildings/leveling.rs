//! 只在场景冻结命中层和作者身份，平台计算由建筑插件在后台完成。
use super::{BuildingTerrainHit, types::TerrainLevelingInput};
use crate::authoring::EditorSceneDraft;
use bevy::prelude::Vec3;

/// 从当前作者草稿冻结一次联合整平输入；缺少任何真实拓扑证据都失败关闭。
pub(super) fn input_from_selected_surface(
    draft: &EditorSceneDraft,
    hit: Option<BuildingTerrainHit>,
    selected: Option<Vec3>,
) -> Result<TerrainLevelingInput, String> {
    let locate_hit_triangle = draft.manifest.terrains.is_some();
    let hit = match (hit, selected, locate_hit_triangle) {
        (Some(hit), _, false) => hit,
        (_, Some(position), true) => BuildingTerrainHit { position, triangle: 0 },
        _ => return Err("联合整平需要视口命中当前地形的真实三角".to_owned()),
    };
    let mesh = draft
        .terrain_mesh
        .clone()
        .ok_or_else(|| "当前场景没有可编辑GLB地形，不能执行联合整平".to_owned())?;
    let editing_index = draft
        .terrain_editing_index
        .clone()
        .ok_or_else(|| "当前场景尚未建立地形拓扑索引，不能执行联合整平".to_owned())?;
    let manifest = draft.terrain_manifest();
    let minimum_height = manifest.terrain.base_height;
    let maximum_height = minimum_height + manifest.terrain.height_scale;
    if !minimum_height.is_finite()
        || !maximum_height.is_finite()
        || minimum_height >= maximum_height
    {
        return Err("当前场景地形高度量程无效，不能执行联合整平".to_owned());
    }
    Ok(TerrainLevelingInput {
        locate_hit_triangle,
        mesh,                                  // Arc只浅克隆，完整positions副本留在后台任务内创建。
        editing_index,                         // 索引只读共享且必须与mesh拓扑同代。
        hit_position: draft.terrain_point(hit.position).to_array(), // 独立对象的原始作者顶点均处于源坐标。
        hit_triangle: hit.triangle,            // 原三角序号用于局部拓扑连通种子。
        resolution: manifest.terrain.resolution, // 高度采样尺度仅作下限，实际GLB三角边长决定整平外扩。
        world_min: manifest.world_min,           // 当前作者对象的源边界，不用场景容器范围。
        world_max: manifest.world_max,
        minimum_height,                                // 输出高度必须继续可由当前GLB保存协议编码。
        maximum_height,                                // 最高现有平台点天然不会越过已验证源量程。
    })
}
