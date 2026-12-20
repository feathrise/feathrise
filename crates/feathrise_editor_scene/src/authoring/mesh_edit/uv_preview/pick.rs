//! UV 拾取使用画布内归一化坐标。隐藏对角线不参加选边，框选命中岛的一部分即可选中整岛。

use super::{DVec2, Layout, MeshSelection, Pick, Projection, Request, UvMode, WorldMesh, check_cancel, layout::NONE};
use std::sync::atomic::AtomicBool;

/// 参数区间裁剪同时用于画线和框选。先裁后换算像素，放大后穿过视口的长线仍有界。
pub(super) fn clip(a: DVec2, b: DVec2, min: DVec2, max: DVec2) -> Option<[DVec2; 2]> {
    let delta = b - a;
    let (mut enter, mut exit) = (0.0_f64, 1.0_f64);
    for axis in 0..2 {
        if delta[axis] == 0. {
            if a[axis] < min[axis] || a[axis] > max[axis] { return None; }
        } else {
            let near = (min[axis] - a[axis]) / delta[axis];
            let far = (max[axis] - a[axis]) / delta[axis];
            enter = enter.max(near.min(far));
            exit = exit.min(near.max(far));
            if enter > exit { return None; }
        }
    }
    Some([enter, exit].map(|t| (a + delta * t).clamp(min, max)))
}

fn contains([a, b, c]: [DVec2; 3], p: DVec2) -> bool {
    let area = (b - a).perp_dot(c - a);
    area != 0. && [(a, b), (b, c), (c, a)].into_iter()
        .all(|(s, t)| (t - s).perp_dot(p - s) * area.signum() >= 0.)
}

fn distance_squared(p: DVec2, a: DVec2, b: DVec2) -> f64 {
    let line = b - a;
    if line == DVec2::ZERO { return p.distance_squared(a); }
    let t = ((p - a).dot(line) / line.length_squared()).clamp(0., 1.);
    p.distance_squared(a + line * t)
}

pub(super) fn select(layout: &Layout, mesh: &WorldMesh, camera: Projection, input: &Request,
    pick: Pick, cancel: &AtomicBool) -> Result<MeshSelection, String> {
    let min = pick.start.min(pick.end).as_dvec2();
    let max = pick.start.max(pick.end).as_dvec2();
    let single = min == max;
    let mut nearest = input.radius * input.radius;
    let mut nearest_edge = None;
    let mut hits = MeshSelection::default();
    for (i, source) in mesh.source_faces().iter().enumerate() {
        check_cancel(cancel)?;
        let Some(points) = layout.triangle(source, camera) else { continue; };
        if pick.mode == UvMode::Edge {
            for (side, &edge) in layout.edges[i].iter().enumerate() {
                if edge == NONE { continue; }
                let (a, b) = (points[side], points[(side + 1) % 3]);
                if single {
                    let Some([a, b]) = clip(a, b, DVec2::ZERO, DVec2::ONE) else { continue; };
                    let distance = distance_squared(min, a, b);
                    if distance < nearest {
                        nearest = distance;
                        nearest_edge = Some(edge);
                    }
                } else if clip(a, b, min, max).is_some() { hits.insert(edge); }
            }
            continue;
        }
        let hit = if single { contains(points, min) } else {
            contains(points, (min + max) * 0.5)
                || (0..3).any(|j| clip(points[j], points[(j + 1) % 3], min, max).is_some())
        };
        if !hit { continue; }
        let id = if pick.mode == UvMode::Island { layout.islands[i] }
            else { mesh.triangle_face(i).ok_or("缺少编辑面")? };
        if id == NONE { continue; }
        hits.insert(id);
        if single { break; }
    }
    if let Some(edge) = nearest_edge { hits.insert(edge); }
    let initial = if pick.mode == UvMode::Edge { &input.edges } else { &input.selected };
    let mut result = if pick.extend { initial.clone() } else { MeshSelection::default() };
    if pick.mode == UvMode::Island {
        // 三维视口可只选岛的一部分。Shift 补齐未全选的岛，再次 Shift 才整岛取消。
        let mut incomplete = MeshSelection::default();
        if pick.extend {
            for (i, &island) in layout.islands.iter().enumerate() {
                check_cancel(cancel)?;
                if hits.contains(island) && mesh.triangle_face(i).is_some_and(|face| !initial.contains(face)) {
                    incomplete.insert(island);
                }
            }
        }
        for (i, &island) in layout.islands.iter().enumerate() {
            check_cancel(cancel)?;
            if !hits.contains(island) { continue; }
            let face = mesh.triangle_face(i).ok_or("缺少编辑面")?;
            if !pick.extend || incomplete.contains(island) { result.insert(face); }
            else { result.remove(face); }
        }
    } else if pick.extend {
        for id in hits.iter() {
            check_cancel(cancel)?;
            result.toggle(id);
        }
    } else { result = hits; }
    Ok(result)
}
