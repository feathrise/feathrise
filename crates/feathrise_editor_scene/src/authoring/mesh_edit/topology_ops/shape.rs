//! 对称复制、点焊接、删除及边界缝合。先在共享几何上决定拓扑变化，再按来源写回。
mod boundary;
mod native;
mod weld;

use super::mesh::{MeshWork, chosen, edge};
use crate::authoring::mesh_edit::{
    author_affine::AuthorAffine, mesh_geometry::WorldMesh, quality, selection::MeshSelection, types::{MeshElementKind, ShapeEdit},
};
use bevy::math::{DVec3, Mat4};
use feathrise_scene_content::ScenePlacementRecord;
use std::collections::{HashMap, HashSet};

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
    distance: f32, world_vector: impl Fn(DVec3) -> DVec3) -> Result<Changes, String> {
    use MeshElementKind::*;
    let count = match kind { Vertex => work.points.len(), Edge => work.edges.len(), Face => work.faces.len() };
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
                let remove = match kind {
                    Vertex => face.iter().any(|&v| selected.contains(v)),
                    Edge => face.iter().zip(face.iter().cycle().skip(1)).any(|(&a, &b)| edges.contains(&edge(a, b))),
                    Face => selected.contains(i),
                };
                if remove { edits.removed.insert(i); }
            }
        }
        ShapeEdit::Mirror => {
            let keys = work.faces.iter().map(|face| face_key(face, work, false)).collect::<HashSet<_>>();
            for id in ids {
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
                else { weld::nearby(&ids, &work.points, distance, world_vector)? };
        }
        ShapeEdit::Fill | ShapeEdit::Bridge => {
            edits.caps = boundary::patch(work, kind, selected, action == ShapeEdit::Bridge)?;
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

pub(in super::super) fn shape_record(
    record: &ScenePlacementRecord, mesh: &WorldMesh, action: ShapeEdit, kind: MeshElementKind,
    selected: &MeshSelection, distance: f32, world: Option<Mat4>, cancel: &std::sync::atomic::AtomicBool,
) -> Result<ScenePlacementRecord, String> {
    let space = AuthorAffine::new(record, world)?;
    let mut work = MeshWork::from_local_record_in(record, world)?;
    if action == ShapeEdit::SubdivisionSurface { return super::subdivision_surface::subdivide_record(record, work); }
    if matches!(action, ShapeEdit::Retopologize | ShapeEdit::RotateEdge) {
        return super::retopology::record(record, work, action, kind, selected);
    }
    if action == ShapeEdit::ShadeSmooth { return Err("内置配方只保存逐三角法线，请在原生 GLB 上使用平滑着色".into()); }
    if matches!(action, ShapeEdit::FlipNormals | ShapeEdit::RecalculateNormals) {
        // 配方由面绕序生成法线，共边必须反向。手动翻转整个网格，重算复用网格检查的局部空间判定。
        let reverse = if action == ShapeEdit::FlipNormals {
            if kind != MeshElementKind::Face || selected.len() != work.faces.len() || !selected.fits(work.faces.len()) {
                return Err("内置网格要求相邻面方向一致，请全选后翻转".into());
            }
            selected.clone()
        } else { quality::corrections(mesh, None, None, cancel)? };
        if reverse.is_empty() { return Ok(record.clone()); }
        for i in reverse.iter() { work.faces[i][1..].reverse(); }
        return work.finish_local(record);
    }
    let changes = changes(&work, action, kind, selected, distance, |v| space.vector(v))?;
    if !changes.mirrored.is_empty() {
        let mut positions: HashMap<_, _> = work.points.iter().enumerate().map(|(i, &p)| (key(p), i)).collect();
        for id in changes.mirrored {
            // 负行列式会翻转三角绕序，反向复制并共用中缝，避免模型一侧朝内。
            let mut face = work.faces[id].clone();
            face[1..].reverse();
            for v in &mut face {
                let p = reflect(work.points[*v]);
                *v = match positions.entry(key(p)) {
                    std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
                    std::collections::hash_map::Entry::Vacant(entry) => *entry.insert(work.push_point(p)?),
                };
            }
            work.faces.push(face);
        }
    }
    if !changes.removed.is_empty() {
        let mut i = 0;
        work.faces.retain(|_| { i += 1; !changes.removed.contains(i - 1) });
    }
    if !changes.groups.is_empty() {
        weld::collapse(&mut work, changes.groups)?;
    }
    work.faces.extend(changes.caps);
    if work.faces.is_empty() { return Err("网格至少保留一个面。如需删除整个网格，请返回对象模式".into()); }
    work.finish_surface(record)
}

#[cfg(test)]
mod tests;
