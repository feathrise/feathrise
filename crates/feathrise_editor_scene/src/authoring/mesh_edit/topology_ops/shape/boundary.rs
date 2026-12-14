//! 从有向边界提取闭环。填面与桥接沿既有边的反向缝合，保留每个边界点。

use super::{MeshElementKind, MeshSelection, MeshWork, edge};
use crate::authoring::mesh_edit::topology_ops::mesh::triangulate;
use feathrise_scene_content::MAX_EDITABLE_MESH_FACE_VERTICES;
use std::collections::{BTreeMap, HashMap, HashSet};

pub(super) fn patch(work: &MeshWork, kind: MeshElementKind, selected: &MeshSelection, bridge: bool)
    -> Result<Vec<Vec<usize>>, String> {
    let edges = match kind {
        MeshElementKind::Face => return Err("请选择边界上的边或顶点".into()),
        MeshElementKind::Edge => selected.iter().map(|i| work.edges[i]).map(|[a,b]| edge(a,b)).collect(),
        MeshElementKind::Vertex => HashSet::new(),
    };
    let mut owners = HashMap::new();
    for face in &work.faces {
        for (&a, &b) in face.iter().zip(face.iter().cycle().skip(1)) {
            let pair = edge(a, b);
            if edges.contains(&pair) || kind == MeshElementKind::Vertex && selected.contains(a) && selected.contains(b) {
                owners.entry(pair).and_modify(|value| *value = None).or_insert(Some((b, a)));
            }
        }
    }
    let mut next = BTreeMap::new();
    for (a, b) in owners.into_values().flatten() {
        if next.insert(a, b).is_some() { return Err("所选边界含分叉，不能唯一确定边环".into()); }
    }
    if next.len() != selected.len() { return Err("请只选择完整的开口边界环".into()); }
    let mut rings = Vec::new();
    while let Some((&start, _)) = next.first_key_value() {
        let mut ring = Vec::new();
        let mut v = start;
        loop {
            ring.push(v);
            v = next.remove(&v).ok_or("边界未闭合，请补选缺失的边")?;
            if v == start { break; }
        }
        if ring.len() < 3 { return Err("环至少需要三个顶点".into()); }
        rings.push(ring);
    }
    if !bridge {
        let mut caps = Vec::new();
        for ring in rings {
            if ring.len() <= MAX_EDITABLE_MESH_FACE_VERTICES || !work.quantized {
                caps.push(ring);
            } else {
                // 大边环沿真实边界耳切，不能截断到作者面可存储的角数。
                caps.extend(triangulate(&ring, &work.points)?.into_iter().map(|triangle| triangle.to_vec()));
            }
        }
        return Ok(caps);
    }
    let [a, b] = &mut rings[..] else { return Err("桥接需要两个独立的完整开口边环".into()); };
    // 从 A 的起点寻找另一圈最近的接缝。两圈反向遍历，按环上进度交错推进，
    // 等点数产生四边面，不等点数在多出的边处插入三角过渡。
    b.reverse();
    let distance = |v: usize| work.points[a[0]].distance_squared(work.points[v]);
    let seam = (0..b.len()).min_by(|&i, &j| distance(b[i]).total_cmp(&distance(b[j]))).unwrap();
    b.rotate_left(seam);
    let (n, m) = (a.len(), b.len());
    let (mut i, mut j) = (0, 0);
    let mut caps = Vec::new();
    while i < n || j < m {
        let (u, v) = (a[i % n], b[j % m]);
        let (advance_a, advance_b) = ((i + 1) * m, (j + 1) * n);
        let mut face = vec![u];
        if advance_a <= advance_b { i += 1; face.push(a[i % n]); }
        if advance_b <= advance_a { j += 1; face.push(b[j % m]); }
        face.push(v);
        caps.push(face);
    }
    Ok(caps)
}
