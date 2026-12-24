//! 沿模型局部 X=0 同步选区，只匹配按下时已经存在的对称点。
use feathrise_editor_mesh_model::{
    MeshElementKind, NativePositionTransform, check_cancel, geometry::{WorldMesh, point_key},
    gesture::Gesture, preview::PreviewSource, selection::MeshSelection,
};
use bevy::math::Vec3;
use std::{collections::{HashMap, HashSet}, sync::atomic::AtomicBool};

fn mirror(v: Vec3) -> Vec3 { Vec3::new(-v.x, v.y, v.z) }

/// 和工作网格的焊接规则一致。静置形态已分开的接缝不能因为基础点重合而被对称操作误选。
fn native_pair(source: &PreviewSource<'_>, p: usize, i: usize) -> [Vec3; 2] {
    let point = source.geometry.primitives[p].0[i];
    let offset = source.geometry.offsets.and_then(|all| all[p].as_ref()).map_or(Vec3::ZERO, |v| v[i]);
    [point, point + offset]
}

/// 挤出和吸附都按局部来源、静置形态两套坐标确认对侧，不在已旋转的世界空间翻转 X。
pub(super) fn mirrored(source: &PreviewSource<'_>, mesh: &WorldMesh, selected: &MeshSelection,
    cancel: &AtomicBool) -> Result<impl Fn(usize) -> bool, String> {
    let mut positions = vec![[Vec3::ZERO; 2]; mesh.vertices.len()];
    let mut ids = mesh.source_vertices().iter();
    for (p, (points, _)) in source.geometry.primitives.iter().enumerate() {
        for i in 0..points.len() {
            check_cancel(cancel)?;
            positions[*ids.next().ok_or("图元来源已变化")?] = native_pair(source, p, i);
        }
    }
    let mut reflected = HashSet::with_capacity(selected.len());
    for v in selected.iter() {
        check_cancel(cancel)?;
        reflected.insert(positions[v].map(|p| point_key(mirror(p))));
    }
    Ok(move |vertex: usize| reflected.contains(&positions[vertex].map(point_key)))
}

pub fn extrusion_selection(source: &PreviewSource<'_>, movement: &Gesture, mesh: &WorldMesh, cancel: &AtomicBool) -> Result<MeshSelection, String> {
    let mut faces = movement.selected_elements.clone();
    if !movement.symmetry_x { return Ok(faces); }
    // 对侧三角化可能选择另一条对角线，因此按完整面区的顶点集合查找。
    let selected = mesh.selected_vertices_checked(MeshElementKind::Face, &faces, cancel)?;
    let mirrored = mirrored(source, mesh, &selected, cancel)?;
    for (i, face) in mesh.faces().iter().enumerate() {
        check_cancel(cancel)?;
        if face.indices().iter().all(|&v| mirrored(v as usize)) { faces.insert(i); }
    }
    Ok(faces)
}


/// 主动选区优先于对侧衰减带。同级两侧同时命中时保持原来的 +X 主动侧规则。
fn takes_mirror(affected: bool, active: bool, other_active: bool, negative: bool) -> bool {
    !affected || if active == other_active { negative } else { other_active }
}

pub fn sync_native(source: &PreviewSource<'_>, positions: &mut [Vec<Vec3>],
    transforms: &mut [NativePositionTransform], cancel: &AtomicBool) -> Result<(), String> {
    use bevy::math::Mat3;
    let s = Mat3::from_diagonal(Vec3::new(-1.0, 1.0, 1.0));
    let mut targets = HashMap::new();
    for (p, transform) in transforms.iter().enumerate() {
        let vertices = transform.affected.iter().map(|&i| (i, None))
            .chain(transform.weighted.iter().map(|&(i, m)| (i, Some(s * m * s))));
        for (i, matrix) in vertices {
            check_cancel(cancel)?;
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
        for (i, &point) in source.geometry.primitives[p].0.iter().enumerate() {
            check_cancel(cancel)?;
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
