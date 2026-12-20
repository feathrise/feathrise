//! 写入新多边面并同步压紧顶点和属性角，所有建模操作共享相同的图元重排规则。
use bevy::math::Vec3;
use feathrise_editor_animation_model::data::{EditFace, VertexSource};
use feathrise_editor_mesh_model::{check_cancel, topology::NativePrimitiveTopology};
use std::sync::atomic::AtomicBool;

/// 删除、焊接、重拓扑都会压紧三角序号。局部变化不能破坏同图元中其余多边面。
pub(super) fn remap_faces(part: &mut NativePrimitiveTopology, indices: &[Option<usize>]) {
    part.faces.retain_mut(|face| {
        for t in &mut face.triangles {
            let Some(new) = indices[*t] else { return false; };
            *t = new;
        }
        for c in &mut face.boundary { *c = indices[*c / 3].unwrap() * 3 + *c % 3; }
        true
    });
}

/// 记录即将写入的三角组。面边界和原图元角只在这里建立一次对应。
pub(super) fn record_face(part: &mut NativePrimitiveTopology, primitive: usize, ring: &[usize],
    triangles: &[[usize; 3]]) -> Result<(), String> {
    if ring.len() <= 3 || ring.len() > feathrise_scene_content::MAX_EDITABLE_MESH_FACE_VERTICES {
        return Ok(());
    }
    let offset = part.indices.len();
    let mut boundary = ring.iter().map(|v| triangles.iter().flatten().position(|p| p == v)
        .map(|i| offset + i).ok_or("三角化遗漏了边界角")).collect::<Result<Vec<_>, _>>()?;
    if ring.len() == 4 && !triangles.iter().all(|t| t.contains(&ring[0])) { boundary.rotate_left(1); }
    part.faces.push(EditFace {
        primitive, triangles: (offset / 3..offset / 3 + triangles.len()).collect(), boundary,
    });
    Ok(())
}

pub(super) fn push_quad(part: &mut NativePrimitiveTopology, primitive: usize, [a, b, c, d]: [u32; 4]) {
    let i = part.indices.len();
    part.faces.push(EditFace {
        primitive, triangles: vec![i / 3, i / 3 + 1], boundary: vec![i, i + 1, i + 2, i + 5],
    });
    part.indices.extend_from_slice(&[a, b, c, a, c, d]);
}

/// 删除和挤出后只回收本次失去引用的角；原始文件自带的孤点保留其原生属性。
/// 新面身份指向候选角表，必须同步重排，原角属性来源则继续指向输入图元。
pub(super) fn compact(part: &mut NativePrimitiveTopology, original: &(Vec<Vec3>, Vec<u32>),
    mut offsets: Option<&mut Vec<Vec3>>, mut work_vertices: Option<&mut Vec<usize>>,
    cancel: &AtomicBool, drop_loose: impl Fn(usize) -> bool,
) -> Result<(), String> {
    let mut used = vec![false; part.positions.len()];
    for (i, slot) in used[..original.0.len()].iter_mut().enumerate() {
        check_cancel(cancel)?;
        *slot = !drop_loose(i);
    }
    for &i in &original.1 { check_cancel(cancel)?; used[i as usize] = false; }
    for &i in &part.indices { check_cancel(cancel)?; used[i as usize] = true; }
    if used.iter().all(|&v| v) { return Ok(()); }
    let mut remap = vec![0; used.len()];
    let mut next = 0;
    for (i, keep) in used.into_iter().enumerate() {
        check_cancel(cancel)?;
        if !keep { continue; }
        remap[i] = next as u32;
        part.vertices.swap(next, i);
        part.positions.swap(next, i);
        if let Some(ids) = work_vertices.as_mut() { ids.swap(next, i); }
        if let Some(values) = offsets.as_mut() { values.swap(next, i); }
        next += 1;
    }
    part.vertices.truncate(next);
    part.positions.truncate(next);
    if let Some(ids) = work_vertices { ids.truncate(next); }
    if let Some(values) = offsets { values.truncate(next); }
    for index in &mut part.indices { check_cancel(cancel)?; *index = remap[*index as usize]; }
    for vertex in &mut part.vertices {
        check_cancel(cancel)?;
        match vertex {
            VertexSource::Extruded { side: Some(side), .. } => side.corners = side.corners.map(|i| remap[i as usize]),
            VertexSource::Beveled(corner) => corner.triangle = corner.triangle.map(|i| remap[i as usize]),
            _ => {}
        }
    }
    Ok(())
}
