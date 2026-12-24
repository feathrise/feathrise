//! 几何吸附只解析移动的目标。精确输入优先，未命中时仍由原手柄和步进吸附处理。
use super::*;

#[cfg(test)]
mod tests;

pub(super) fn hit(source: &PreviewSource<'_>, movement: &Gesture, mesh: &WorldMesh,
    mask: &MeshSelection, cursor: Vec2, cancel: &AtomicBool) -> Result<Option<Vec3>, String> {
    let Some(target) = movement.snap_target.as_ref() else { return Ok(None); };
    if movement.exact.is_some() || movement.tool != MeshEditTool::Move || mask.len() == mesh.vertices.len() {
        return Ok(None);
    }
    let Some(start) = movement.start_cursor else { return Ok(None); };
    if start == cursor { return Ok(None); }
    if let Some(handle) = movement.active_handle()
        && MoveSample::new(movement.camera, movement.origin, handle, start, cursor).is_none_or(|s| !s.moved) {
        return Ok(None);
    }
    // mask 已含比例衰减带。X 对称仅首次在同一预览后台任务中扩展一次，不能吸到将一起移动的对侧。
    let excluded = if !movement.symmetry_x { mask } else if let Some(cached) = target.exclusions.get() {
        cached
    } else {
        let mirrored = crate::symmetry::mirrored(source, mesh, mask, cancel)?;
        let mut excluded = mask.clone();
        for i in 0..mesh.vertices.len() {
            check_cancel(cancel)?;
            if mirrored(i) { excluded.insert(i); }
        }
        target.exclusions.get_or_init(|| excluded)
    };
    let hit = crate::input::pick_target(mesh, target.kind, *movement.camera, cursor, Some(excluded), Some(cancel));
    check_cancel(cancel)?;
    Ok(hit.map(|(_, point)| point))
}

/// 约束只改变允许轴。自由移动使用命中的真实深度，不能再舍入到步进网格。
pub(super) fn translation(movement: &Gesture, point: Vec3) -> ElementTransform {
    let delta = point - movement.origin;
    let axes = if let Some(handle) = movement.active_handle() {
        Vec3::from_array(MoveAxis::ALL.map(|axis| u8::from(handle.moves_axis(axis)) as f32))
    } else { movement.constraint.axis().unwrap_or(Vec3::ONE) };
    ElementTransform::Move(delta * axes)
}
