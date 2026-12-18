//! 环切的场景适配与贯穿平面切割；结果保持来源的开口或闭壳约定。

use super::super::{selection::MeshSelection, types::MeshElementKind};
use super::mesh::{EPSILON, MeshWork, edge, planar_convex, triangulate};
use super::subdivide::append_quantized;
use bevy::math::DVec3;
use bevy::prelude::{Mat4, Vec3};
use feathrise_scene_content::ScenePlacementRecord;
use std::collections::BTreeMap;

#[cfg(test)]
pub(in super::super) fn loop_cut_record(
    before: &ScenePlacementRecord,
    kind: MeshElementKind,
    selected: &MeshSelection,
    factor: f32,
) -> Result<ScenePlacementRecord, String> {
    Ok(loop_cut_record_in(before, kind, selected, factor, None)?.0)
}

pub(in super::super) fn loop_cut_record_in(
    before: &ScenePlacementRecord, kind: MeshElementKind, selected: &MeshSelection,
    factor: f32, world: Option<Mat4>,
) -> Result<(ScenePlacementRecord, MeshSelection), String> {
    // 线性插值与实例仿射变换可交换；本地计算避免世界坐标再量化改变原切点。
    let work = MeshWork::from_local_record_in(before, world)?;
    match super::loop_cut::loop_cut_work(work, kind, selected, factor)? {
        // 环切只新增点，原点全部保留，量化后仍可按共享算法给出的切点号选取新边。
        Some((work, _, points)) => Ok((work.finish_local(before)?, points)),
        None => Ok((before.clone(), MeshSelection::default())),
    }
}

#[cfg(test)]
pub(in super::super) fn knife_record(
    before: &ScenePlacementRecord,
    plane_origin_world: Vec3,
    plane_normal_world: Vec3,
) -> Result<ScenePlacementRecord, String> {
    knife_record_in(before, plane_origin_world, plane_normal_world, None)
}

pub(in super::super) fn knife_record_in(
    before: &ScenePlacementRecord, plane_origin_world: Vec3, plane_normal_world: Vec3,
    world: Option<Mat4>,
) -> Result<ScenePlacementRecord, String> {
    if !plane_origin_world.is_finite() || !plane_normal_world.is_finite() {
        return Err("切割平面必须使用有限坐标".into());
    }
    let origin = plane_origin_world.as_dvec3();
    let normal = plane_normal_world
        .as_dvec3()
        .try_normalize()
        .ok_or("请拖出有效切割方向")?;
    let work = MeshWork::from_record_in(before, world)?;
    match knife_work(work, origin, normal)? {
        Some((work, _)) => work.finish_in(before, world),
        None => Ok(before.clone()),
    }
}

/// 场景和 GLB 共用切面算法；逐面保留原面身份，供原生角点恢复各自属性。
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
    // 原生浮点模型可能远小于场景的米制精度；误差随当前距离尺度而非绝对尺寸变化。
    let tolerance = if work.quantized { EPSILON } else {
        distances.iter().map(|distance| distance.abs()).fold(0.0_f64, f64::max) * f64::EPSILON * 16.0
    };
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
                        append_quantized(&mut result, child, &work)?;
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
