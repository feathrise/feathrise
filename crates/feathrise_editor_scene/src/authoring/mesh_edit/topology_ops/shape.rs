//! 对称复制、点焊接、删除及边界缝合。先在共享几何上决定拓扑变化，再按来源写回。
mod boundary;
mod native;
mod weld;

use super::mesh::{MeshWork, chosen, edge};
use crate::authoring::mesh_edit::{
    jobs::check_cancel, selection::MeshSelection, types::{MeshElementKind, ShapeEdit},
};
use bevy::math::DVec3;
#[cfg(test)]
use bevy::math::Mat4;
#[cfg(test)]
use feathrise_scene_content::ScenePlacementRecord;
use std::{collections::{HashMap, HashSet}, sync::atomic::AtomicBool};

pub(in super::super) use native::shape_native_checked;

/// 这里的面号和顶点号始终属于原网格，删除时不能让压实后的编号参与本次计算。
#[derive(Default)]
struct Changes {
    removed: MeshSelection,
    mirrored: Vec<usize>,
    caps: Vec<Vec<usize>>,
    groups: Vec<Vec<usize>>,
}

fn changes(work: &MeshWork, action: ShapeEdit, kind: MeshElementKind, selected: &MeshSelection,
    distance: f32, world_vector: impl Fn(DVec3) -> DVec3, cancel: &AtomicBool) -> Result<Changes, String> {
    use MeshElementKind::*;
    let count = match kind { Vertex => work.points.len(), Edge => work.edges.len(), Face => work.faces.len() };
    check_cancel(cancel)?;
    let ids = chosen(selected, count)?;
    if let Some(reason) = action.unavailable(kind, ids.len()) { return Err(reason.into()); }
    let mut edits = Changes::default();
    match action {
        ShapeEdit::RecalculateNormals | ShapeEdit::FlipNormals | ShapeEdit::SubdivisionSurface
        | ShapeEdit::ShadeSmooth | ShapeEdit::Retopologize | ShapeEdit::RotateEdge =>
            unreachable!("曲面与重新布线已有专门的面计划"),
        ShapeEdit::Delete => {
            let edges = if kind == Edge {
                ids.iter().map(|&i| work.edges[i]).map(|[a, b]| edge(a, b)).collect()
            } else { HashSet::new() };
            for (i, face) in work.faces.iter().enumerate() {
                check_cancel(cancel)?;
                let remove = match kind {
                    Vertex => face.iter().any(|&v| selected.contains(v)),
                    Edge => face.iter().zip(face.iter().cycle().skip(1)).any(|(&a, &b)| edges.contains(&edge(a, b))),
                    Face => selected.contains(i),
                };
                if remove { edits.removed.insert(i); }
            }
        }
        ShapeEdit::Mirror => {
            // 镜像查重会先读取全网格，即使只选了一个面也要能中断。
            let mut keys = HashSet::with_capacity(work.faces.len());
            for face in &work.faces {
                check_cancel(cancel)?;
                keys.insert(face_key(face, work, false));
            }
            for id in ids {
                check_cancel(cancel)?;
                let face = &work.faces[id];
                let left = face.iter().any(|&v| work.points[v].x < 0.0);
                let right = face.iter().any(|&v| work.points[v].x > 0.0);
                if left && right { return Err("所选面跨过局部 X=0，请先沿中线切分".into()); }
                if !left && !right { continue; }
                if keys.contains(&face_key(face, work, true)) {
                    return Err("镜像位置已有面，请先删除另一侧或开启 X 对称后变换".into());
                }
                edits.mirrored.push(id);
            }
            if edits.mirrored.is_empty() { return Err("请选择局部 X=0 平面外的面".into()); }
        }
        ShapeEdit::Merge | ShapeEdit::MergeByDistance => {
            edits.groups = if action == ShapeEdit::Merge { vec![ids] }
                else { weld::nearby(&ids, &work.points, distance, world_vector, cancel)? };
        }
        ShapeEdit::Fill | ShapeEdit::Bridge => {
            edits.caps = boundary::patch(work, kind, selected, action == ShapeEdit::Bridge, cancel)?;
        }
    }
    Ok(edits)
}

fn key(point: DVec3) -> [u64; 3] {
    point.to_array().map(|n| if n == 0.0 { 0 } else { n.to_bits() })
}

fn face_key(face: &[usize], work: &MeshWork, mirror: bool) -> Vec<[u64; 3]> {
    let mut points = face.iter().map(|&v| {
        let point = work.points[v];
        key(if mirror { reflect(point) } else { point })
    }).collect::<Vec<_>>();
    points.sort_unstable();
    points
}

fn reflect(point: DVec3) -> DVec3 { DVec3::new(-point.x, point.y, point.z) }


#[cfg(test)]
mod tests;
