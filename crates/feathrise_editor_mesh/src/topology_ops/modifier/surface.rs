//! 以工作网格的几何点计算相交偏移面，使 UV、材质和硬法线接缝的两侧仍然相接。
use super::{Morph, Part, Parts, WorldMesh, append_copy, check_cancel, native};
use super::super::mesh::{MeshWork, edge, face_normal};
use bevy::math::{DVec3, Vec3};
use feathrise_editor_animation_model::data::PrimitiveVertexSource;
use std::{collections::BTreeMap, sync::atomic::AtomicBool};

pub(super) struct Edge {
    pub a: usize,
    pub b: usize,
    pub left: usize,
    pub right: Option<usize>,
}

#[derive(Default)]
pub(super) struct Corner {
    normals: Vec<DVec3>,
    sources: Vec<PrimitiveVertexSource>,
    pub miter: DVec3,
    pub boundary: bool,
}

impl Corner {
    /// 共面的三角使用完全相同的偏移向量，避免三角对角线处出现零宽裂缝。
    pub fn plane(&self, normal: DVec3) -> Option<DVec3> {
        self.normals.iter().copied().find(|n| n.dot(normal) >= 1. - 1e-12)
    }

    fn resolve(&mut self) -> Result<(), String> {
        // n · m = 1 将每个面沿法线偏移一单位。两面取最短交线位移，三面取交点。
        // 多面角点不一定有公共交点，用平均法向的投影补偿厚度，避免锐角处过薄。
        self.miter = match self.normals.as_slice() {
            [] => DVec3::ZERO,
            [a] => *a,
            [a, b] => (*a + *b) / (1. + a.dot(*b)),
            [a, b, c] if a.dot(b.cross(*c)).abs() > 1e-8 =>
                (a.cross(*b) + b.cross(*c) + c.cross(*a)) / a.dot(b.cross(*c)),
            normals => {
                let sum: DVec3 = normals.iter().copied().sum();
                sum * (normals.len() as f64 / sum.length_squared())
            }
        };
        if !self.miter.is_finite() || self.normals.iter().any(|n| n.dot(self.miter) <= 0.) {
            return Err("相邻面方向冲突，无法确定偏移方向，请先检查网格和法线".into());
        }
        Ok(())
    }
}

pub(super) struct Surface<'a> {
    pub parts: &'a Parts,
    morph: Morph<'a>,
    pub mesh: &'a WorldMesh,
    pub work: MeshWork,
    pub normals: Vec<DVec3>,
    pub corners: Vec<Corner>,
    pub edges: Vec<Edge>,
    pub cancel: &'a AtomicBool,
}

impl<'a> Surface<'a> {
    pub fn new(parts: &'a Parts, mesh: &'a WorldMesh, morph: Morph<'a>, cancel: &'a AtomicBool)
        -> Result<Self, String> {
        let work = native::source_work(parts, mesh, morph, cancel)?;
        let mut normals = Vec::with_capacity(work.faces.len());
        let mut edges = BTreeMap::new();
        let mut corners = (0..work.points.len()).map(|_| Corner::default()).collect::<Vec<_>>();
        for (id, face) in work.faces.iter().enumerate() {
            check_cancel(cancel)?;
            let normal = face_normal(face, &work.points)?;
            normals.push(normal);
            for (i, &a) in face.iter().enumerate() {
                let b = face[(i + 1) % face.len()];
                let corner = &mut corners[a];
                if corner.plane(normal).is_none() { corner.normals.push(normal); }
                use std::collections::btree_map::Entry;
                match edges.entry(edge(a, b)) {
                    Entry::Vacant(slot) => { slot.insert(Edge { a, b, left: id, right: None }); }
                    Entry::Occupied(mut slot) => {
                        let shared = slot.get_mut();
                        if shared.a != b || shared.b != a || shared.right.replace(id).is_some() {
                            return Err("修改器要求共边两面绕序一致，请先修复非流形边或翻面".into());
                        }
                    }
                }
            }
        }
        let edges: Vec<_> = edges.into_values().collect();
        for e in &edges {
            check_cancel(cancel)?;
            if e.right.is_none() {
                corners[e.a].boundary = true;
                corners[e.b].boundary = true;
            }
        }
        let mut ids = mesh.source_vertices().iter();
        for (primitive, (positions, _)) in parts.iter().enumerate() {
            for index in 0..positions.len() {
                check_cancel(cancel)?;
                let &point = ids.next().ok_or("修改器的原角映射已失效")?;
                // 记录每个接缝来源，公共新面写入会检查蒙皮与形态的一致性。
                corners[point].sources.push(PrimitiveVertexSource { primitive, weights: vec![(index, 1.)] });
            }
        }
        for corner in &mut corners {
            check_cancel(cancel)?;
            corner.resolve()?;
        }
        Ok(Self { parts, morph, mesh, work, normals, corners, edges, cancel })
    }

    pub fn patch<const N: usize>(&self, output: &mut [Part], face: usize, ring: [(usize, Vec3); N])
        -> Result<(), String> {
        let material = self.mesh.face_sources(face).and_then(|v| v.first()).ok_or("新面缺少原材质")?.primitive;
        let points = ring.map(|(v, delta)| self.work.points[v] + delta.as_dvec3());
        let indices: [usize; N] = std::array::from_fn(|i| i);
        // 后续步骤从真实文档重建形态，故不再保留同一批顶点的显示偏移副本。
        native::append_patch(output, &mut None, material, &indices, &points, self.parts, self.morph, self.cancel,
            |i| Ok((&self.corners[ring[i].0].sources, ring[i].1)))
    }

    pub fn shell(&self, output: &mut [Part], thickness: f32) -> Result<(), String> {
        if !thickness.is_finite() || thickness <= 0. { return Err("实体化厚度必须为正".into()); }
        let inner = |vertex: usize| (-self.corners[vertex].miter * f64::from(thickness)).as_vec3();
        let mut start = 0;
        for (part, source) in output.iter_mut().zip(self.parts) {
            append_copy(part, source, part.faces.len(), true,
                |id| inner(self.mesh.source_vertices()[start + id]), self.cancel)?;
            start += source.0.len();
        }
        // 闭壳只新增反向内表面；开口的每条外沿单独补一片侧壁，内外相邻面共边反向。
        for edge in &self.edges {
            check_cancel(self.cancel)?;
            if edge.right.is_some() { continue; }
            let (a, b) = (edge.a, edge.b);
            self.patch(output, edge.left, [(b, Vec3::ZERO), (a, Vec3::ZERO), (a, inner(a)), (b, inner(b))])?;
        }
        Ok(())
    }
}
