//! 场景与 GLB 共用的环切传播；按实际三角面或四边面选择出边并保留原面来源。

use super::{mesh::{MeshWork, chosen, edge}, subdivide::append_quantized};
use crate::authoring::mesh_edit::{selection::MeshSelection, types::MeshElementKind};
use std::collections::{BTreeMap, HashMap, VecDeque};

/// 从种子边两侧传播：四边面穿过相对边，三角面交替转向，开放边自然结束。
/// 每个结果面保留父面身份，原生图元据此恢复自己的 UV、蒙皮和形态数据。
pub(super) fn loop_cut_work(
    mut work: MeshWork, kind: MeshElementKind, selected: &MeshSelection, factor: f32,
) -> Result<Option<(MeshWork, Vec<usize>, MeshSelection)>, String> {
    if !factor.is_finite() || !(0.0..=1.0).contains(&factor) {
        return Err("环切位置必须在0～1之间".into());
    }
    if factor == 0.0 || factor == 1.0 { return Ok(None); }
    if kind != MeshElementKind::Edge { return Err("环切需要在边模式选择一条种子边".into()); }
    let selected = chosen(selected, work.edges.len())?;
    if selected.len() != 1 { return Err("环切每次需要一条种子边".into()); }
    let mut incident = HashMap::<[usize; 2], Vec<(usize, usize)>>::new();
    for (face_index, face) in work.faces.iter().enumerate() {
        for side in 0..face.len() {
            incident.entry(edge(face[side], face[(side + 1) % face.len()])).or_default().push((face_index, side));
        }
    }
    let seed = work.edges[selected[0]];
    let faces = incident.get(&seed).ok_or("种子边没有相邻面")?;
    if faces.len() > 2 { return Err("环切路径经过非流形边，无法确定连续面".into()); }
    let mut queue = faces.iter().map(|&(face, side)| (face, side, true)).collect::<VecDeque<_>>();
    let mut cuts = BTreeMap::from([(seed, f64::from(factor))]);
    let mut routes = vec![None; work.faces.len()];
    while let Some((face_index, side, forward)) = queue.pop_front() {
        let face = &work.faces[face_index];
        let incoming = edge(face[side], face[(side + 1) % face.len()]);
        let next_side = match face.len() {
            3 => (side + if forward { 1 } else { 2 }) % 3,
            4 => (side + 2) % 4,
            _ => return Err("环切路径遇到三角或四边以外的面，请改用切割或整理拓扑".into()),
        };
        let outgoing = edge(face[next_side], face[(next_side + 1) % face.len()]);
        let route = if incoming < outgoing { [incoming, outgoing] } else { [outgoing, incoming] };
        if let Some(previous) = routes[face_index] {
            if previous != route { return Err("环切路径在同一面交叉，请选择其他种子边".into()); }
            continue;
        }
        routes[face_index] = Some(route);
        let amount = cuts[&incoming];
        let local = if face[side] == incoming[0] { amount } else { 1.0 - amount };
        let next_local = 1.0 - local;
        let next_amount = if face[next_side] == outgoing[0] { next_local } else { 1.0 - next_local };
        if let Some(previous) = cuts.get(&outgoing) {
            // 闭环经两种方向到达同一点只允许浮点舍入差，不静默合并不同切点。
            if (previous - next_amount).abs() > f64::EPSILON * 8.0 {
                return Err("环切路径回到同一边时切点不一致".into());
            }
        } else {
            cuts.insert(outgoing, next_amount);
        }
        let adjacent = &incident[&outgoing];
        if adjacent.len() > 2 { return Err("环切路径经过非流形边，无法确定连续面".into()); }
        if let Some(&(next_face, next_side)) = adjacent.iter().find(|&&(next, _)| next != face_index) {
            // 四边面等于连续两次转向；跨过它时保留三角带的交替状态。
            queue.push_back((next_face, next_side, if face.len() == 3 { !forward } else { forward }));
        }
    }

    let mut points = BTreeMap::new();
    let mut selected = MeshSelection::default();
    for (&[a, b], &amount) in &cuts {
        let point = work.push_point(work.points[a].lerp(work.points[b], amount))?;
        points.insert([a, b], point);
        selected.insert(point);
    }
    let old_faces = std::mem::take(&mut work.faces);
    let mut result = Vec::new();
    let mut parents = Vec::new();
    for (parent, face) in old_faces.into_iter().enumerate() {
        let start = result.len();
        if routes[parent].is_none() {
            result.push(face);
        } else {
            let hits = (0..face.len()).filter_map(|side| points.get(&edge(face[side], face[(side + 1) % face.len()]))
                .map(|&point| (side, point))).collect::<Vec<_>>();
            let [(first, a), (second, b)] = hits.as_slice() else {
                return Err("环切路径在面内的切点不一致".into());
            };
            let mut left = vec![*a];
            left.extend(face[first + 1..=*second].iter().copied());
            left.push(*b);
            let mut right = vec![*b];
            right.extend(face[second + 1..].iter().chain(&face[..=*first]).copied());
            right.push(*a);
            append_quantized(&mut result, left, &work)?;
            append_quantized(&mut result, right, &work)?;
        }
        parents.extend(std::iter::repeat_n(parent, result.len() - start));
    }
    work.faces = result;
    Ok(Some((work, parents, selected)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::math::DVec3;

    fn strip() -> MeshWork {
        MeshWork {
            points: vec![DVec3::new(0.0, 0.0, 0.0), DVec3::new(1.0, 0.0, 0.0),
                DVec3::new(0.0, 1.0, 0.0), DVec3::new(1.0, 1.0, 0.0),
                DVec3::new(0.0, 2.0, 0.0), DVec3::new(1.0, 2.0, 0.0)],
            faces: vec![vec![0, 1, 2], vec![2, 1, 3], vec![2, 3, 4], vec![4, 3, 5]],
            edges: vec![[0, 1]], quantized: false,
        }
    }

    #[test]
    fn follows_real_triangle_edges_across_strip_and_stops_at_boundary() {
        let (work, parents, selected) = loop_cut_work(strip(), MeshElementKind::Edge,
            &MeshSelection::single(0), 0.25).unwrap().unwrap();
        assert_eq!(selected.len(), 5);
        assert_eq!(work.points.len(), 11);
        assert_eq!(work.faces.len(), 8);
        assert_eq!(parents, [0, 0, 1, 1, 2, 2, 3, 3]);
        assert_eq!(work.faces.iter().filter(|face| face.len() == 4).count(), 4);
        assert_eq!(work.points[6], DVec3::new(0.25, 0.0, 0.0));
    }

    #[test]
    fn rejects_non_manifold_seed_without_changing_source() {
        let mut work = strip();
        work.faces.push(vec![1, 0, 3]);
        work.faces.push(vec![0, 1, 4]);
        let error = loop_cut_work(work, MeshElementKind::Edge, &MeshSelection::single(0), 0.5)
            .err().unwrap();
        assert!(error.contains("非流形"));
    }

    #[test]
    fn open_quad_strip_finishes_at_both_boundaries() {
        let work = MeshWork {
            points: vec![DVec3::ZERO, DVec3::X, DVec3::new(1.0, 1.0, 0.0), DVec3::Y],
            faces: vec![vec![0, 1, 2, 3]], edges: vec![[0, 1]], quantized: false,
        };
        let (work, parents, selected) = loop_cut_work(work, MeshElementKind::Edge,
            &MeshSelection::single(0), 0.25).unwrap().unwrap();
        assert_eq!(selected.len(), 2);
        assert_eq!(parents, [0, 0]);
        assert!(work.faces.iter().all(|face| face.len() == 4));
        assert!(work.points.iter().any(|point| point.abs_diff_eq(DVec3::new(0.25, 0.0, 0.0), 1e-12)));
        assert!(work.points.iter().any(|point| point.abs_diff_eq(DVec3::new(0.25, 1.0, 0.0), 1e-12)));
    }

    #[test]
    fn mixed_triangle_quad_strip_uses_the_same_continuous_path() {
        let work = MeshWork {
            points: vec![DVec3::ZERO, DVec3::X, DVec3::Y, DVec3::new(1.0, 1.0, 0.0),
                DVec3::new(0.0, 2.0, 0.0), DVec3::new(1.0, 2.0, 0.0), DVec3::new(0.5, 3.0, 0.0)],
            faces: vec![vec![0, 1, 2], vec![2, 1, 3], vec![2, 3, 5, 4], vec![4, 5, 6]],
            edges: vec![[0, 1]], quantized: false,
        };
        let (work, parents, selected) = loop_cut_work(work, MeshElementKind::Edge,
            &MeshSelection::single(0), 0.25).unwrap().unwrap();
        assert_eq!(selected.len(), 5);
        assert_eq!(parents, [0, 0, 1, 1, 2, 2, 3, 3]);
        assert!(selected.iter().any(|index| (work.points[index].y - 2.0).abs() < 1e-12));
        assert!(selected.iter().any(|index| work.points[index].y > 2.0));
    }

    #[test]
    fn unrelated_different_face_does_not_change_triangle_path() {
        let mut work = strip();
        work.points.extend([DVec3::new(10.0, 0.0, 0.0), DVec3::new(11.0, 0.0, 0.0),
            DVec3::new(11.0, 1.0, 0.0), DVec3::new(10.0, 1.0, 0.0)]);
        work.faces.push(vec![6, 7, 8, 9]);
        let (work, parents, selected) = loop_cut_work(work, MeshElementKind::Edge,
            &MeshSelection::single(0), 0.25).unwrap().unwrap();
        assert_eq!(selected.len(), 5);
        assert_eq!(work.faces.last().unwrap(), &[6, 7, 8, 9]);
        assert_eq!(parents.last(), Some(&4));
    }
}
