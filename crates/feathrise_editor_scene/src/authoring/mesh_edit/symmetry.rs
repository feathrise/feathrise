//! 沿模型局部 X=0 同步选区。只匹配本次手势开始时已存在的对称点，不吸附附近的无关几何。

use super::{geometry::{WorldMesh, point_key}, native_source::NativeSource, operation_preview::NativePositionTransform,
    selection::MeshSelection, types::{ElementMove, MeshDraft, MeshElementKind}};
use bevy::math::Vec3;
use feathrise_scene_content::ScenePlacementRecord;
use std::collections::{HashMap, HashSet};

fn mirror(v: Vec3) -> Vec3 { Vec3::new(-v.x, v.y, v.z) }

/// 和工作网格的焊接规则一致。静置形态已分开的接缝不能因为基础点重合而被对称操作误选。
fn native_pair(source: &NativeSource, p: usize, i: usize) -> [Vec3; 2] {
    let point = source.primitives[p].0[i];
    let offset = source.morph_offsets.as_ref().and_then(|all| all[p].as_ref()).map_or(Vec3::ZERO, |v| v[i]);
    [point, point + offset]
}

pub(super) fn extrusion_selection(movement: &ElementMove, mesh: &WorldMesh) -> Result<MeshSelection, String> {
    let mut faces = movement.selected_elements.clone();
    if !movement.symmetry_x { return Ok(faces); }
    let positions = match &movement.before {
        MeshDraft::Scene(record) => record.asset_target.editable_geometry().ok_or("作者网格已变化")?
            .vertices().iter().map(|p| [Vec3::from_array(p.map(|x| x as f32)); 2]).collect::<Vec<_>>(),
        MeshDraft::Native { source, .. } => {
            let mut positions = vec![[Vec3::ZERO; 2]; mesh.vertices.len()];
            let mut ids = mesh.source_vertices().ok_or("图元来源已变化")?.iter();
            for (p, (points, _)) in source.primitives.iter().enumerate() {
                for i in 0..points.len() {
                    positions[*ids.next().ok_or("图元来源已变化")?] = native_pair(source, p, i);
                }
            }
            positions
        }
    };
    // 对侧三角化可能选择另一条对角线，因此按完整面区的顶点集合查找。
    let selected = mesh.selected_vertices(MeshElementKind::Face, &faces);
    let reflected = selected.iter().map(|v| positions[v].map(|p| point_key(mirror(p)))).collect::<HashSet<_>>();
    for (i, face) in mesh.faces().iter().enumerate() {
        if face.indices().iter().all(|&v| reflected.contains(&positions[v as usize].map(point_key))) { faces.insert(i); }
    }
    Ok(faces)
}

pub(super) fn sync_scene(movement: &ElementMove, before: &ScenePlacementRecord, mut after: ScenePlacementRecord,
    affected: &MeshSelection)
    -> Result<ScenePlacementRecord, String> {
    if !movement.symmetry_x { return Ok(after); }
    let original = before.asset_target.editable_geometry().ok_or("作者网格已变化")?;
    let mut vertices = after.asset_target.editable_geometry().ok_or("候选网格已变化")?.vertices().to_vec();
    let reflect = |[x,y,z]: [i32; 3]| [-x,y,z];
    let mut targets = HashMap::new();
    for i in affected.iter() {
        let p = original.vertices()[i];
        if p[0] == 0 { vertices[i][0] = 0; }
        else { targets.insert(reflect(p), (reflect(vertices[i]), movement.selected_vertices.contains(i))); }
    }
    for (i, p) in original.vertices().iter().enumerate() {
        if let Some(&(point, active)) = targets.get(p) && takes_mirror(affected.contains(i),
            movement.selected_vertices.contains(i), active, p[0] < 0) {
            vertices[i] = point;
        }
    }
    if vertices == original.vertices() { return Ok(before.clone()); }
    after.asset_target = before.asset_target.with_editable_geometry(original.with_vertices(vertices)?)?;
    Ok(after)
}

/// 主动选区优先于对侧衰减带。同级两侧同时命中时保持原来的 +X 主动侧规则。
fn takes_mirror(affected: bool, active: bool, other_active: bool, negative: bool) -> bool {
    !affected || if active == other_active { negative } else { other_active }
}

pub(super) fn sync_native(source: &NativeSource, positions: &mut [Vec<Vec3>],
    transforms: &mut [NativePositionTransform]) -> Result<(), String> {
    use bevy::math::Mat3;
    let s = Mat3::from_diagonal(Vec3::new(-1.0, 1.0, 1.0));
    let mut targets = HashMap::new();
    for (p, transform) in transforms.iter().enumerate() {
        let vertices = transform.affected.iter().map(|&i| (i, None))
            .chain(transform.weighted.iter().map(|&(i, m)| (i, Some(s * m * s))));
        for (i, matrix) in vertices {
            let i = i as usize;
            let pair = native_pair(source, p, i);
            if pair[0].x == 0.0 { positions[p][i].x = 0.0; }
            else { targets.insert(pair.map(|v| point_key(mirror(v))), (mirror(positions[p][i]), matrix)); }
        }
    }
    for (p, transform) in transforms.iter_mut().enumerate() {
        let selected = transform.affected.iter().copied().collect::<HashSet<_>>();
        let mut weighted = transform.weighted.drain(..).collect::<HashMap<_, _>>();
        let mut replaced = HashSet::new();
        for (i, &point) in source.primitives[p].0.iter().enumerate() {
            let Some(&(target, matrix)) = targets.get(&native_pair(source, p, i).map(point_key)) else { continue; };
            let id = i as u32;
            let active = selected.contains(&id);
            if !takes_mirror(active || weighted.contains_key(&id), active, matrix.is_none(), point.x < 0.0) { continue; }
            if let Some(matrix) = matrix { weighted.insert(id, matrix); }
            else { weighted.remove(&id); transform.mirrored.push(id); }
            if active { replaced.insert(id); }
            positions[p][i] = target;
        }
        transform.affected.retain(|i| !replaced.contains(i));
        transform.weighted.extend(weighted);
        transform.weighted.sort_unstable_by_key(|&(i, _)| i);
    }
    Ok(())
}
