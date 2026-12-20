//! 贯穿平面切割。逐面保留来源身份，供写回时恢复各面角属性。

use super::mesh::{MeshWork, edge, planar_convex, triangulate};
use super::subdivide::append_face;
use bevy::math::DVec3;
use std::collections::BTreeMap;


pub(super) fn knife_work(
    mut work: MeshWork, origin: DVec3, normal: DVec3,
) -> Result<Option<(MeshWork, Vec<usize>)>, String> {
    let distances = work
        .points
        .iter()
        .map(|point| normal.dot(*point - origin))
        .collect::<Vec<_>>();
    if distances.iter().any(|distance| !distance.is_finite()) {
        return Err("切割平面产生了无效距离".into());
    }
    let tolerance = distances.iter().map(|distance| distance.abs()).fold(0.0_f64, f64::max) * f64::EPSILON * 16.0;
    if !distances.iter().any(|distance| *distance > tolerance)
        || !distances.iter().any(|distance| *distance < -tolerance)
    {
        return Ok(None);
    }
    let old_faces = std::mem::take(&mut work.faces);
    let mut intersections = BTreeMap::new();
    let mut result = Vec::new();
    let mut parent_faces = Vec::new();
    let mut changed = false;
    for (parent, face) in old_faces.into_iter().enumerate() {
        let start = result.len();
        if !face.iter().any(|&v| distances[v] > tolerance)
            || !face.iter().any(|&v| distances[v] < -tolerance)
        {
            result.push(face);
        } else {
            changed = true;
            // 切割凹面或非平面四边面时先沿正式表面拆三角；不会跨面补一条错误直线或删除半边。
            let rings = if face.len() == 3 || planar_convex(&face, &work.points) {
                vec![face]
            } else {
                triangulate(&face, &work.points)?.into_iter().map(Vec::from).collect()
            };
            for ring in rings {
                if ring.iter().all(|&vertex| distances[vertex].abs() <= tolerance) {
                    result.push(ring);
                    continue; // 切平面上的原三角只保留一次。
                }
                let mut sides = [Vec::new(), Vec::new()];
                for side in 0..2 {
                    let sign = if side == 0 { 1.0 } else { -1.0 };
                    for i in 0..ring.len() {
                        let a = ring[i];
                        let b = ring[(i + 1) % ring.len()];
                        let da = distances[a] * sign;
                        let db = distances[b] * sign;
                        if da >= -tolerance {
                            sides[side].push(a);
                        }
                        if (da > tolerance && db < -tolerance) || (da < -tolerance && db > tolerance) {
                            let key = edge(a, b);
                            let vertex = if let Some(&vertex) = intersections.get(&key) {
                                vertex
                            } else {
                                let ratio = distances[a] / (distances[a] - distances[b]);
                                let vertex = work.push_point(work.points[a].lerp(work.points[b], ratio))?;
                                intersections.insert(key, vertex);
                                vertex
                            };
                            sides[side].push(vertex);
                        }
                    }
                    sides[side].dedup();
                    if sides[side].len() >= 3 {
                        let child = std::mem::take(&mut sides[side]);
                        append_face(&mut result, child, &work)?;
                    }
                }
            }
        }
        parent_faces.extend(std::iter::repeat_n(parent, result.len() - start));
    }
    if !changed {
        return Ok(None);
    }
    work.faces = result;
    Ok(Some((work, parent_faces)))
}
