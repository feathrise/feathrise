//! UV0 诊断按原始三角面角读取，不从焊接后的三维位置推断 UV 接缝。
//! 结果保留工作面号，可直接交给已有选区、三维高亮和自动展开。
use super::{
    AtomicBool, Ordering, WorldMesh, check_cancel,
    spatial::{Bounds, ScreenIndex},
};
use crate::authoring::mesh_edit::selection::MeshSelection;
use bevy::{math::DVec2, prelude::*};

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(in crate::authoring::mesh_edit) struct Report {
    pub overlap: MeshSelection,
    pub stretch: MeshSelection,
    pub collapsed: MeshSelection,
    pub missing: MeshSelection,
    pub peak: f64,
}

type Triangle = [DVec2; 3];

impl Report {
    /// 逐三角计算，直接记入所属编辑面。选面和统计共用结果，不再遍历四组选区重映射。
    pub fn analyze(
        mesh: &WorldMesh,
        primitives: &[(Vec<Vec3>, Vec<u32>)],
        uv: &[Option<Vec<Vec2>>],
        cancel: &AtomicBool,
    ) -> Result<Self, String> {
        let mut result = Self::default();
        let mut covered = Vec::new();
        for (i, source) in mesh.source_faces().iter().enumerate() {
            check_cancel(cancel)?;
            let face = mesh.triangle_face(i).ok_or("缺少编辑面")?;
            let Some(map) = &uv[source.primitive] else {
                result.missing.insert(face);
                continue;
            };
            let triangle = source.corners.map(|i| map[i].as_dvec2());
            let positions = source.corners.map(|i| primitives[source.primitive].0[i]);
            let Some(ratio) = stretch(positions, triangle) else {
                result.collapsed.insert(face);
                continue;
            };
            result.peak = result.peak.max(ratio);
            // 两倍只用于提示。均匀缩放、旋转和左右翻转都不改变这个指标。
            if ratio >= 2. {
                result.stretch.insert(face);
            }
            covered.push((face, triangle));
        }
        result.overlap = overlaps(&covered, cancel)?;
        Ok(result)
    }
}

/// 跨过接缝或材质也检查 UV 本身的几何重叠。面积为零的图形已在入树之前排除。
fn overlaps(faces: &[(usize, Triangle)], cancel: &AtomicBool) -> Result<MeshSelection, String> {
    let bounds = |i: usize| {
        let [a, b, c] = faces[i].1.map(|p| p.as_vec2().extend(0.));
        Bounds::point(a).include(b).include(c)
    };
    let index = ScreenIndex::new(faces.len(), cancel, bounds)?;
    let mut found = MeshSelection::default();
    for (i, &(face, triangle)) in faces.iter().enumerate() {
        check_cancel(cancel)?;
        if found.contains(face) {
            continue;
        }
        // 长条三角可能命中大量包围盒。取消时提前结束本次搜索，核对标记后才可记入报告。
        let test = |j: usize| cancel.load(Ordering::Relaxed) || i != j && positive_intersection(triangle, faces[j].1);
        let other = match &index {
            Some(index) => index.first_xy(bounds(i), test),
            None => (0..faces.len()).find(|&j| test(j)),
        };
        check_cancel(cancel)?;
        if let Some(other) = other {
            found.insert(face);
            found.insert(faces[other].0);
        }
    }
    Ok(found)
}

/// 凸三角形的分离轴判定。任一边的开内侧没有对方的顶点，就至多共边或共点。
/// 直接在原 UV 上做双精度比较，缩放预览小窗和光栅化的像素误差都不能改变报告。
fn positive_intersection(a: Triangle, b: Triangle) -> bool {
    let enters = |[p, q, r]: Triangle, other: Triangle| {
        let ccw = (q - p).perp_dot(r - p) > 0.;
        [(p, q), (q, r), (r, p)].iter().all(|&(from, to)| {
            other.iter().any(|&point| {
                let side = (to - from).perp_dot(point - from);
                if ccw { side > 0. } else { side < 0. }
            })
        })
    };
    enters(a, b) && enters(b, a)
}

/// 局部三维三角到 UV 三角的线性映射。设奇异值之比为 k ≥ 1，先由面积和两条边
/// 计算 k + 1/k，再取较大根。无须求逆超薄三角，也不会把均匀的纹素密度变化当成形变。
fn stretch([p, q, r]: [Vec3; 3], [a, b, c]: Triangle) -> Option<f64> {
    let u = q.as_dvec3() - p.as_dvec3();
    let v = r.as_dvec3() - p.as_dvec3();
    let (s, t) = (b - a, c - a);
    let area = u.cross(v).length() * s.perp_dot(t).abs();
    if area == 0. {
        return None;
    }
    let norm = (u * t.x - v * s.x).length_squared() + (u * t.y - v * s.y).length_squared();
    let half = (0.5 * norm / area).max(1.);
    Some(half + (half - 1.).sqrt() * (half + 1.).sqrt())
}
