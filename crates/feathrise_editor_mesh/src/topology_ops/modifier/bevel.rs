//! 整体倒角先偏移相交面，沿每条真实折边生成圆弧带，再补共享端点。不能逐条切掉公共角。
use super::{Part, check_cancel, check_triangle, surface::Surface};
use feathrise_editor_animation_model::data::VertexSource;
use feathrise_editor_mesh_model::geometry::point_key;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
struct Junction {
    sign: i8,
    folds: usize,
}

pub(super) fn round(s: &Surface<'_>, output: &mut [Part], width: f32, segments: u32) -> Result<(), String> {
    if !width.is_finite() || width <= 0. || segments == 0 { return Err("倒角宽度和段数必须为正".into()); }
    let mut junctions = (0..s.corners.len()).map(|_| Junction::default()).collect::<Vec<_>>();
    let mut folds = Vec::new();
    for e in &s.edges {
        check_cancel(s.cancel)?;
        let Some(right) = e.right else { continue; };
        let (a, b) = (s.normals[e.left], s.normals[right]);
        if a.dot(b) >= 1. - 1e-12 { continue; } // 忽略三角对角线和共面布线。
        let turn = a.cross(b).dot(s.work.points[e.b] - s.work.points[e.a]);
        if turn == 0. { return Err("倒角无法区分折边的内外侧".into()); }
        let sign = if turn > 0. { 1 } else { -1 };
        for v in [e.a, e.b] {
            let j = &mut junctions[v];
            if j.sign != 0 && j.sign != sign {
                return Err("同一角点同时包含内凹和外凸折边，请先分开处理".into());
            }
            j.sign = sign;
            j.folds += 1;
        }
        folds.push((e, right));
    }
    if folds.is_empty() { return Err("倒角需要至少一条非共面的折边，可先对平面实体化".into()); }
    if folds.len() as u64 > u64::from(u32::MAX) / (6 * 12) / u64::from(segments) {
        return Err("倒角带位置数据超出 GLB 长度范围".into());
    }
    let radius = |v: usize| f64::from(width) * f64::from(junctions[v].sign);
    let face_offset = |v: usize, f: usize| {
        let d = s.corners[v].miter;
        let n = s.corners[v].plane(s.normals[f]).expect("面法线已按角点登记");
        ((n * d.dot(n) - d) * radius(v)).as_vec3()
    };
    // 对同一原角只在偏移不同时拆点。保留原有 UV 拆点、图元槽和三角分组。
    let mut indices = HashMap::new();
    let mut seen = HashSet::new();
    for face in 0..s.work.faces.len() {
        for t in s.mesh.face_triangle_range(face).ok_or("倒角面来源已变化")? {
            check_cancel(s.cancel)?;
            let src = &s.mesh.source_faces()[t];
            let ids = s.mesh.native_triangle(t).ok_or("倒角三角已变化")?;
            let part = &mut output[src.primitive];
            let before = src.corners.map(|i| s.parts[src.primitive].0[i]);
            let mut after = before;
            for i in 0..3 {
                let source = src.corners[i];
                let offset = face_offset(ids[i], face);
                let key = (src.primitive, source, point_key(offset));
                let id = if let Some(&id) = indices.get(&key) { id } else {
                    let next = before[i] + offset;
                    let origin = VertexSource::Offset { source, offset, flipped: false };
                    let index = if seen.insert((src.primitive, source)) {
                        part.positions[source] = next;
                        part.vertices[source] = origin;
                        source
                    } else {
                        part.positions.push(next);
                        part.vertices.push(origin);
                        part.positions.len() - 1
                    };
                    indices.insert(key, index);
                    index
                };
                after[i] = part.positions[id];
                part.indices[src.triangle * 3 + i] = u32::try_from(id).map_err(|_| "倒角顶点超出 GLB 索引范围")?;
            }
            check_triangle(before, after)?;
        }
    }
    for (e, right) in folds {
        let (a, b) = (e.a, e.b);
        let arc = |v: usize, k: u32| {
            let corner = &s.corners[v];
            let n = corner.plane(s.normals[e.left]).unwrap();
            let m = corner.plane(s.normals[right]).unwrap();
            let theta = n.angle_between(m);
            let direction = (n * (theta * f64::from(segments-k) / f64::from(segments)).sin()
                + m * (theta * f64::from(k) / f64::from(segments)).sin()).normalize();
            let height = corner.miter.dot(n * f64::from(segments-k) + m * f64::from(k)) / f64::from(segments);
            ((direction * height - corner.miter) * radius(v)).as_vec3()
        };
        let mut prev = [face_offset(a, e.left), face_offset(b, e.left)];
        for k in 1..=segments {
            check_cancel(s.cancel)?;
            let next = [a,b].map(|v| if k == segments { face_offset(v, right) } else { arc(v, k) });
            s.patch(output, e.left, [(b, prev[1]), (a, prev[0]), (a, next[0]), (b, next[1])])?;
            for (v, first, last) in [(a, next[0], prev[0]), (b, prev[1], next[1])] {
                if s.corners[v].boundary || junctions[v].folds < 3 { continue; }
                let d = s.corners[v].miter;
                let middle = ((d.normalize() - d) * radius(v)).as_vec3();
                s.patch(output, e.left, [(v, first), (v, last), (v, middle)])?;
            }
            prev = next;
        }
    }
    Ok(())
}
