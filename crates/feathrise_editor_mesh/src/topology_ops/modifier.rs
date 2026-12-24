//! 非破坏式修改器的几何求值。只生成一次候选，不通过预览器回读网格。
mod surface;
mod bevel;

use super::{native, shape_native_checked};
use bevy::math::{Mat4, Vec3};
use feathrise_editor_animation_model::data::VertexSource;
use feathrise_editor_mesh_model::{
    MeshElementKind, ModifierStep, ShapeEdit, check_cancel, geometry::WorldMesh,
    selection::MeshSelection, topology::NativePrimitiveTopology as Part,
};
use std::sync::{Arc, atomic::AtomicBool};

type Parts = [(Vec<Vec3>, Vec<u32>)];
type Morph<'a> = Option<&'a [Option<Vec<Vec3>>]>;

pub(in super::super) fn evaluate(parts: &Parts, mesh: &WorldMesh, world: Mat4, step: ModifierStep,
    morph: Morph<'_>, cancel: &AtomicBool) -> Result<Arc<Vec<Part>>, String> {
    use ModifierStep::*;
    check_cancel(cancel)?;
    if matches!(step, Mirror | Subdivision) {
        let action = if matches!(step, Mirror) { ShapeEdit::Mirror } else { ShapeEdit::SubdivisionSurface };
        let selected = MeshSelection::all_checked(mesh.faces().len(), cancel)?;
        return Ok(shape_native_checked(parts, mesh, world, action, MeshElementKind::Face,
            &selected, 0., morph, cancel)?.primitives);
    }
    let mut output = native::original_topology(parts, cancel)?;
    mesh.write_face_groups(&mut output, cancel)?;
    match step {
        Array { count, step } => array(parts, &mut output, count, step, cancel)?,
        Solidify { thickness } => surface::Surface::new(parts, mesh, morph, cancel)?.shell(&mut output, thickness)?,
        Bevel { width, segments } => bevel::round(&surface::Surface::new(parts, mesh, morph, cancel)?,
            &mut output, width, segments)?,
        _ => unreachable!(),
    }
    check_cancel(cancel)?;
    Ok(Arc::new(output))
}

fn array(parts: &Parts, output: &mut [Part], count: u32, step: Vec3, cancel: &AtomicBool) -> Result<(), String> {
    if count < 2 || !step.is_finite() || step == Vec3::ZERO {
        return Err("阵列需要至少两件和非零间距".into());
    }
    // 单个 GLB 的长度字段为 u32。先按最小位置字节数核对，避免损坏的外部配方触发巨大分配。
    if parts.iter().map(|p| p.0.len() as u64).sum::<u64>() > u64::from(u32::MAX) / 12 / u64::from(count) {
        return Err("阵列结果的位置数据超出 GLB 长度范围".into());
    }
    for (source, part) in parts.iter().zip(output) {
        let faces = part.faces.len();
        for i in 1..count {
            check_cancel(cancel)?;
            let delta = (step.as_dvec3() * f64::from(i)).as_vec3();
            append_copy(part, source, faces, false, |_| delta, cancel)?;
        }
    }
    Ok(())
}

/// 阵列与内壳沿用原图元、原角和三角分组。翻面还要反转有向边及编辑面中引用的三角角号。
fn append_copy(part: &mut Part, (points, indices): &(Vec<Vec3>, Vec<u32>), faces: usize,
    flipped: bool, displacement: impl Fn(usize) -> Vec3, cancel: &AtomicBool) -> Result<(), String> {
    let first = u32::try_from(part.positions.len()).map_err(|_| "副本顶点过多")?;
    let previous = part.positions.len() - points.len();
    let start = part.indices.len();
    for (source, &position) in points.iter().enumerate() {
        check_cancel(cancel)?;
        let offset = displacement(source);
        let next = position + offset;
        if !next.is_finite() || ((!flipped || offset != Vec3::ZERO) && next == part.positions[previous + source]) {
            return Err("副本间距或厚度超出当前网格的浮点精度".into());
        }
        part.positions.push(next);
        part.vertices.push(VertexSource::Offset { source, offset, flipped });
    }
    for tri in indices.chunks_exact(3) {
        check_cancel(cancel)?;
        let mut ids = [tri[0], tri[1], tri[2]];
        if flipped {
            let before = ids.map(|v| points[v as usize]);
            let after = ids.map(|v| part.positions[first as usize + v as usize]);
            check_triangle(before, after)?;
            ids.swap(1, 2);
        }
        for id in ids { part.indices.push(first.checked_add(id).ok_or("副本顶点超出 GLB 索引范围")?); }
    }
    for i in 0..faces {
        check_cancel(cancel)?;
        let mut face = part.faces[i].clone();
        for t in &mut face.triangles { *t += start / 3; }
        if flipped { face.boundary[1..].reverse(); }
        for c in &mut face.boundary {
            if flipped { *c = *c / 3 * 3 + [0, 2, 1][*c % 3]; }
            *c += start;
        }
        part.faces.push(face);
    }
    Ok(())
}

/// 同时跨过两条对边时三角法线可能仍朝外，还须逐边检查新边是否已经反向。
fn check_triangle(before: [Vec3; 3], after: [Vec3; 3]) -> Result<(), String> {
    let vectors = |p: [Vec3; 3]| {
        let [a, b, c] = p.map(Vec3::as_dvec3);
        [b-a, c-b, a-c, (b-a).cross(c-a)]
    };
    let old = vectors(before);
    if old[3].length_squared() != 0. && old.into_iter().zip(vectors(after)).any(|(a,b)| a.dot(b) <= 0.) {
        return Err("修改器使网格折叠，请减小厚度或倒角宽度".into());
    }
    Ok(())
}
