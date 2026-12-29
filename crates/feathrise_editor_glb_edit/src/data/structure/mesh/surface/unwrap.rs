//! 自动投影、沿缝展开、选岛和打包共用源三角的反向半边邻接。面角始终指向原图元的索引流。
#[path = "conformal.rs"]
mod conformal;

use super::{Layout, MeshSurfaceEdit, Parts, check_cancel};
use super::super::EditFace;
use bevy::math::{DVec2, DVec3};
use std::{collections::{HashMap, HashSet}, sync::atomic::AtomicBool};

type Key = (usize, usize);
type Edge = [[u32; 3]; 2];

struct Face {
    key: Key,
    points: [DVec3; 3],
    normal: DVec3,
    // 每个有向边只记对面反向边的起始角编号，3 * 邻面号 + 面内角号。
    links: [Option<usize>; 3],
}

enum Incidence {
    One(usize),
    Two(usize, usize),
    NonManifold,
}

fn connect(faces: &mut [Face], a: usize, b: usize, parts: &Parts, existing: bool) {
    let (left, right) = (&faces[a / 3], &faces[b / 3]);
    let (i, j) = (a % 3, b % 3);
    if a / 3 == b / 3 || left.points[i] != right.points[(j + 1) % 3]
        || left.points[(i + 1) % 3] != right.points[j] { return; }
    if existing {
        let uv = |f: &Face, k: usize| {
            let part = &parts[&f.key.0];
            part.uv.as_ref().unwrap()[part.corners(f.key.1)[k]]
        };
        if uv(left, i) != uv(right, (j + 1) % 3) || uv(left, (i + 1) % 3) != uv(right, j) { return; }
    }
    faces[a / 3].links[i] = Some(b);
    faces[b / 3].links[j] = Some(a);
}

fn groups(parts: &Parts, polygons: &[EditFace], seams: &[Key], mode: &MeshSurfaceEdit, cancel: &AtomicBool)
    -> Result<(Vec<Face>, Vec<Vec<usize>>), String>
{
    let existing = matches!(mode, MeshSurfaceEdit::Pack);
    let mut faces = Vec::new();
    let seams = seams.iter().copied().collect::<HashSet<_>>();
    let mut edges = HashMap::<Edge, Incidence>::new();
    for (&primitive, part) in parts {
        if existing && part.uv.is_none() { return Err("选面没有 UV，请先展开".into()); }
        for &triangle in &part.selected {
            if faces.len() % 4096 == 0 { check_cancel(Some(cancel))?; }
            let vertices = part.corners(triangle).map(|i| part.positions[i]);
            let [a, b, c] = vertices.map(|p| p.as_dvec3());
            let normal = (b - a).cross(c - a);
            let id = faces.len();
            faces.push(Face { key: (primitive, triangle), points: [a,b,c], normal, links: [None; 3] });
            if normal == DVec3::ZERO {
                if existing { continue; }
                return Err("请取消选择退化面再展开 UV".into());
            }
            let points = vertices.map(|p| p.to_array().map(|v| if v == 0. { 0 } else { v.to_bits() }));
            for i in 0..3 {
                let (a, b) = (points[i], points[(i + 1) % 3]);
                let edge = if a < b { [a,b] } else { [b,a] };
                let corner = 3 * id + i;
                edges.entry(edge).and_modify(|entry| {
                    *entry = match *entry {
                        Incidence::One(first) => Incidence::Two(first, corner),
                        _ => Incidence::NonManifold,
                    };
                }).or_insert(Incidence::One(corner));
            }
        }
    }
    let marked = |face: &Face, corner| seams.contains(&(face.key.0, face.key.1 * 3 + corner % 3));
    for incidence in edges.into_values() {
        if let Incidence::Two(a,b) = incidence
            && !marked(&faces[a/3], a) && !marked(&faces[b/3], b)
        {
            connect(&mut faces, a, b, parts, existing);
        }
    }
    // 多边面的组成三角以整体面积法线投影。即使另一重叠表面共用了内对角线，内部仍只连接本面。
    if !polygons.is_empty() {
        let at = faces.iter().enumerate().map(|(i,f)| (f.key, i)).collect::<HashMap<_,_>>();
        for polygon in polygons {
            let ids = polygon.triangles.iter().filter_map(|&t| at.get(&(polygon.primitive,t)).copied()).collect::<Vec<_>>();
            if ids.is_empty() { continue; }
            let normal = ids.iter().map(|&i| faces[i].normal).sum::<DVec3>();
            for (n, &id) in ids.iter().enumerate() {
                if matches!(mode, MeshSurfaceEdit::Unwrap) { faces[id].normal = normal; }
                for i in 0..3 {
                    if faces[id].links[i].is_some() { continue; }
                    for &other in &ids[..n] {
                        for j in 0..3 {
                            if faces[other].links[j].is_none() {
                                connect(&mut faces, id*3+i, other*3+j, parts, existing);
                            }
                        }
                    }
                }
            }
        }
    }
    if matches!(mode, MeshSurfaceEdit::Unwrap) {
        for face in &mut faces {
            face.normal = face.normal.try_normalize().ok_or("多边面没有有效投影方向")?;
        }
    }
    let mut seen = vec![false; faces.len()];
    let mut islands = Vec::new();
    for first in 0..faces.len() {
        if seen[first] { continue; }
        seen[first] = true;
        let mut island = vec![first];
        let mut cursor = 0;
        while cursor < island.len() {
            if cursor % 4096 == 0 { check_cancel(Some(cancel))?; }
            for link in faces[island[cursor]].links.into_iter().flatten() {
                let adjacent = link / 3;
                // 仅自动投影与起始面比较，避免逐边公差累积。按缝展开允许跨越折角。
                if !seen[adjacent] && (!matches!(mode, MeshSurfaceEdit::Unwrap)
                    || faces[first].normal.dot(faces[adjacent].normal) >= 1. - 8. * f32::EPSILON as f64)
                {
                    island.push(adjacent);
                    seen[adjacent] = true;
                }
            }
            cursor += 1;
        }
        islands.push(island);
    }
    Ok((faces, islands))
}

pub(super) fn islands(parts: &Parts, polygons: &[EditFace], seams: &[Key], cancel: &AtomicBool)
    -> Result<Vec<Vec<Key>>, String>
{
    let (faces, islands) = groups(parts, polygons, seams, &MeshSurfaceEdit::Pack, cancel)?;
    Ok(islands.into_iter().map(|ids| ids.into_iter().map(|i| faces[i].key).collect()).collect())
}

pub(super) fn layout(parts: &Parts, polygons: &[EditFace], seams: &[Key], mode: MeshSurfaceEdit,
    cancel: &AtomicBool) -> Result<Layout, String>
{
    let (faces, islands) = groups(parts, polygons, seams, &mode, cancel)?;
    if islands.is_empty() { return Err("请先选择要编辑的面".into()); }
    let mut uv = vec![[DVec2::ZERO; 3]; faces.len()];
    match mode {
        MeshSurfaceEdit::Pack => {
            for (id, face) in faces.iter().enumerate() {
                let part = &parts[&face.key.0];
                uv[id] = part.corners(face.key.1).map(|i| part.uv.as_ref().unwrap()[i].as_dvec2());
            }
        }
        MeshSurfaceEdit::UnwrapSeams => conformal::unfold(&faces, &islands, &mut uv, cancel)?,
        MeshSurfaceEdit::Unwrap => {
            for ids in &islands {
                let normal = faces[ids[0]].normal;
                let up = if normal.y.abs() > 0.99 { DVec3::NEG_Z } else { DVec3::Y };
                let u = up.cross(normal).normalize();
                let v = u.cross(normal); // glTF 的 V 轴向下。
                let origin = faces[ids[0]].points[0];
                for &i in ids {
                    uv[i] = faces[i].points.map(|p| DVec2::new((p - origin).dot(u), (p - origin).dot(v)));
                }
            }
        }
        _ => unreachable!("仅处理 UV 坐标布局"),
    }
    let layout = arrange(&faces, &islands, &uv, matches!(mode, MeshSurfaceEdit::Unwrap), cancel)?;
    // 重新打包的输入已量化为 f32。仅当整份结果都只有单精度舍入差异时放弃写回，不逐角钳制形状。
    if matches!(mode, MeshSurfaceEdit::Pack) && faces.iter().zip(&uv).all(|(face, old)|
        layout[&face.key].iter().zip(old).all(|(new, p)| new.abs_diff_eq(p.as_vec2(), 2. * f32::EPSILON)))
    {
        return Ok(Layout::new());
    }
    Ok(layout)
}

// 自动展开沿用各占一格的预览。打包和沿缝展开共享单一比例，避免各岛独立拉大导致相对纹素密度变化。
fn arrange(faces: &[Face], islands: &[Vec<usize>], uv: &[[DVec2; 3]], grid: bool, cancel: &AtomicBool)
    -> Result<Layout, String>
{
    let mut rects = Vec::with_capacity(islands.len());
    for ids in islands {
        let (mut min, mut max) = (uv[ids[0]][0], uv[ids[0]][0]);
        for &id in ids {
            let [a,b,c] = uv[id];
            if !grid && (b-a).perp_dot(c-a) == 0. { return Err("UV 三角形已退化，请先重新展开".into()); }
            for p in uv[id] {
                min = min.min(p);
                max = max.max(p);
            }
        }
        rects.push((min, max - min));
    }
    let columns = (islands.len() as f64).sqrt().ceil() as usize;
    let cell = DVec2::new(1. / columns as f64, 1. / islands.len().div_ceil(columns) as f64);
    let mut offsets = vec![DVec2::ZERO; islands.len()];
    let mut scale = 1.;
    if !grid {
        let pad = 0.04 / columns as f64;
        let extent = rects.iter().map(|(_, size)| size.max_element()).fold(0., f64::max);
        let mut order = (0..islands.len()).collect::<Vec<_>>();
        order.sort_unstable_by(|&a,&b| rects[b].1.y.total_cmp(&rects[a].1.y));
        // f32 存盘后，不同行的等高岛会出现几个尾数位的差异。按最长边容差归组，
        // 再恢复源面序，避免重复排列交换行。每组只和组首比较，细长岛也不会逐个累积误差。
        let tolerance = extent * 8. * f64::from(f32::EPSILON);
        let mut start = 0;
        for end in 1..=order.len() {
            if end == order.len() || rects[order[start]].1.y - rects[order[end]].1.y > tolerance {
                order[start..end].sort_unstable();
                start = end;
            }
        }
        let mut place = |scale: f64| {
            let mut row = DVec2::ZERO;
            let mut height: f64 = 0.;
            for &id in &order {
                let size = rects[id].1 * scale + DVec2::splat(2. * pad);
                if row.x + size.x > 1. { row.x = 0.; row.y += height; height = 0.; }
                if size.x > 1. || row.y + size.y > 1. { return false; }
                offsets[id] = row + DVec2::splat(pad);
                row.x += size.x;
                height = height.max(size.y);
            }
            true
        };
        // 按高度降序逐行放置，二分到单精度尾数，最后用成功的比例完整重算一次。
        let mut high = 1. / extent;
        scale = 0.;
        for _ in 0..f32::MANTISSA_DIGITS {
            check_cancel(Some(cancel))?;
            let mid = (high + scale) * 0.5;
            if place(mid) { scale = mid; } else { high = mid; }
        }
        if scale <= 0. || !place(scale) { return Err("所选 UV 岛无法排入单位方格".into()); }
    }
    let mut result = Layout::new();
    for (slot, ids) in islands.iter().enumerate() {
        let (min, size) = rects[slot];
        if grid {
            scale = 0.92 / (size / cell).max_element();
            let center = cell * DVec2::new((slot % columns) as f64 + 0.5, (slot / columns) as f64 + 0.5);
            offsets[slot] = center - size * (0.5 * scale);
        }
        for &id in ids {
            let mapped = uv[id].map(|p| (offsets[slot] + (p - min) * scale).as_vec2());
            let [a,b,c] = mapped.map(|p| p.as_dvec2());
            if !grid && (b-a).perp_dot(c-a) == 0. { return Err("UV 岛过小，请分批展开或打包".into()); }
            result.insert(faces[id].key, mapped);
        }
    }
    Ok(result)
}
