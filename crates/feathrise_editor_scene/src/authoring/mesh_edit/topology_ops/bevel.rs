//! 三价凸折边的单段倒角：截短相邻面、修补端面并生成独立倒角面，保持共享边闭壳。

use super::super::{selection::MeshSelection, types::MeshElementKind};
use super::mesh::{MeshWork, chosen, edge, planar_normal, positive_amount};
use bevy::{math::DVec3, prelude::Mat4};
use feathrise_scene_content::ScenePlacementRecord;
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[cfg(test)]
pub(in super::super) fn bevel_record(
    before: &ScenePlacementRecord,
    kind: MeshElementKind,
    selected: &MeshSelection,
    width_meters: f32,
) -> Result<ScenePlacementRecord, String> {
    bevel_record_in(before, kind, selected, width_meters, None)
}

pub(in super::super) fn bevel_record_in(
    before: &ScenePlacementRecord, kind: MeshElementKind, selected: &MeshSelection,
    width_meters: f32, world: Option<Mat4>,
) -> Result<ScenePlacementRecord, String> {
    let width = positive_amount(width_meters, "倒角宽度")?;
    if width == 0.0 {
        return Ok(before.clone());
    }
    if kind != MeshElementKind::Edge {
        return Err("倒角需要在边模式选择凸折边".into());
    }
    let work = MeshWork::from_record_in(before, world)?;
    let mirrored = world.is_some_and(|transform| transform.determinant() < 0.0);
    bevel_work(work, kind, selected, width, mirrored)?.finish_in(before, world)
}

/// 同一个等宽切平面裁剪多边形或三角剖分的闭壳；原面顺序保持不变，新过渡面追加在末尾。
pub(super) fn bevel_work(
    mut work: MeshWork, kind: MeshElementKind, selected: &MeshSelection, width: f64, mirrored: bool,
) -> Result<MeshWork, String> {
    if !width.is_finite() || width <= 0.0 { return Err("倒角宽度必须是有限的正数".into()); }
    if kind != MeshElementKind::Edge { return Err("倒角需要在边模式选择凸折边".into()); }
    let selected = chosen(selected, work.edges.len())?;
    if selected.is_empty() {
        return Err("请先选择需要倒角的边".into());
    }
    let edges = selected
        .into_iter()
        .map(|index| work.edges[index])
        .collect::<Vec<_>>();
    let mut endpoints = BTreeSet::new();
    for &[a, b] in &edges {
        if !endpoints.insert(a) || !endpoints.insert(b) {
            return Err("单段倒角暂不合并共端点边，请分步选择互不接触的边".into());
        }
    }
    for [a, b] in edges {
        bevel_edge(&mut work, a, b, width, mirrored)?;
    }
    Ok(work)
}

fn bevel_edge(work: &mut MeshWork, a: usize, b: usize, width: f64, mirrored: bool) -> Result<(), String> {
    let mut adjacent = Vec::new();
    for (index, face) in work.faces.iter().enumerate() {
        for i in 0..face.len() {
            if edge(face[i], face[(i + 1) % face.len()]) == edge(a, b) {
                adjacent.push((index, i));
            }
        }
    }
    if adjacent.len() != 2 {
        return Err("倒角边必须恰好连接两个面".into());
    }
    if work.faces[adjacent[0].0][adjacent[0].1] != a {
        adjacent.swap(0, 1);
    }
    let [(first, first_edge), (second, second_edge)] = [adjacent[0], adjacent[1]];
    if work.faces[first][first_edge] != a || work.faces[second][second_edge] != b {
        return Err("倒角边的两个面绕序不一致".into());
    }
    let f0 = &work.faces[first];
    let f1 = &work.faces[second];
    let near = [f0[(first_edge + f0.len() - 1) % f0.len()], f1[(second_edge + 2) % f1.len()]];
    let orientation = if mirrored { -1.0 } else { 1.0 };
    for vertex in [a, b] {
        check_corner(work, vertex, [first, second])?;
    }
    let normal0 = planar_normal(f0, &work.points)?;
    let normal1 = planar_normal(f1, &work.points)?;
    let edge_vector = work.points[b] - work.points[a];
    let scale = edge_vector.length().max((work.points[near[0]] - work.points[a]).length())
        .max((work.points[near[1]] - work.points[a]).length());
    let tolerance = scale * f64::EPSILON * 64.0;
    if normal0.dot(work.points[near[1]] - work.points[a]) * orientation >= -tolerance
        || normal1.dot(work.points[near[0]] - work.points[a]) * orientation >= -tolerance {
        return Err("单段倒角目前支持凸折边，不能倒角共面或内凹折边".into());
    }
    let direction = edge_vector.try_normalize().ok_or("倒角边长度为零")?;
    let plane_normal = (normal0 + normal1) * orientation;
    // 同一平面在两邻面上离原边的垂直距离均为 width；镜像只改变壳体绕序。
    let threshold = plane_normal.dot(normal0.cross(direction)) * width;
    if !threshold.is_finite() || threshold >= 0.0 { return Err("倒角平面无效".into()); }
    let origin = work.points[a];
    let mut cuts = HashMap::new();
    let mut boundary = BTreeMap::new();
    let old_faces = std::mem::take(&mut work.faces);
    for face in old_faces {
        if !face.contains(&a) && !face.contains(&b) {
            work.faces.push(face);
            continue;
        }
        let mut clipped = Vec::with_capacity(face.len() + 1);
        let mut crossings = Vec::new();
        for index in 0..face.len() {
            let previous = face[(index + face.len() - 1) % face.len()];
            let current = face[index];
            let previous_cut = previous == a || previous == b;
            let current_cut = current == a || current == b;
            if previous_cut != current_cut {
                let (removed, retained) = if previous_cut { (previous, current) } else { (current, previous) };
                let key = edge(removed, retained);
                let cut = if let Some(&cut) = cuts.get(&key) { cut } else {
                    let start = work.points[removed];
                    let delta = work.points[retained] - start;
                    let denominator = plane_normal.dot(delta);
                    let factor = (threshold - plane_normal.dot(start - origin)) / denominator;
                    if !factor.is_finite() || factor <= 0.0 || factor >= 1.0 - 1e-6 {
                        return Err("倒角宽度越过邻边，请减小宽度".into());
                    }
                    let cut = work.push_point(start + delta * factor)?;
                    cuts.insert(key, cut);
                    cut
                };
                clipped.push(cut);
                crossings.push(cut);
            }
            if !current_cut { clipped.push(current); }
        }
        if clipped.len() < 3 || crossings.len() != 2 || crossings[0] == crossings[1] {
            return Err("倒角端面的拓扑无效".into());
        }
        // 原面边界与新面反向连接；按相邻三角逐段收集可保留其真实对角线。
        let [x, y] = [crossings[0], crossings[1]];
        let forward = (0..clipped.len()).any(|i| clipped[i] == x && clipped[(i + 1) % clipped.len()] == y);
        let (from, to) = if forward { (y, x) } else { (x, y) };
        if boundary.insert(from, to).is_some() { return Err("倒角端面不是闭合流形".into()); }
        work.faces.push(clipped);
    }
    let start = *boundary.keys().next().ok_or("倒角端面为空")?;
    let mut cap = Vec::with_capacity(boundary.len());
    let mut current = start;
    while let Some(next) = boundary.remove(&current) {
        cap.push(current);
        current = next;
    }
    if current != start || !boundary.is_empty() || cap.len() < 3 {
        return Err("倒角端面不是单一闭合环".into());
    }
    work.faces.push(cap);
    Ok(())
}

/// 合并共面三角后判断角点的真实面数，并验证其邻接是一条闭合面环。
fn check_corner(work: &MeshWork, vertex: usize, adjacent: [usize; 2]) -> Result<(), String> {
    let incident = work.faces.iter().enumerate().filter(|(_, face)| face.contains(&vertex))
        .collect::<Vec<_>>();
    let mut neighbors = BTreeMap::<usize, Vec<usize>>::new();
    // 选中边的两侧即使夹角很浅也必须分属两个面；后续凸性检查会排除真正共面。
    let mut planes = if incident.len() == 3 { Vec::new() } else {
        adjacent.into_iter().map(|index| planar_normal(&work.faces[index], &work.points))
            .collect::<Result<Vec<DVec3>, _>>()?
    };
    for &(index, face) in &incident {
        let position = face.iter().position(|&point| point == vertex).expect("已筛选关联面");
        if face.iter().filter(|&&point| point == vertex).count() != 1 {
            return Err("倒角角点存在重复引用".into());
        }
        for other in [face[(position + face.len() - 1) % face.len()], face[(position + 1) % face.len()]] {
            neighbors.entry(other).or_default().push(index);
        }
        if incident.len() != 3 {
            let normal = planar_normal(face, &work.points)?;
            if planes.iter().all(|old| old.dot(normal) < 1.0 - 1e-6) { planes.push(normal); }
        }
    }
    // 原有三价角点直接按拓扑判断，不能因为折边角度很浅而误判成共面。
    if (incident.len() != 3 && planes.len() != 3) || neighbors.values().any(|faces| faces.len() != 2) {
        return Err("单段倒角目前需要边两端各连接三个不同平面，请先处理复杂角点".into());
    }
    let mut links = BTreeMap::<usize, Vec<usize>>::new();
    for pair in neighbors.values() {
        links.entry(pair[0]).or_default().push(pair[1]);
        links.entry(pair[1]).or_default().push(pair[0]);
    }
    let mut visited = BTreeSet::new();
    let mut pending = vec![incident[0].0];
    while let Some(face) = pending.pop() {
        if visited.insert(face) {
            pending.extend(links.get(&face).into_iter().flatten().copied());
        }
    }
    if visited.len() != incident.len() { return Err("倒角角点存在不相连的面环".into()); }
    Ok(())
}
