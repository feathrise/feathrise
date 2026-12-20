//! 拓扑操作共享的浮点工作网格及多边形三角化。

use feathrise_editor_mesh_model::selection::MeshSelection;
use bevy::math::{DVec2, DVec3};

pub(super) const EPSILON: f64 = 1e-8;

pub(super) struct MeshWork {
    pub points: Vec<DVec3>,
    pub faces: Vec<Vec<usize>>,
    pub edges: Vec<[usize; 2]>,

}

pub(super) fn edge(a: usize, b: usize) -> [usize; 2] {
    if a < b { [a, b] } else { [b, a] }
}

pub(super) fn chosen(selected: &MeshSelection, count: usize) -> Result<Vec<usize>, String> {
    let indices: Vec<_> = selected.iter().collect();
    if indices.last().is_some_and(|&index| index >= count) {
        return Err("元素选择已经超出当前拓扑，请重新选择".into());
    }
    Ok(indices)
}

pub(super) fn positive_amount(amount: f32, name: &str) -> Result<f64, String> {
    if !amount.is_finite() || amount < 0.0 {
        return Err(format!("{name}必须是有限的非负数"));
    }
    Ok(f64::from(amount))
}

impl MeshWork {

    pub fn push_point(&mut self, point: DVec3) -> Result<usize, String> {
        // 顶点沿用浮点坐标，写入前由公共图元校验检查结果。
        if !point.is_finite() {
            return Err("操作产生了无效坐标".into());
        }

        let index = self.points.len();
        self.points.push(point);
        Ok(index)
    }

}

pub(super) fn face_normal(face: &[usize], points: &[DVec3]) -> Result<DVec3, String> {
    let origin = points[face[0]];
    let normal = (0..face.len()).fold(DVec3::ZERO, |sum, i| {
        // 先移到面内局部原点，远离世界原点的小面也不承受大坐标叉积的抵消。
        sum + (points[face[i]] - origin).cross(points[face[(i + 1) % face.len()]] - origin)
    });
    normal
        .try_normalize()
        .ok_or_else(|| "面法线退化，不能执行拓扑操作".into())
}

/// 平面凸多边形的交线只跨越一次外轮廓，切割和细分都不需要先暴露内部对角线。
pub(super) fn planar_convex(face: &[usize], points: &[DVec3]) -> bool {
    let Ok(normal) = face_normal(face, points) else { return false; };
    let origin = points[face[0]];
    let extent = face.iter().map(|&i| points[i].distance(origin)).fold(0.0, f64::max);
    (0..face.len()).all(|i| {
        let [a, b, c] = [i, i + 1, i + 2].map(|j| points[face[j % face.len()]]);
        normal.dot(a - origin).abs() <= 1e-6 * extent && normal.dot((b - a).cross(c - b)) > 0.0
    })
}

pub(super) fn planar_normal(face: &[usize], points: &[DVec3]) -> Result<DVec3, String> {
    let normal = face_normal(face, points)?;
    let origin = points[face[0]];
    let extent = face
        .iter()
        .map(|&v| points[v].distance(origin))
        .fold(1.0_f64, f64::max);
    if face
        .iter()
        .any(|&v| normal.dot(points[v] - origin).abs() > extent * 1e-6)
    {
        return Err("此操作需要平面面片，请先细分非平面四边面".into());
    }
    Ok(normal)
}

/// 保留3/4边面的正式对角线；复杂平面面片用不跨越边界的耳切，不能用扇形制造凹面外三角。
pub(super) fn triangulate(face: &[usize], points: &[DVec3]) -> Result<Vec<[usize; 3]>, String> {
    if face.len() == 3 {
        return Ok(vec![[face[0], face[1], face[2]]]);
    }
    if face.len() == 4
        && (points[face[1]] - points[face[0]])
            .cross(points[face[2]] - points[face[0]])
            .length_squared()
            > EPSILON * EPSILON
        && (points[face[2]] - points[face[0]])
            .cross(points[face[3]] - points[face[0]])
            .length_squared()
            > EPSILON * EPSILON
    {
        return Ok(vec![
            [face[0], face[1], face[2]],
            [face[0], face[2], face[3]],
        ]);
    }
    let normal = planar_normal(face, points)?;
    let axis = normal.abs().max_element();
    let project = |v: usize| {
        let p = points[v];
        if normal.x.abs() == axis {
            DVec2::new(p.y, p.z)
        } else if normal.y.abs() == axis {
            DVec2::new(p.z, p.x)
        } else {
            DVec2::new(p.x, p.y)
        }
    };
    let sign = if normal.x.abs() == axis {
        normal.x.signum()
    } else if normal.y.abs() == axis {
        normal.y.signum()
    } else {
        normal.z.signum()
    };
    let cross = |a, b, c| (project(b) - project(a)).perp_dot(project(c) - project(a)) * sign;
    let mut remaining = face.to_vec();
    let mut triangles = Vec::with_capacity(face.len() - 2);
    while remaining.len() > 3 {
        let mut ear = None;
        for i in 0..remaining.len() {
            let a = remaining[(i + remaining.len() - 1) % remaining.len()];
            let b = remaining[i];
            let c = remaining[(i + 1) % remaining.len()];
            if cross(a, b, c) <= EPSILON {
                continue;
            }
            if remaining.iter().copied().any(|p| {
                p != a
                    && p != b
                    && p != c
                    && cross(a, b, p) >= -EPSILON
                    && cross(b, c, p) >= -EPSILON
                    && cross(c, a, p) >= -EPSILON
            }) {
                continue;
            }
            ear = Some((i, [a, b, c]));
            break;
        }
        let Some((index, triangle)) = ear else {
            return Err("面片无法形成非退化三角，请减小操作量".into());
        };
        triangles.push(triangle);
        remaining.remove(index);
    }
    if cross(remaining[0], remaining[1], remaining[2]) <= EPSILON {
        return Err("面片末端三角退化，请减小操作量".into());
    }
    triangles.push([remaining[0], remaining[1], remaining[2]]);
    Ok(triangles)
}
