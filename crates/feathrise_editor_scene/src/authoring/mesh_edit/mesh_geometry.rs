//! 场景适配只在写回空气墙时切换到定点单位。
pub(super) use feathrise_editor_mesh_model::geometry::*;
use feathrise_scene_content::ScenePlacementRecord;

/// 只在边界文档的输出端量化。面角、选区及所有工具始终使用同一浮点工作网格。
pub(super) fn boundary_record(before: &ScenePlacementRecord, draft: &super::types::MeshDraft, mesh: &WorldMesh)
    -> Result<ScenePlacementRecord, String> {
    use super::types::NativeChange;
    match &draft.change {
        None => Ok(before.clone()),
        Some(NativeChange::Positions(parts)) => write_boundary(before, parts[0].positions.iter().copied(), None),
        Some(NativeChange::Topology(parts)) => {
            write_boundary(before, parts.iter().flat_map(|part| part.positions.iter().copied()), Some(mesh))
        }
    }
}

pub(super) use feathrise_editor_mesh_model::selection_geometry::selection_center_checked;

#[cfg(test)]
pub(super) fn selection_center(vertices: &[bevy::prelude::Vec3], selected: &super::selection::MeshSelection) -> Option<bevy::prelude::Vec3> {
    selection_center_checked(vertices, selected, &Default::default()).expect("即时支点没有取消来源")
}
