//! 单个平面凸面的等宽内插：沿各边真实偏移，创建保留外边界的环带与内面。

use feathrise_editor_mesh_model::{selection::MeshSelection, MeshElementKind};
use super::mesh::{MeshWork, chosen, planar_normal};

/// 共用世界米制等宽内插；原生面片同时返回每个新面的来源面。
pub(super) fn inset_work(
    mut work: MeshWork, kind: MeshElementKind, selected: &MeshSelection, width: f64,
) -> Result<Option<(MeshWork, Vec<usize>)>, String> {
    if !width.is_finite() || width < 0.0 { return Err("内插宽度必须是有限的非负数".into()); }
    if width == 0.0 { return Ok(None); }
    if kind != MeshElementKind::Face { return Err("内插面需要面模式下只选择一个面".into()); }
    let selected = chosen(selected, work.faces.len())?;
    if selected.len() != 1 {
        return Err("内插面首版每次处理一个平面凸面".into());
    }
    let index = selected[0];
    let face = work.faces[index].clone();
    let normal = planar_normal(&face, &work.points)?;
    let angle_tolerance = f64::EPSILON * 16.0;
    let distance_tolerance = {
        (0..face.len()).map(|i| work.points[face[i]].distance(work.points[face[(i + 1) % face.len()]]))
            .fold(0.0_f64, f64::max) * f64::EPSILON * 16.0
    };
    let mut inward = Vec::with_capacity(face.len());
    for i in 0..face.len() {
        let direction = (work.points[face[(i + 1) % face.len()]] - work.points[face[i]])
            .try_normalize()
            .ok_or("面包含零长度边")?;
        inward.push(normal.cross(direction));
    }
    for i in 0..face.len() {
        let previous = inward[(i + face.len() - 1) % face.len()];
        let current = inward[i];
        if normal.dot(previous.cross(current)) < -angle_tolerance {
            return Err("等宽内插目前需要凸面，请先切分凹面".into());
        }
    }
    let mut inner = Vec::with_capacity(face.len());
    for i in 0..face.len() {
        let previous = inward[(i + face.len() - 1) % face.len()];
        let current = inward[i];
        let denominator = 1.0 + previous.dot(current);
        if denominator <= angle_tolerance {
            return Err("内插角度过窄，无法形成有限宽度".into());
        }
        let point = work.points[face[i]] + (previous + current) * (width / denominator);
        if inward
            .iter()
            .enumerate()
            .any(|(edge, normal)| normal.dot(point - work.points[face[edge]]) < width - distance_tolerance)
        {
            return Err("内插宽度使内面翻转或消失，请减小宽度".into());
        }
        inner.push(work.push_point(point)?);
    }
    work.faces[index] = inner.clone(); // cap索引原位，确认后仍能继续内插或挤出该内面。
    let original_faces = work.faces.len();
    let mut rings = Vec::with_capacity(face.len());
    for i in 0..face.len() {
        let next = (i + 1) % face.len();
        rings.push(vec![face[i], face[next], inner[next], inner[i]]);
    }
    let mut parents = (0..original_faces).collect::<Vec<_>>();
    parents.splice(index + 1..index + 1, std::iter::repeat_n(index, rings.len()));
    work.faces.splice(index + 1..index + 1, rings);
    Ok(Some((work, parents)))
}
