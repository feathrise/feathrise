//! 把选中的共面连片沿硬边分岛，正交投影并在单位 UV 内排布。所有计算都使用源局部坐标。

use super::{Layout, Parts, Vec2, Vec3};
use std::collections::HashMap;

struct Triangle {
    key: (usize, usize),
    points: [Vec3; 3],
    normal: Vec3,
    neighbours: Vec<usize>,
}

type Edge = [[u32; 3]; 2];

pub(super) fn layout(parts: &Parts, polygons: &[super::super::EditFace]) -> Result<Layout, String> {
    let mut faces = Vec::new();
    let mut edges = HashMap::<Edge, Vec<(usize, bool)>>::new();
    for (&index, part) in parts {
        for &face in &part.selected {
            let points = part.corners(face).map(|i| part.positions[i]);
            let [a, b, c] = points.map(|point| point.as_dvec3());
            let normal = (b - a).cross(c - a).try_normalize().ok_or("请取消选择退化面再展开 UV")?.as_vec3();
            let keys = points.map(|p| p.to_array().map(|v| if v == 0. { 0 } else { v.to_bits() }));
            for i in 0..3 {
                let (a, b) = (keys[i], keys[(i + 1) % 3]);
                let edge = if a < b { [a, b] } else { [b, a] };
                edges.entry(edge).or_default().push((faces.len(), a < b));
            }
            faces.push(Triangle { key: (index, face), points, normal, neighbours: Vec::new() });
        }
    }
    // 折角四边面仍然是一张编辑面，按整面投影，不能在不可见的对角线上切开 UV。
    if !polygons.is_empty() {
        let at = faces.iter().enumerate().map(|(i, f)| (f.key, i)).collect::<HashMap<_,_>>();
        for face in polygons {
            let ids = face.triangles.iter().filter_map(|&t| at.get(&(face.primitive,t)).copied()).collect::<Vec<_>>();
            if ids.is_empty() { continue; }
            let normal = ids.iter().map(|&i| {
                let [a,b,c] = faces[i].points.map(|v| v.as_dvec3());
                (b-a).cross(c-a)
            }).sum::<bevy::math::DVec3>().try_normalize().ok_or("多边面没有有效投影方向")?.as_vec3();
            for &id in &ids {
                faces[id].normal = normal;
                if id != ids[0] {
                    faces[id].neighbours.push(ids[0]);
                    faces[ids[0]].neighbours.push(id);
                }
            }
        }
    }
    // 精确重合且反向共边才跨原 UV 拆点缝合。重叠面、非流形边不强行连接。
    for incidence in edges.values() {
        if let [(a, forward), (b, other)] = incidence.as_slice() && forward != other {
            faces[*a].neighbours.push(*b);
            faces[*b].neighbours.push(*a);
        }
    }
    let mut marked = vec![false; faces.len()];
    let mut islands = Vec::new();
    for first in 0..faces.len() {
        if marked[first] { continue; }
        marked[first] = true;
        let mut island = vec![first];
        let mut cursor = 0;
        while cursor < island.len() {
            for &adjacent in &faces[island[cursor]].neighbours {
                // 和起始平面比较，浮点容差不能逐边累积成整圈曲面。
                if !marked[adjacent] && faces[first].normal.dot(faces[adjacent].normal) >= 1. - 8. * f32::EPSILON {
                    island.push(adjacent);
                    marked[adjacent] = true;
                }
            }
            cursor += 1;
        }
        islands.push(island);
    }
    let columns = (islands.len() as f64).sqrt().ceil() as usize;
    let rows = islands.len().div_ceil(columns);
    let cell = Vec2::new(1. / columns as f32, 1. / rows as f32);
    let mut result = Layout::new();
    for (slot, island) in islands.iter().enumerate() {
        let origin = faces[island[0]].points[0];
        let normal = faces[island[0]].normal;
        let up = if normal.y.abs() > 0.99 { Vec3::NEG_Z } else { Vec3::Y };
        let u = up.cross(normal).normalize();
        let v = u.cross(normal); // glTF 纹理以左上为原点，正面朝向观察者时 V 向下。
        let project = |point: Vec3| Vec2::new((point - origin).dot(u), (point - origin).dot(v));
        let (mut min, mut max) = (Vec2::ZERO, Vec2::ZERO);
        for &i in island {
            for point in faces[i].points.map(project) {
                min = min.min(point);
                max = max.max(point);
            }
        }
        // 等比缩放，每侧留出格宽的 4% 供纹理过滤，避免相邻岛边界重合。
        let scale = 0.92 / ((max - min) / cell).max_element();
        let center = cell * Vec2::new((slot % columns) as f32 + 0.5, (slot / columns) as f32 + 0.5);
        for &i in island {
            result.insert(faces[i].key, faces[i].points.map(|p| center + (project(p) - (min + max) * 0.5) * scale));
        }
    }
    Ok(result)
}
