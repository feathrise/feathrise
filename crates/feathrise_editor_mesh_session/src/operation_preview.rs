//! 将插件得到的候选接回当前文档。提交、来源重验和画面交接仍使用同一份草稿。
use super::{mesh_geometry::WorldMesh, selection::MeshSelection, types::*};
use bevy::math::Vec2;
use feathrise_editor_mesh_model::{MeshOperations, preview::PreviewChange};
use std::sync::{Arc, atomic::AtomicBool};

type PointerPreview = (MeshDraft, Option<(Arc<WorldMesh>, MeshSelection)>);

pub(super) fn pointer_preview(
    ops: MeshOperations, movement: &ElementMove, mesh: &WorldMesh, kind: MeshElementKind,
    cursor: Vec2, control: bool, cancel: &AtomicBool,
) -> Result<PointerPreview, String> {
    let source = &movement.before.source;
    let frozen = source.preview_source(movement.preview.change.as_ref());
    let (change, topology, snap_hit) = match (ops.preview)(&frozen, &movement.gesture, mesh, kind, cursor, control, cancel)? {
        PreviewChange::Unchanged => return Ok((movement.before.clone(), None)),
        PreviewChange::KeepPrevious => return Ok((movement.preview.clone(), None)),
        PreviewChange::Positions(points, frames, hit) => (source.position_change(points, frames)?, None, hit),
        PreviewChange::Topology(result) => (
            source.topology_change(result.primitives)?, Some((result.mesh, result.selected)), None,
        ),
    };
    let mut draft = MeshDraft::new(source.clone(), Some(change));
    draft.snap_hit = snap_hit;
    Ok((draft, topology))
}
