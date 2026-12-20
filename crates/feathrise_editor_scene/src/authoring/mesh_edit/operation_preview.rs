//! 将插件得到的候选接回当前文档。提交、来源重验和画面交接仍使用同一份草稿。
use super::{mesh_geometry::WorldMesh, native_source::NativeSource, selection::MeshSelection, types::*};
use bevy::math::Vec2;
use feathrise_editor_mesh_model::{MeshOperations, preview::{PreviewChange, PreviewSource}};
use std::sync::{Arc, atomic::AtomicBool};

impl NativeSource {
    pub(super) fn preview_source<'a>(&'a self, change: Option<&'a NativeChange>) -> PreviewSource<'a> {
        PreviewSource {
            geometry: self.inspection_geometry(),
            world: self.world,
            previous: match change { Some(NativeChange::Positions(edits)) => Some(edits), _ => None },
        }
    }
}

type PointerPreview = (MeshDraft, Option<(Arc<WorldMesh>, MeshSelection)>);

pub(super) fn pointer_preview(
    ops: MeshOperations, movement: &ElementMove, mesh: &WorldMesh, kind: MeshElementKind,
    cursor: Vec2, control: bool, cancel: &AtomicBool,
) -> Result<PointerPreview, String> {
    let source = &movement.before.source;
    let frozen = source.preview_source(movement.preview.change.as_ref());
    let (change, topology) = match (ops.preview)(&frozen, &movement.gesture, mesh, kind, cursor, control, cancel)? {
        PreviewChange::Unchanged => return Ok((movement.before.clone(), None)),
        PreviewChange::KeepPrevious => return Ok((movement.preview.clone(), None)),
        PreviewChange::Positions(points, frames) => (source.position_change(points, frames)?, None),
        PreviewChange::Topology(result) => (
            source.topology_change(result.primitives)?, Some((result.mesh, result.selected)),
        ),
    };
    Ok((MeshDraft::new(source.clone(), Some(change)), topology))
}
