//! 线性细分先在原拓扑上标记选边，再生成共用边点、自有面片与结果选区。

use super::super::{jobs::check_cancel, selection::MeshSelection, types::MeshElementKind};
use super::mesh::{MeshWork, edge, planar_convex, triangulate};
use bevy::math::DVec3;
use feathrise_scene_content::MAX_EDITABLE_MESH_FACE_VERTICES;
use std::{collections::{BTreeSet, HashMap}, sync::atomic::AtomicBool};

mod patterns;

/// 统一操作参数可表达的范围；可用刀数最终由当前对象的真实顶点和面容量决定。
pub(crate) const MAX_SUBDIVISION_CUTS: u8 = 100;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SubdivisionCorner {
    InnerVertex,
    Path,
    #[default]
    StraightCut,
    Fan,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SubdivisionOptions {
    pub cuts: u8,
    pub corner: SubdivisionCorner,
    pub create_ngons: bool,
}

impl Default for SubdivisionOptions {
    fn default() -> Self {
        Self { cuts: 1, corner: SubdivisionCorner::StraightCut, create_ngons: true }
    }
}


/// 算法返回每个子面的原面身份；原生来源据此保留接缝两侧各自的属性角。
pub(super) struct Subdivided {
    pub work: MeshWork,
    pub parent_faces: Vec<usize>,
    pub selected_vertices: MeshSelection,
    pub original_vertices: usize,
}

pub(super) fn subdivide_work(
    mut work: MeshWork,
    kind: MeshElementKind,
    selected: &MeshSelection,
    options: SubdivisionOptions,
    cancel: &AtomicBool,
) -> Result<Subdivided, String> {
    check_cancel(cancel)?;
    if !(1..=MAX_SUBDIVISION_CUTS).contains(&options.cuts) {
        return Err(format!("细分切割次数必须为1～{MAX_SUBDIVISION_CUTS}"));
    }
    let (edges, selected_vertices) = selected_edges(&work, kind, selected, cancel)?;
    if edges.is_empty() {
        return Err("细分需要完整选边，或选择需要细分的面".into());
    }
    let cuts = usize::from(options.cuts);
    let segments = cuts + 1;
    let original_vertices = work.points.len();


    // 只有原边参与拓扑模式判定；新建对角线不反向扩张相邻面选区。
    let mut edge_points = EdgePoints(HashMap::with_capacity(edges.len()));
    for &[a, b] in &edges {
        check_cancel(cancel)?;
        edge_points.add(&mut work, a, b, segments)?;
    }
    let old_faces = std::mem::take(&mut work.faces);
    let mut faces = Vec::with_capacity(old_faces.len());
    let mut parent_faces = Vec::new();
    for (parent, face) in old_faces.into_iter().enumerate() {
        check_cancel(cancel)?;
        let start = faces.len();
        subdivide_face(face, &mut edge_points, segments, options, &mut work, &mut faces)?;
        parent_faces.extend(std::iter::repeat_n(parent, faces.len() - start));
    }
    work.faces = faces;
    Ok(Subdivided { work, parent_faces, selected_vertices, original_vertices })
}

fn subdivide_face(
    face: Vec<usize>, edge_points: &mut EdgePoints, segments: usize,
    options: SubdivisionOptions, work: &mut MeshWork, faces: &mut Vec<Vec<usize>>,
) -> Result<(), String> {
        let cuts_on_sides: Vec<_> = (0..face.len())
            .filter(|&side| edge_points.has(face[side], face[(side + 1) % face.len()]))
            .collect();
        if cuts_on_sides.is_empty() {
            faces.push(face);
            return Ok(());
        }
        if face.len() == 4 && !planar_convex(&face, &work.points) {
            // 现有四边面的固定0→2剖分承载真实折面；在其三角片内生成网格，避免双线性插值移走表面。
            let triangles = [[face[0], face[1], face[2]], [face[0], face[2], face[3]]];
            if cuts_on_sides.len() == 4 {
                edge_points.add(work, face[0], face[2], segments)?;
                for tri in triangles {
                    patterns::triangle_grid(&tri, edge_points, segments, work, faces)?;
                }
            } else {
                for tri in triangles {
                    append_face(faces, edge_points.boundary(&tri), work)?;
                }
            }
            return Ok(());
        }

        match (face.len(), cuts_on_sides.as_slice()) {
            (3, [_, _, _]) => {
                patterns::triangle_grid(&face, edge_points, segments, work, faces)?;
            }
            (4, [_, _, _, _]) => {
                patterns::quad_grid(&face, edge_points, segments, work, faces)?;
            }
            _ => {
                let boundary = edge_points.boundary(&face);
                let children = patterns::partial_faces(&face, &cuts_on_sides, boundary, edge_points, options, work)?;
                for child in children {
                    append_face(faces, child, work)?;
                }
            }
        }
    Ok(())
}

fn selected_edges(
    work: &MeshWork,
    kind: MeshElementKind,
    selected: &MeshSelection,
    cancel: &AtomicBool,
) -> Result<(BTreeSet<[usize; 2]>, MeshSelection), String> {
    let count = match kind {
        MeshElementKind::Face => work.faces.len(),
        MeshElementKind::Edge => work.edges.len(),
        MeshElementKind::Vertex => work.points.len(),
    };
    if !selected.fits(count) { return Err("元素选择已经超出当前拓扑，请重新选择".into()); }
    let mut edges = BTreeSet::new();
    let mut vertices = MeshSelection::default();
    match kind {
        MeshElementKind::Face => {
            if selected.len() == count {
                for &edge in &work.edges { check_cancel(cancel)?; edges.insert(edge); }
                return Ok((edges, MeshSelection::all_checked(work.points.len(), cancel)?));
            }
            for index in selected.iter() {
                check_cancel(cancel)?;
                let face = &work.faces[index];
                for (side, &vertex) in face.iter().enumerate() {
                    vertices.insert(vertex);
                    edges.insert(edge(vertex, face[(side + 1) % face.len()]));
                }
            }
        }
        MeshElementKind::Edge => {
            for index in selected.iter() {
                check_cancel(cancel)?;
                let [a, b] = work.edges[index];
                vertices.insert(a);
                vertices.insert(b);
                edges.insert(edge(a, b));
            }
        }
        MeshElementKind::Vertex => {
            vertices = selected.clone();
            for &[a, b] in &work.edges {
                check_cancel(cancel)?;
                if vertices.contains(a) && vertices.contains(b) { edges.insert([a, b]); }
            }
        }
    }
    Ok((edges, vertices))
}

struct EdgePoints(HashMap<[usize; 2], Vec<usize>>);

impl EdgePoints {
    fn has(&self, a: usize, b: usize) -> bool {
        self.0.contains_key(&edge(a, b))
    }

    fn add(&mut self, work: &mut MeshWork, a: usize, b: usize, segments: usize) -> Result<(), String> {
        let [a, b] = edge(a, b);
        if self.has(a, b) {
            return Ok(());
        }
        let [start, end] = [work.points[a], work.points[b]];
        let mut points = Vec::with_capacity(segments - 1);
        let coordinate = |point: DVec3| point.as_vec3().as_dvec3();
        let mut previous = coordinate(start);
        for step in 1..segments {
            let point = start.lerp(end, step as f64 / segments as f64);
            let encoded = coordinate(point);
            // GLB 落盘后连续切点仍须可区分。
            if encoded == previous || encoded == coordinate(end) {
                return Err("选边已接近浮点精度，无法插入这些切点".into());
            }
            points.push(work.push_point(point)?);
            previous = encoded;
        }
        self.0.insert([a, b], points);
        Ok(())
    }

    fn ordered(&self, a: usize, b: usize) -> Vec<usize> {
        let Some(points) = self.0.get(&edge(a, b)) else { return Vec::new(); };
        if a < b { points.clone() } else { points.iter().rev().copied().collect() }
    }

    fn chain(&self, a: usize, b: usize) -> Vec<usize> {
        let mut chain = vec![a];
        chain.extend(self.ordered(a, b));
        chain.push(b);
        chain
    }

    fn boundary(&self, face: &[usize]) -> Vec<usize> {
        let mut boundary = Vec::with_capacity(face.len());
        for (index, &vertex) in face.iter().enumerate() {
            boundary.push(vertex);
            boundary.extend(self.ordered(vertex, face[(index + 1) % face.len()]));
        }
        boundary
    }
}

pub(super) fn append_face(
    faces: &mut Vec<Vec<usize>>,
    face: Vec<usize>,
    work: &MeshWork,
) -> Result<(), String> {
    // 保留可编辑子面，写回图元时才三角化。仅超出单面表示能力时提前拆分。
    if face.len() <= MAX_EDITABLE_MESH_FACE_VERTICES { faces.push(face); return Ok(()); }
    let origin = work.points[face[0]];
    let span = face.iter().map(|&vertex| (work.points[vertex] - origin).length())
        .fold(0.0_f64, f64::max);
    if !span.is_finite() || span == 0.0 { return Err("细分后面片退化".into()); }
    let points = face.iter().map(|&vertex| (work.points[vertex] - origin) / span).collect::<Vec<_>>();
    let local = (0..face.len()).collect::<Vec<_>>();
    for triangle in triangulate(&local, &points)? {
        faces.push(triangle.map(|corner| face[corner]).to_vec());
    }
    Ok(())
}
