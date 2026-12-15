//! 只沿恰有两侧的几何边传播方向。闭壳按实际三角的局部有向体积取外侧，开口片保持多数面的朝向。

use super::{Geometry, HashMap, Issue, MeshSelection, Report, WorldMesh, check_cancel};
use std::sync::atomic::AtomicBool;

struct Side {
    edge: usize,
    face: usize,
    forward: bool,
}

pub(super) fn solve(mesh: &WorldMesh, geometry: &Geometry, mut report: Option<&mut Report>,
    cancel: &AtomicBool) -> Result<MeshSelection, String> {
    let ids = &geometry.ids;
    if let Some(result) = report.as_deref_mut() {
        let mut first = HashMap::new();
        for (index, face) in mesh.faces().iter().enumerate() {
            check_cancel(cancel)?;
            // 同一个环允许起点不同或整体反序；只排序顶点会把不同的凹多边面误认为重复。
            let mut ring: Vec<_> = face.indices().iter().map(|&v| ids[v as usize]).collect();
            let start = (0..ring.len()).min_by_key(|&i| ring[i]).ok_or("空编辑面")?;
            ring.rotate_left(start);
            if ring[1] > ring[ring.len()-1] { ring[1..].reverse(); }
            if let Some(previous) = first.insert(ring, index) {
                result.mark(Issue::Duplicate, previous);
                result.mark(Issue::Duplicate, index);
            }
        }
    }
    let mut edges = HashMap::<[usize; 2], Vec<Side>>::new();
    for (edge, &[a,b]) in mesh.edges().iter().enumerate() {
        check_cancel(cancel)?;
        let (x,y) = (ids[a], ids[b]);
        let sides = edges.entry([x.min(y), x.max(y)]).or_default();
        for face in mesh.edge_faces(edge) {
            let ring = mesh.faces()[face].indices();
            let start = ring.iter().position(|&v| v as usize == a).ok_or("边与编辑面不匹配")?;
            let forward = ring[(start+1) % ring.len()] as usize == b;
            sides.push(Side { edge, face, forward: forward == (x < y) });
        }
    }
    let mut neighbors = vec![Vec::new(); mesh.faces().len()];
    let mut closed = vec![true; mesh.faces().len()];
    for sides in edges.into_values() {
        check_cancel(cancel)?;
        if let [a,b] = sides.as_slice() && a.face != b.face {
            let conflict = a.forward == b.forward;
            neighbors[a.face].push((b.face, conflict));
            neighbors[b.face].push((a.face, conflict));
            if conflict && let Some(result) = report.as_deref_mut() {
                result.mark(Issue::Winding, a.face);
                result.mark(Issue::Winding, b.face);
            }
        } else {
            let issue = if sides.len() == 1 { Issue::Boundary } else { Issue::NonManifold };
            for side in sides {
                closed[side.face] = false;
                if let Some(result) = report.as_deref_mut() { result.mark(issue, side.edge); }
            }
        }
    }

    let mut reversed = vec![None; neighbors.len()];
    let mut output = MeshSelection::default();
    let mut component = Vec::new();
    for root in 0..neighbors.len() {
        if reversed[root].is_some() { continue; }
        let reference = geometry.points[mesh.faces()[root].indices()[0] as usize];
        component.clear();
        component.push(root);
        reversed[root] = Some(false);
        let mut cursor = 0;
        let mut manifold = true;
        let mut swapped = 0;
        let mut volume = 0.;
        while cursor < component.len() {
            check_cancel(cancel)?;
            let face = component[cursor];
            cursor += 1;
            let flip = reversed[face].unwrap();
            manifold &= closed[face];
            swapped += usize::from(flip);
            for &(other, conflict) in &neighbors[face] {
                let target = flip ^ conflict;
                if let Some(direction) = reversed[other] {
                    if direction != target {
                        let Some(result) = report.as_deref_mut() else {
                            return Err("该曲面无法统一绕序，请先检查冲突边或拆开连接".into());
                        };
                        result.mark(Issue::Winding, face);
                        result.mark(Issue::Winding, other);
                        manifold = false;
                    }
                } else {
                    reversed[other] = Some(target);
                    component.push(other);
                }
            }
            if manifold {
                for triangle in mesh.face_triangles(face).ok_or("缺少编辑面三角")? {
                    let [a,b,c] = triangle.map(|i| geometry.points[i] - reference);
                    let relative = a.dot(b.cross(c));
                    volume += if flip { -relative } else { relative };
                }
            }
        }
        // 正反数量相同时，保留固定面序的第一面。多块互不相连的闭壳分别定向。
        let reverse_shell = if manifold && volume != 0. { volume < 0. } else { swapped > component.len() / 2 };
        for &face in &component {
            if reversed[face].unwrap() != reverse_shell { output.insert(face); }
            if manifold && swapped == 0 && volume < 0. && let Some(result) = report.as_deref_mut() {
                result.mark(Issue::Inward, face);
            }
        }
    }
    Ok(output)
}
