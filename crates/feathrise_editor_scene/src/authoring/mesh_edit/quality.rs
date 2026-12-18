//! 网格质量检查。只读当前工作网格和同一版本的源属性，在后台生成可直接采用的点、边、面选区。

mod orientation;
#[cfg(test)]
mod tests;

use super::{mesh_geometry::{WorldMesh, point_key}, native_source::NativeSource, selection::MeshSelection,
    types::MeshElementKind};
use bevy::math::{DVec3, Vec3};
use std::{collections::HashMap, sync::atomic::{AtomicBool, Ordering}};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Issue {
    Boundary, NonManifold, Degenerate, Duplicate, Loose, Winding, Inward, Normals,
}

impl Issue {
    pub(crate) const ALL: [Self; 8] = [Self::Boundary, Self::NonManifold, Self::Degenerate, Self::Duplicate,
        Self::Loose, Self::Winding, Self::Inward, Self::Normals];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Boundary => "开放边界",
            Self::NonManifold => "非流形边",
            Self::Degenerate => "退化三角",
            Self::Duplicate => "重复面",
            Self::Loose => "孤立点",
            Self::Winding => "绕序冲突",
            Self::Inward => "朝内面",
            Self::Normals => "异常法线",
        }
    }
}

#[derive(Default)]
pub(super) struct Report {
    locations: [MeshSelection; Issue::ALL.len()],
    degenerate: usize,
}

impl Report {
    pub(super) fn selection(&self, issue: Issue) -> (MeshElementKind, &MeshSelection) {
        let kind = match issue {
            Issue::Boundary | Issue::NonManifold => MeshElementKind::Edge,
            Issue::Degenerate | Issue::Loose | Issue::Normals => MeshElementKind::Vertex,
            Issue::Duplicate | Issue::Winding | Issue::Inward => MeshElementKind::Face,
        };
        (kind, &self.locations[issue as usize])
    }

    pub(super) fn count(&self, issue: Issue) -> usize {
        if issue == Issue::Degenerate { self.degenerate } else { self.locations[issue as usize].len() }
    }

    fn mark(&mut self, issue: Issue, index: usize) { self.locations[issue as usize].insert(index); }
}

fn check_cancel(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) { Err("网格检查已取消".into()) } else { Ok(()) }
}

type Primitive = (Vec<Vec3>, Vec<u32>);

struct Geometry {
    points: Vec<DVec3>,
    // 绘制网格刻意不焊接同向边和多重共边。诊断按一致的基础位置与静置画面补齐邻接，
    // 只在检查中使用这份身份，不改动原来的 UV、硬边、形态或蒙皮拆点。
    ids: Vec<usize>,
}

impl Geometry {
    fn local(mesh: &WorldMesh, parts: Option<&[Primitive]>, offsets: Option<&[Option<Vec<Vec3>>]>,
        cancel: &AtomicBool) -> Result<Self, String> {
        if let Some(recipe) = mesh.recipe_points() {
            let points = recipe.iter().map(|v| DVec3::from_array(v.map(f64::from))).collect();
            return Ok(Self { points, ids: (0..recipe.len()).collect() });
        }
        let parts = parts.ok_or("缺少原生网格来源")?;
        let mapping = mesh.source_vertices().ok_or("原生顶点身份已失效")?;
        let mut points = vec![DVec3::ZERO; mesh.vertices.len()];
        let mut ids = vec![0; mesh.vertices.len()];
        let mut grouped = HashMap::new();
        let mut base = 0;
        for (p, (positions, _)) in parts.iter().enumerate() {
            let delta = offsets.and_then(|all| all[p].as_deref());
            for (i, &point) in positions.iter().enumerate() {
                check_cancel(cancel)?;
                let id = *mapping.get(base + i).ok_or("原生顶点数量已改变")?;
                points[id] = point.as_dvec3();
                let displayed = point + delta.map_or(Vec3::ZERO, |v| v[i]);
                ids[id] = *grouped.entry((point_key(point), point_key(displayed))).or_insert(id);
            }
            base += positions.len();
        }
        if base != mapping.len() { return Err("原生顶点数量已改变".into()); }
        Ok(Self { points, ids })
    }
}

pub(super) fn check(mesh: &WorldMesh, source: Option<&NativeSource>, cancel: &AtomicBool)
    -> Result<Report, String> {
    check_cancel(cancel)?;
    let mut report = Report::default();
    let parts = source.map(|s| s.primitives.as_slice());
    let offsets = source.and_then(|s| s.morph_offsets.as_deref()).map(Vec::as_slice);
    let geometry = Geometry::local(mesh, parts, offsets, cancel)?;
    if let (Some(source), Some(mapping)) = (source, mesh.source_vertices()) {
        let mut bases = Vec::with_capacity(source.primitives.len());
        let mut base = 0;
        let mut used = vec![false; mesh.vertices.len()];
        for (primitive, (positions, indices)) in source.primitives.iter().enumerate() {
            bases.push(base);
            let offsets = offsets.and_then(|parts| parts[primitive].as_ref());
            for tri in indices.chunks_exact(3) {
                check_cancel(cancel)?;
                let raw = [tri[0], tri[1], tri[2]].map(|v| v as usize);
                let vertices = raw.map(|v| mapping[base + v]);
                for v in vertices { used[v] = true; }
                let collapsed = |[a,b,c]: [DVec3; 3]| (b - a).cross(c - a) == DVec3::ZERO;
                if collapsed(vertices.map(|v| geometry.points[v])) || offsets.is_some_and(|delta|
                    collapsed(raw.map(|i| (positions[i] + delta[i]).as_dvec3()))) {
                    // 退化三角不会进入工作面表，仍显示真实源三角数并定位到其全部角点。
                    report.degenerate += 1;
                    for v in vertices { report.mark(Issue::Degenerate, v); }
                }
            }
            base += positions.len();
        }
        for (id, referenced) in used.into_iter().enumerate() {
            if !referenced { report.mark(Issue::Loose, id); }
        }
        for &(part, vertex) in &source.editing.bad_normals {
            report.mark(Issue::Normals, mapping[bases[part] + vertex]);
        }
    }
    orientation::solve(mesh, &geometry, Some(&mut report), cancel)?;
    Ok(report)
}

/// 与检查共享有向邻接、组件判定和闭壳体积。只给出需逆序的编辑面，保存仍走原拓扑事务。
pub(super) fn corrections(mesh: &WorldMesh, primitives: Option<&[Primitive]>, offsets: Option<&[Option<Vec<Vec3>>]>,
    cancel: &AtomicBool) -> Result<MeshSelection, String> {
    let geometry = Geometry::local(mesh, primitives, offsets, cancel)?;
    orientation::solve(mesh, &geometry, None, cancel)
}
