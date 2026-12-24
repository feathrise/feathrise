//! 两个闭合网格的并、差、交。只分割候选相交三角，保留原图元和属性角，不把接缝当作开口。
mod output;
mod shell;
mod spatial;
#[cfg(test)]
mod tests;

use super::native::barycentric;
use bevy::math::{DVec3, Vec3};
use feathrise_editor_animation_model::data::VertexSource;
use feathrise_editor_mesh_model::{check_cancel, tools::BooleanOperation, topology::NativePrimitiveTopology};
use spatial::{Bounds, Index};
use std::{collections::HashMap, sync::atomic::AtomicBool};

struct Triangle {
    primitive: usize,
    corners: [usize; 3],
    points: [DVec3; 3],
    normal: DVec3,
    reverse: bool,
}

#[derive(PartialEq, Eq)]
enum Contact {
    Separate,
    Coplanar,
    Segment,
}

impl Triangle {
    fn bounds(&self) -> Bounds {
        let [a, b, c] = self.points;
        Bounds::point(a).with(b).with(c)
    }

    fn distance(&self, point: DVec3) -> f64 {
        (point - self.points[0]).dot(self.normal)
    }

    // 切线两侧在 GLB 精度内共用空间点。只把取属性的采样位置投回来源面，不能再移动焊好的几何点。
    fn weights(&self, point: DVec3, epsilon: f64) -> Result<[f64; 3], String> {
        let height = self.distance(point);
        // 焊点逐坐标比较，空间距离至多是公差立方体的对角线。
        let limit = 3. * epsilon * epsilon;
        if height * height > limit { return Err("布尔交点偏离来源面".into()); }
        let projected = point - self.normal * height;
        let weights = barycentric(projected, self.points);
        if weights.is_ok() { return weights; }
        for i in 0..3 {
            let a = self.points[i];
            let edge = self.points[(i + 1) % 3] - a;
            let t = ((projected - a).dot(edge) / edge.length_squared()).clamp(0., 1.);
            let nearest = a + edge * t;
            if nearest.distance_squared(point) <= limit { return barycentric(nearest, self.points); }
        }
        Err("布尔交点超出来源三角，不能安全插值属性".into())
    }

    // 非共面时仅对有交线的两个三角切分。投影区间先按有限三角裁剪，不能让远处的延长面切碎网格。
    fn interval(&self, opposite: &Self, axis: DVec3, epsilon: f64) -> (f64, f64) {
        let mut min = f64::INFINITY;
        let mut max = f64::NEG_INFINITY;
        for i in 0..3 {
            let a = self.points[i];
            let b = self.points[(i+1)%3];
            let da = opposite.distance(a);
            let db = opposite.distance(b);
            let p = if da.abs() <= epsilon { a }
                else if db.abs() > epsilon && da.is_sign_positive() != db.is_sign_positive() {
                    a.lerp(b, da/(da-db))
                } else { continue };
            let t = p.dot(axis);
            min = min.min(t);
            max = max.max(t);
        }
        (min, max)
    }

    fn contact(&self, other: &Self, epsilon: f64) -> Contact {
        if other.points.iter().all(|&p| self.distance(p).abs() <= epsilon) {
            // 扁平网格常有大量仅接触一条边的邻面，排除这些面可避免无意义的延长线分割。
            for (a,b) in [(self, other), (other, self)] {
                for i in 0..3 {
                    let start = a.points[i];
                    let edge = a.points[(i+1)%3] - start;
                    let inward = a.normal.cross(edge);
                    if b.points.iter().all(|&p| inward.dot(p - start) <= epsilon * edge.length()) {
                        return Contact::Separate;
                    }
                }
            }
            Contact::Coplanar
        } else if let Some(axis) = self.normal.cross(other.normal).try_normalize() {
            let (a, b) = self.interval(other, axis, epsilon);
            let (c, d) = other.interval(self, axis, epsilon);
            if b.min(d) - a.max(c) > epsilon { Contact::Segment } else { Contact::Separate }
        } else { Contact::Separate }
    }

    fn cut(&self, other: &Self, pieces: &mut Vec<Vec<DVec3>>, epsilon: f64, cancel: &AtomicBool)
        -> Result<(), String> {
        match self.contact(other, epsilon) {
            Contact::Separate => Ok(()),
            Contact::Segment => split(pieces, other.points[0], other.normal, epsilon, cancel),
            // 共面重合也要按边界分区，以免只按一个中心点判断整个三角的去留。
            Contact::Coplanar => {
                for i in 0..3 {
                    let a = other.points[i];
                    let b = other.points[(i+1)%3];
                    let normal = (b-a).cross(self.normal).normalize();
                    split(pieces, a, normal, epsilon, cancel)?;
                }
                Ok(())
            }
        }
    }
}

/// 裁剪后每片仍为凸多边形。恰好位于平面上的角由两侧复用，避免端点重复导致零长边。
fn split(pieces: &mut Vec<Vec<DVec3>>, origin: DVec3, normal: DVec3, epsilon: f64, cancel: &AtomicBool)
    -> Result<(), String> {
    let distance = |p: DVec3| (p - origin).dot(normal);
    for index in 0..pieces.len() {
        check_cancel(cancel)?;
        let poly = &pieces[index];
        if !poly.iter().any(|&p| distance(p) > epsilon) || !poly.iter().any(|&p| distance(p) < -epsilon) {
            continue;
        }
        let (mut front, mut back) = (Vec::new(), Vec::new());
        for i in 0..poly.len() {
            let a = poly[i];
            let b = poly[(i+1)%poly.len()];
            let da = distance(a);
            let db = distance(b);
            if da >= -epsilon { front.push(a); }
            if da <= epsilon { back.push(a); }
            if da.abs() > epsilon && db.abs() > epsilon && da.is_sign_positive() != db.is_sign_positive() {
                let p = a.lerp(b, da/(da-db));
                front.push(p);
                back.push(p);
            }
        }
        pieces[index] = front;
        pieces.push(back);
    }
    Ok(())
}

struct Solid<'a> {
    triangles: &'a [Triangle],
    tree: Index,
}

impl<'a> Solid<'a> {
    fn new(triangles: &'a [Triangle], epsilon: f64, cancel: &AtomicBool) -> Result<Self, String> {
        let tree = Index::new(triangles.len(), |i| triangles[i].bounds(), cancel)?;
        // 两个相交闭壳直接合并后拓扑仍然闭合，几何上却已自交；不能把内部交面当作合法外壳。
        for (i, a) in triangles.iter().enumerate() {
            for j in tree.query(a.bounds(), epsilon) {
                check_cancel(cancel)?;
                if j <= i { continue; }
                let b = &triangles[j];
                match a.contact(b, epsilon) {
                    Contact::Separate => {},
                    Contact::Segment if a.points.iter().filter(|p| b.points.contains(p)).count() == 2 => {},
                    _ => return Err("布尔操作数包含自交或重叠的面，请先清理网格".into()),
                }
            }
        }
        Ok(Self { triangles, tree })
    }

    fn keep(&self, point: DVec3, normal: DVec3, op: BooleanOperation, second: bool,
        epsilon: f64, cancel: &AtomicBool) -> Result<bool, String> {
        let mut inside = false;
        for i in self.tree.query(Bounds::ray(point), epsilon) {
            check_cancel(cancel)?;
            let t = &self.triangles[i];
            let height = t.distance(point);
            if height.abs() <= epsilon && t.weights(point, epsilon).is_ok() {
                // 同向覆盖时并集和交集只留 A；反向贴合时仅差集保留 A 的外表面。
                return Ok(!second && (normal.dot(t.normal) < 0.0) == (op == BooleanOperation::Difference));
            }
            if height * t.normal.x >= 0. { continue; }
            // 沿 +X 射线的奇偶规则。YZ 投影统一为逆时针，半开边确保经过共享边时只计一次。
            let mut ring = t.points.map(|p| p - point);
            if t.normal.x < 0. { ring.swap(1, 2); }
            if (0..3).all(|i| {
                let a = ring[i];
                let b = ring[(i+1)%3];
                let cross = a.y*b.z - a.z*b.y;
                cross > 0. || (cross == 0. && (a.y, a.z) < (b.y, b.z))
            }) {
                inside = !inside;
            }
        }
        Ok(inside == match op {
            BooleanOperation::Union => false,
            BooleanOperation::Intersection => true,
            BooleanOperation::Difference => second,
        })
    }
}

/// B 的图元已由合并事务变换到 A 的局部空间；输出图元顺序不变，空槽交由同一事务移除。
pub(in super::super) fn boolean_native(
    parts: &[(Vec<Vec3>, Vec<u32>)], first_count: usize, op: BooleanOperation, cancel: &AtomicBool,
) -> Result<Vec<NativePrimitiveTopology>, String> {
    check_cancel(cancel)?;
    if first_count == 0 || first_count >= parts.len() {
        return Err("布尔运算需要两个独立网格".into());
    }
    let mut triangles = Vec::new();
    let mut middle = 0;
    let mut scale = 0.0_f64;
    for range in [0..first_count, first_count..parts.len()] {
        shell::validate(parts[range.clone()].iter().map(|(p,i)| (p.as_slice(), i.as_slice())), cancel)?;
        for primitive in range {
            let (vertices, indices) = &parts[primitive];
            for tri in indices.chunks_exact(3) {
                check_cancel(cancel)?;
                let corners = [tri[0], tri[1], tri[2]].map(|i| i as usize);
                let points = corners.map(|i| vertices[i].as_dvec3());
                let [a,b,c] = points;
                let normal = (b-a).cross(c-a).normalize();
                scale = scale.max(a.distance(b)).max(b.distance(c)).max(c.distance(a));
                let reverse = primitive >= first_count && op == BooleanOperation::Difference;
                triangles.push(Triangle { primitive, corners, points, normal, reverse });
            }
        }
        if middle == 0 { middle = triangles.len(); }
    }
    // GLB 坐标只有单精度。旋转后的同一平面两三角有末位偏差，按双精度切两刀会留下写回时坍缩的薄片。
    let epsilon = scale * f64::from(f32::EPSILON);
    let (a, b) = triangles.split_at(middle);
    let mut result = output::Surface::new(epsilon);
    for (source, target, second) in [(a, b, false), (b, a, true)] {
        let solid = Solid::new(target, epsilon, cancel)?;
        for triangle in source {
            check_cancel(cancel)?;
            let mut pieces = vec![triangle.points.to_vec()];
            for i in solid.tree.query(triangle.bounds(), epsilon) {
                check_cancel(cancel)?;
                triangle.cut(&target[i], &mut pieces, epsilon, cancel)?;
            }
            for mut poly in pieces {
                check_cancel(cancel)?;
                let center = poly.iter().copied().sum::<DVec3>() / poly.len() as f64;
                if solid.keep(center, triangle.normal, op, second, epsilon, cancel)? {
                    if triangle.reverse { poly.reverse(); }
                    result.push(triangle, poly)?;
                }
            }
        }
    }
    result.finish(parts.len(), cancel)
}
