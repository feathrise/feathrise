//! 场景适配只在写回空气墙时切换到定点单位。
pub(super) use feathrise_editor_mesh_model::geometry::*;
use bevy::prelude::Mesh;
use feathrise_scene_content::ScenePlacementRecord;

/// 只在边界文档的输出端量化。面角、选区及所有工具始终使用同一浮点工作网格。
pub fn boundary_record(before: &ScenePlacementRecord, draft: &super::types::MeshDraft, mesh: &WorldMesh)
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

#[cfg(any(test, feature = "test-support"))]
pub fn selection_center(vertices: &[bevy::prelude::Vec3], selected: &super::selection::MeshSelection) -> Option<bevy::prelude::Vec3> {
    selection_center_checked(vertices, selected, &Default::default()).expect("即时支点没有取消来源")
}

/// 边界手势使用与正式墙面相同的双面网格，密集几何仍在原有后台任务中生成。
pub(super) fn make_preview_mesh(record: &ScenePlacementRecord) -> Result<Mesh, String> {
    let geometry = record.asset_target.editable_geometry().ok_or("空气墙缺少可显示的网格")?;
    Ok(feathrise_scene_content::mesh::editable_mesh_mesh(geometry))
}
