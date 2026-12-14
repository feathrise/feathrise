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

pub(super) fn sync_scene(movement: &ElementMove, before: &ScenePlacementRecord, mut after: ScenePlacementRecord)
    -> Result<ScenePlacementRecord, String> {
    if !movement.symmetry_x { return Ok(after); }
    let original = before.asset_target.editable_geometry().ok_or("作者网格已变化")?;
    let mut vertices = after.asset_target.editable_geometry().ok_or("候选网格已变化")?.vertices().to_vec();
    let reflect = |[x,y,z]: [i32; 3]| [-x,y,z];
    let mut targets = HashMap::new();
    for i in movement.selected_vertices.iter() {
        let p = original.vertices()[i];
        if p[0] == 0 { vertices[i][0] = 0; }
        else { targets.insert(reflect(p), reflect(vertices[i])); }
    }
    for (i, p) in original.vertices().iter().enumerate() {
        if let Some(&point) = targets.get(p) && (!movement.selected_vertices.contains(i) || p[0] < 0) {
            vertices[i] = point;
        }
    }
    if vertices == original.vertices() { return Ok(before.clone()); }
    after.asset_target = before.asset_target.with_editable_geometry(original.with_vertices(vertices)?)?;
    Ok(after)
}

pub(super) fn sync_native(source: &NativeSource, positions: &mut [Vec<Vec3>],
    transforms: &mut [NativePositionTransform]) -> Result<(), String> {
    let mut targets = HashMap::new();
    for (p, transform) in transforms.iter().enumerate() {
        for &i in &transform.affected {
            let i = i as usize;
            let pair = native_pair(source, p, i);
            if pair[0].x == 0.0 { positions[p][i].x = 0.0; }
            else { targets.insert(pair.map(|v| point_key(mirror(v))), mirror(positions[p][i])); }
        }
    }
    for (p, transform) in transforms.iter_mut().enumerate() {
        let selected = transform.affected.iter().copied().collect::<HashSet<_>>();
        for (i, &point) in source.primitives[p].0.iter().enumerate() {
            let Some(&target) = targets.get(&native_pair(source, p, i).map(point_key)) else { continue; };
            if selected.contains(&(i as u32)) && point.x > 0.0 { continue; }
            transform.mirrored.push(i as u32);
            positions[p][i] = target;
        }
        // 若双侧都选中，以局部 +X 为主动侧。对侧不能再应用一次主动侧方向变换。
        transform.affected.retain(|i| transform.mirrored.binary_search(i).is_err());
    }
    Ok(())
}
