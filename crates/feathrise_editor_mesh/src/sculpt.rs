//! 雕刻只改变已有点的位置。投影、遮挡、选区和几何计算运行在公共手势的后台任务中。

use bevy::prelude::*;
use feathrise_editor_animation_model::gizmo::{MoveConstraint, constraint_point};
use feathrise_editor_mesh_model::{
    MeshElementKind, brush::{Displacement, SculptTip, Stroke}, check_cancel, geometry::WorldMesh, selection::MeshSelection,
};
use std::{collections::HashMap, sync::atomic::{AtomicBool, Ordering}};

/// 拖动的影响区域为两个采样点之间的胶囊，避免较慢的候选生成在笔迹中留下空隙。
fn falloff(offset: Vec2, span: Vec2, radius: f32) -> f32 {
    let t = (offset.dot(span) / span.length_squared().max(f32::MIN_POSITIVE)).clamp(0.0, 1.0);
    let weight = (1.0 - (offset - t * span).length() / radius).clamp(0.0, 1.0);
    weight * weight * (3.0 - 2.0 * weight)
}

/// 在世界空间用双精度比较有向面积，避免小比例模型在单精度叉积中下溢。
pub(super) fn preserves_orientation(before: [Vec3; 3], after: [Vec3; 3]) -> bool {
    let normal = |points: [Vec3; 3]| {
        let [a, b, c] = points.map(|point| point.as_dvec3());
        (b - a).cross(c - a)
    };
    normal(before).dot(normal(after)) > 0.0
}

/// 雕刻的下一笔段、滑移的导向边都依赖当前表面。对称和配方量化后再按实际三角检查，
/// 只约束这两种沿表面操作，不限制普通点边面变换穿过其他面。
pub(super) fn validate_displacement(before: &WorldMesh, after: &WorldMesh, cancel: &AtomicBool) -> Result<(), String> {
    if before.source_vertices() != after.source_vertices() || before.faces().len() != after.faces().len() {
        return Err("位移使面退化或接缝发生变化，请减小位移".into());
    }
    for face in 0..before.faces().len() {
        check_cancel(cancel)?;
        let triangles = before.face_triangles(face).ok_or("工作网格缺少实际三角")?;
        if after.face_triangles(face) != Some(triangles) {
            return Err("位移改变了工作面，请减小位移".into());
        }
        for triangle in triangles {
            if !preserves_orientation(triangle.map(|v| before.vertices[v]), triangle.map(|v| after.vertices[v])) {
                return Err("三角面翻转或退化，请减小位移".into());
            }
        }
    }
    Ok(())
}

pub(super) fn stroke(mesh: &WorldMesh, stroke: Stroke<'_>, cancel: &AtomicBool) -> Result<Displacement, String> {
    let Stroke { camera, start, cursor, tip, radius: pixels, strength, mask } = stroke;
    let size = camera.size * camera.inverse_scale;
    let mask = mask.map(|(kind, selected)| mesh.selected_vertices_checked(kind, selected, cancel)).transpose()?;
    if mask.as_ref().is_some_and(MeshSelection::is_empty) {
        return Err("请先选择元素或关闭仅选区".into());
    }
    // 抓取固定按下时的命中面，允许拖到模型轮廓以外。其他笔刷用最新表面作为方向和深度参考。
    let pick = |point| {
        let hit = mesh.surface_hit(camera, point, Mat4::IDENTITY, Some(cancel))?;
        Some((mesh.triangle_face(hit.triangle)?, hit.point(), *hit.ray.direction))
    };
    let grab = tip == SculptTip::Grab;
    let Some((face, hit, view)) = pick(if grab { start } else { cursor }).or_else(|| pick(start))
    else {
        check_cancel(cancel)?;
        return Ok((MeshSelection::default(), Vec::new()));
    };
    let points = &mesh.vertices;
    let ids = mesh.faces()[face].indices();
    let first = points[ids[0] as usize];
    let mut normal = ids[1..]
        .windows(2)
        .map(|pair| (points[pair[0] as usize] - first).cross(points[pair[1] as usize] - first))
        .sum::<Vec3>()
        .try_normalize()
        .ok_or("命中面已退化")?;
    if normal.dot(view) > 0.0 {
        normal = -normal;
    }
    let project = |p| constraint_point(camera, p, hit, MoveConstraint::View).ok_or("雕刻视图无效");
    let drag = project(cursor)? - project(start)?;
    let [a, b, _, _] = camera
        .screen_square(hit, pixels)
        .ok_or("无法计算当前笔径")?;
    let radius = a.distance(b) * 0.5;
    let span = if grab {
        Vec2::ZERO
    } else {
        (cursor - start) * size
    };
    let mut power = f32::from(strength) * 0.01;
    if !grab && span != Vec2::ZERO {
        // 按笔尖实际走过的距离累计，停留在同一像素不会继续加深。
        power *= (span.length() / pixels).min(1.0);
    }
    // 与框选、纹理笔刷共用屏幕空间索引。邻接表只为笔触范围内的顶点分配。
    let extent = Vec2::splat(pixels) / size;
    let end = if grab { start } else { cursor };
    let (min, max) = (start.min(end) - extent, start.max(end) + extent);
    let mut region = HashMap::new();
    mesh.visit_while(MeshElementKind::Vertex, camera, min, max, |i| {
        if cancel.load(Ordering::Relaxed) { return false; }
        let Some(screen) = camera.project(points[i]) else { return true; };
        let weight = falloff((screen - start) * size, span, pixels);
        if weight > 0.0 {
            region.insert(i, (weight, Vec::new()));
        }
        true
    });
    check_cancel(cancel)?;
    mesh.visit_while(MeshElementKind::Edge, camera, min, max, |i| {
        if cancel.load(Ordering::Relaxed) { return false; }
        let [a, b] = mesh.edges()[i];
        if let Some((_, neighbors)) = region.get_mut(&a) {
            neighbors.push(b);
        }
        if let Some((_, neighbors)) = region.get_mut(&b) {
            neighbors.push(a);
        }
        true
    });
    check_cancel(cancel)?;
    // 由射线命中面在笔径内沿真实边扩展，既不穿过背面，也不跨空隙误画同屏的其他部件。
    let mut stack = ids.iter().map(|&i| i as usize).collect::<Vec<_>>();
    let mut affected = MeshSelection::default();
    let mut delta = vec![Vec3::ZERO; points.len()];
    while let Some(i) = stack.pop() {
        check_cancel(cancel)?;
        let Some((weight, neighbors)) = region.remove(&i) else {
            continue;
        };
        if !mesh.visible_checked(camera, points[i], Some(cancel)) {
            continue;
        }
        stack.extend_from_slice(&neighbors);
        if mask.as_ref().is_some_and(|active| !active.contains(i)) {
            continue;
        }
        let offset = match tip {
            SculptTip::Raise => normal * (radius * 0.2),
            SculptTip::Lower => -normal * (radius * 0.2),
            SculptTip::Smooth => {
                neighbors
                    .iter()
                    .map(|&j| points[j] - points[i])
                    .sum::<Vec3>()
                    / neighbors.len() as f32
            }
            SculptTip::Flatten => normal * (hit - points[i]).dot(normal),
            SculptTip::Grab => drag,
        };
        delta[i] = offset * (power * weight);
        if !delta[i].is_finite() {
            return Err("雕刻产生了无效坐标".into());
        }
        affected.insert(i);
    }
    check_cancel(cancel)?;
    Ok((affected, delta))
}

#[cfg(test)]
mod tests {
    use feathrise_editor_mesh_model::geometry::native_world_mesh;
    use super::*;

    #[test]
    fn swept_falloff_covers_the_full_stroke() {
        let span = Vec2::X * 300.0;
        assert_eq!(falloff(span * 0.5, span, 10.0), 1.0);
        assert_eq!(falloff(span * 0.5 + Vec2::Y * 5.0, span, 10.0), 0.5);
        assert_eq!(falloff(span + Vec2::Y * 10.0, span, 10.0), 0.0);
    }

    #[test]
    fn sculpt_checks_the_second_triangle_of_a_quad() {
        let quad = |last| native_world_mesh(&[(vec![Vec3::ZERO, Vec3::X, Vec3::X + Vec3::Y, last],
            vec![0,1,2,0,2,3])], Mat4::IDENTITY).unwrap().join_native_faces(&[(0, 1, [0,1,2,3])], &Default::default()).unwrap();
        let original = quad(Vec3::Y);
        assert!(validate_displacement(&original, &quad(Vec3::Y + Vec3::Z * 0.1), &Default::default()).is_ok());
        assert!(validate_displacement(&original, &quad(Vec3::X * 0.5), &Default::default()).is_err());
    }

    #[test]
    fn native_stroke_cannot_silently_drop_or_turn_faces_inside_out() {
        let mesh = |tip| {
            native_world_mesh(
                &[(vec![Vec3::ZERO, Vec3::X, tip], vec![0, 1, 2])],
                Mat4::IDENTITY,
            )
            .unwrap()
        };
        let original = mesh(Vec3::Y);
        assert!(validate_displacement(&original, &mesh(Vec3::Y + Vec3::Z * 0.1), &Default::default()).is_ok());
        assert!(validate_displacement(&original, &mesh(-Vec3::Y), &Default::default()).is_err());
        assert!(validate_displacement(&original, &mesh(Vec3::X), &Default::default()).is_err());
    }
}

#[cfg(test)]
mod gesture_tests {
    use feathrise_editor_mesh_model::{tools::{SculptAction, SculptBrush}, brush::SculptTip};

    #[test]
    fn modifiers_are_frozen_for_the_whole_stroke() {
        let mut brush = SculptBrush::default();
        brush.adjust(SculptAction::Toggle);
        assert_eq!(brush.freeze(true, false).active, Some(SculptTip::Lower));
        assert_eq!(brush.freeze(true, true).active, Some(SculptTip::Smooth));
        assert_eq!(brush.active, Some(SculptTip::Raise));
    }
}
