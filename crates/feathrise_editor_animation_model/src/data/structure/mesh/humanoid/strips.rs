//! 参数环带自带连续 UV。腋下、裆部和 UV 接缝沿用同一空间点的法线。
use super::Vec3;
use bevy::prelude::Vec2;
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Strips {
    points: Vec<Vec3>,
    vertices: Vec<(usize, Vec2)>,
    indices: Vec<u32>,
}

pub(super) struct Body {
    pub positions: Vec<f32>,
    pub normals: Vec<f32>,
    pub uvs: Vec<f32>,
    pub indices: Vec<u32>,
    pub min: Vec3,
    pub max: Vec3,
}

impl Strips {
    pub fn point(&mut self, p: Vec3) -> usize {
        self.points.push(p);
        self.points.len() - 1
    }

    /// 躯干半圈由下至上，腿环由上至下，臂环由内至外。每个环带单独展开。
    pub fn strip(
        &mut self,
        rows: &[Vec<usize>],
        tip: Vec3,
        v: [f32; 2],
        reverse: bool,
        opening: impl Fn(usize, usize) -> bool,
    ) {
        let start = self.indices.len();
        let end = self.point(tip);
        let width = rows[0].len() - 1;
        let mut grid = HashMap::new();
        let mut vertex = |row: usize, col: usize| {
            *grid.entry((row, col)).or_insert_with(|| {
                let i = self.vertices.len() as u32;
                let u = (col as f32 + if row == rows.len() { 0.5 } else { 0.0 }) / width as f32;
                let y = v[0] + (v[1] - v[0]) * row as f32 / rows.len() as f32;
                let id = if row == rows.len() {
                    end
                } else {
                    rows[row][col]
                };
                self.vertices.push((id, Vec2::new(0.01 + 0.48 * u, y)));
                i
            })
        };
        for row in 0..rows.len() {
            for col in 0..width {
                if opening(row, col) {
                    continue;
                }
                let a = vertex(row, col);
                let b = vertex(row, col + 1);
                let c = vertex(row + 1, col);
                if row + 1 == rows.len() {
                    self.indices.extend([a, b, c]);
                } else {
                    let d = vertex(row + 1, col + 1);
                    self.indices.extend([a, b, d, a, d, c]);
                }
            }
        }
        if reverse {
            // 每一带独立设置绕序，不能改动前面已经生成的面。
            for face in self.indices[start..].chunks_exact_mut(3) {
                face.swap(1, 2);
            }
        }
    }

    pub fn finish(self) -> Result<Body, String> {
        let mut sums = HashMap::new();
        for f in self.indices.chunks_exact(3) {
            let face = [f[0], f[1], f[2]].map(|vertex| {
                let i = self.vertices[vertex as usize].0;
                (i, self.points[i].as_dvec3())
            });
            super::super::accumulate_normals(face, &mut sums)
                .ok_or("人体比例使网格出现退化面，请调整尺寸")?;
        }
        let mut body = Body {
            positions: Vec::new(),
            normals: Vec::new(),
            uvs: Vec::new(),
            indices: self.indices,
            min: Vec3::splat(f32::INFINITY),
            max: Vec3::splat(f32::NEG_INFINITY),
        };
        // 只构造 +X 半身。镜像反转绕序、横向 UV，左右不共用纹理区域。
        for sign in [1., -1.] {
            for &(i, uv) in &self.vertices {
                let mut p = self.points[i];
                let mut n = sums[&i].as_vec3();
                if p.x == 0. {
                    n.x = 0.;
                }
                p.x *= sign;
                n.x *= sign;
                body.min = body.min.min(p);
                body.max = body.max.max(p);
                body.positions.extend(p.to_array());
                body.normals
                    .extend(n.try_normalize().ok_or("人体比例使法线无效")?.to_array());
                body.uvs
                    .extend([if sign > 0. { uv.x } else { 1. - uv.x }, uv.y]);
            }
        }
        let base = self.vertices.len() as u32;
        for i in (0..body.indices.len()).step_by(3) {
            let [a, b, c] = [0, 2, 1].map(|j| body.indices[i + j] + base);
            body.indices.extend([a, b, c]);
        }
        Ok(body)
    }
}
