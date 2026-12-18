//! 雕刻只改变已有点的位置。投影、遮挡、选区和几何计算运行在公共手势的后台任务中。

use super::{
    geometry::{WorldMesh, constraint_point, displaced_record_in},
    operation_preview::{NativePositionTransform, native_draft},
    selection::MeshSelection,
    types::*,
};
use bevy::prelude::*;
use std::collections::HashMap;

impl SculptTip {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Raise => "抬高",
            Self::Lower => "压低",
            Self::Smooth => "平滑",
            Self::Flatten => "压平",
            Self::Grab => "抓取",
        }
    }
}

impl SculptBrush {
    pub(super) fn adjust(&mut self, action: SculptAction) -> String {
        match action {
            SculptAction::Toggle => self.active = self.active.is_none().then_some(SculptTip::Raise),
            SculptAction::Exit => self.active = None,
            SculptAction::Tip(tip) => self.active = Some(tip),
            SculptAction::Mask => self.mask = !self.mask,
            SculptAction::Radius(increase) => {
                let radius = self.radius * if increase { 1.25 } else { 0.8 };
                if radius.is_finite() {
                    self.radius = radius.max(1.0);
                }
            }
            SculptAction::Strength(increase) => {
                self.strength = self
                    .strength
                    .saturating_add_signed(if increase { 5 } else { -5 })
                    .clamp(5, 100);
            }
        }
        let Some(tip) = self.active else {
            return "已退出雕刻".into();
        };
        let scope = if self.mask {
            "仅选区"
        } else {
            "可见表面"
        };
        format!(
            "{} · {scope} · 半径 {:.0} px · 力度 {}% · 拖动雕刻，Ctrl 反向，Shift 平滑",
            tip.label(),
            self.radius,
            self.strength
        )
    }

    pub(super) fn freeze(mut self, reverse: bool, smooth: bool) -> Self {
        self.active = match self.active {
            _ if smooth => Some(SculptTip::Smooth),
            Some(SculptTip::Raise) if reverse => Some(SculptTip::Lower),
            Some(SculptTip::Lower) if reverse => Some(SculptTip::Raise),
            tip => tip,
        };
        self
    }
}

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

/// 贴缝、几何点编号或三角朝向变化会让滑移或下一笔段沿错误的表面传播。原生格式允许退化三角，
/// 因此还需在候选入队显示前检查工作网格，场景配方则由 SDK 的完整几何校验负责。
pub(super) fn validate_native(before: &WorldMesh, after: &WorldMesh) -> Result<(), String> {
    if before.source_vertices() != after.source_vertices()
        || before.faces().len() != after.faces().len()
    {
        return Err("位移使面退化或接缝发生变化，请减小位移".into());
    }
    // 一张编辑面的首三个边界点可能共线。逐个核对原渲染三角，以免漏掉对角线另一侧的翻转。
    let triangles = before.source_faces().ok_or("原生网格缺少实际三角")?;
    if after.source_faces().is_none_or(|t| t.len() != triangles.len()) {
        return Err("位移改变了工作面，请减小位移".into());
    }
    for i in 0..triangles.len() {
        let triangle = before.native_triangle(i).ok_or("原生网格缺少实际三角")?;
        if after.native_triangle(i) != Some(triangle) || before.triangle_face(i) != after.triangle_face(i) {
            return Err("位移改变了工作面，请减小位移".into());
        }
        if !preserves_orientation(triangle.map(|v| before.vertices[v]), triangle.map(|v| after.vertices[v])) {
            return Err("三角面翻转或退化，请减小位移".into());
        }
    }
    Ok(())
}

fn stroke(
    movement: &ElementMove,
    mesh: &WorldMesh,
    kind: MeshElementKind,
    brush: SculptBrush,
    cursor: Vec2,
) -> Result<(MeshSelection, Vec<Vec3>), String> {
    let tip = brush.active.ok_or("没有选择雕刻工具")?;
    let start = movement.start_cursor.ok_or("缺少笔触起点")?;
    let camera = movement.camera;
    let size = camera.size * camera.inverse_scale;
    let mask = brush
        .mask
        .then(|| mesh.selected_vertices(kind, &movement.selected_elements));
    if mask.as_ref().is_some_and(MeshSelection::is_empty) {
        return Err("请先选择元素或关闭仅选区".into());
    }
    // 抓取固定按下时的命中面，允许拖到模型轮廓以外。其他笔刷用最新表面作为方向和深度参考。
    let pick = |point| {
        let ray = camera.ray(point)?;
        let (face, depth) = mesh.nearest_face(ray)?;
        Some((face, ray.get_point(depth), *ray.direction))
    };
    let grab = tip == SculptTip::Grab;
    let Some((face, hit, view)) = pick(if grab { start } else { cursor }).or_else(|| pick(start))
    else {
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
        .screen_square(hit, brush.radius)
        .ok_or("无法计算当前笔径")?;
    let radius = a.distance(b) * 0.5;
    let span = if grab {
        Vec2::ZERO
    } else {
        (cursor - start) * size
    };
    let mut power = f32::from(brush.strength) * 0.01;
    if !grab && span != Vec2::ZERO {
        // 按笔尖实际走过的距离累计，停留在同一像素不会继续加深。
        power *= (span.length() / brush.radius).min(1.0);
    }
    // 与框选、纹理笔刷共用屏幕空间索引。邻接表只为笔触范围内的顶点分配。
    let extent = Vec2::splat(brush.radius) / size;
    let end = if grab { start } else { cursor };
    let (min, max) = (start.min(end) - extent, start.max(end) + extent);
    let mut region = HashMap::new();
    mesh.visit_candidates(MeshElementKind::Vertex, camera, min, max, |i| {
        let Some(screen) = camera.project(points[i]) else {
            return;
        };
        let weight = falloff((screen - start) * size, span, brush.radius);
        if weight > 0.0 {
            region.insert(i, (weight, Vec::new()));
        }
    });
    mesh.visit_candidates(MeshElementKind::Edge, camera, min, max, |i| {
        let [a, b] = mesh.edges()[i];
        if let Some((_, neighbors)) = region.get_mut(&a) {
            neighbors.push(b);
        }
        if let Some((_, neighbors)) = region.get_mut(&b) {
            neighbors.push(a);
        }
    });
    // 由射线命中面在笔径内沿真实边扩展，既不穿过背面，也不跨空隙误画同屏的其他部件。
    let mut stack = ids.iter().map(|&i| i as usize).collect::<Vec<_>>();
    let mut affected = MeshSelection::default();
    let mut delta = vec![Vec3::ZERO; points.len()];
    while let Some(i) = stack.pop() {
        let Some((weight, neighbors)) = region.remove(&i) else {
            continue;
        };
        if !mesh.visible(camera, points[i]) {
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
    Ok((affected, delta))
}

pub(super) fn preview(
    movement: &ElementMove,
    mesh: &WorldMesh,
    kind: MeshElementKind,
    brush: SculptBrush,
    cursor: Vec2,
) -> Result<MeshDraft, String> {
    let (affected, delta) = stroke(movement, mesh, kind, brush, cursor)?;
    if affected.is_empty() {
        // 离开轮廓时保留这一笔已经画出的部分，不能把此前的有效采样误当作空操作丢弃。
        return if movement.valid {
            Ok(movement.preview.clone())
        } else {
            Err("笔刷内没有可见顶点，请加大半径、检查选区或先细分".into())
        };
    }
    displaced_draft(movement, mesh, &affected, &delta)
}

/// 雕刻和边环滑移都只提交世界空间位移。冻结稿由手势决定，连续笔触累积，滑移从按下时重算。
pub(super) fn displaced_draft(
    movement: &ElementMove,
    mesh: &WorldMesh,
    affected: &MeshSelection,
    delta: &[Vec3],
) -> Result<MeshDraft, String> {
    if affected.is_empty() {
        return Ok(movement.preview.clone());
    }
    if delta.len() != mesh.vertices.len() || !affected.fits(delta.len()) {
        return Err("位移与当前网格的顶点不匹配".into());
    }
    match &movement.preview {
        MeshDraft::Scene(before) => {
            let draft = displaced_record_in(before, affected, movement.author_world, |i| {
                delta[i].as_dvec3()
            })?;
            super::symmetry::sync_scene(movement, before, draft, affected).map(MeshDraft::Scene)
        }
        MeshDraft::Native { source, change } => {
            let inverse = source.world.inverse();
            if !inverse.is_finite() {
                return Err("网格节点变换不可逆".into());
            }
            let mapping = mesh.source_vertices().ok_or("网格缺少原生点映射")?;
            let mut base = 0;
            let mut output = Vec::new();
            let mut transforms = Vec::new();
            for (part, (original, _)) in source.primitives.iter().enumerate() {
                let mut points = match change {
                    Some(super::types::NativeChange::Positions(edits)) => edits[part].positions.to_vec(),
                    _ => original.clone(),
                };
                let mut ids = Vec::new();
                for (i, point) in points.iter_mut().enumerate() {
                    let vertex = mapping[base + i];
                    if affected.contains(vertex) {
                        *point += inverse.transform_vector3(delta[vertex]);
                        if !point.is_finite() {
                            return Err("网格位移超出坐标范围".into());
                        }
                        ids.push(i as u32);
                    }
                }
                base += points.len();
                output.push(points);
                // 局部平移不改变形态差分与切线空间。UV 接缝两边共享位移，仍保留各自属性角。
                transforms.push(NativePositionTransform {
                    local_linear: Mat3::IDENTITY,
                    affected: ids,
                    mirrored: Vec::new(),
                    weighted: Vec::new(),
                });
            }
            native_draft(source, output, transforms, movement.symmetry_x)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::geometry::native_world_mesh;
    use super::*;

    #[test]
    fn modifiers_and_swept_falloff_are_frozen_for_the_whole_stroke() {
        let mut brush = SculptBrush::default();
        brush.adjust(SculptAction::Toggle);
        assert_eq!(brush.freeze(true, false).active, Some(SculptTip::Lower));
        assert_eq!(brush.freeze(true, true).active, Some(SculptTip::Smooth));
        assert_eq!(brush.active, Some(SculptTip::Raise));
        let span = Vec2::X * 300.0;
        assert_eq!(falloff(span * 0.5, span, 10.0), 1.0);
        assert_eq!(falloff(span * 0.5 + Vec2::Y * 5.0, span, 10.0), 0.5);
        assert_eq!(falloff(span + Vec2::Y * 10.0, span, 10.0), 0.0);
    }

    #[test]
    fn sculpt_checks_the_second_triangle_of_a_quad() {
        let quad = |last| native_world_mesh(&[(vec![Vec3::ZERO, Vec3::X, Vec3::X + Vec3::Y, last],
            vec![0,1,2,0,2,3])], Mat4::IDENTITY).unwrap().join_native_faces(&[(0, 1, [0,1,2,3])]).unwrap();
        let original = quad(Vec3::Y);
        assert!(validate_native(&original, &quad(Vec3::Y + Vec3::Z * 0.1)).is_ok());
        assert!(validate_native(&original, &quad(Vec3::X * 0.5)).is_err());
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
        assert!(validate_native(&original, &mesh(Vec3::Y + Vec3::Z * 0.1)).is_ok());
        assert!(validate_native(&original, &mesh(-Vec3::Y)).is_err());
        assert!(validate_native(&original, &mesh(Vec3::X)).is_err());
    }
}
