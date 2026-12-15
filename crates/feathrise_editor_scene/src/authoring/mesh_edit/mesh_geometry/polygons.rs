//! 编辑面仅定义边界与组成三角。显示、绘制和几何写回始终引用原图元角。
use super::{NativeFaceSource, NativeTopology, Topology, WorldMesh};
use super::super::topology_ops::NativePrimitiveTopology;
use feathrise_editor_animation_model::data::{EditFace, MeshEditingData};
use feathrise_scene_content::MeshFace;
use std::{collections::HashMap, ops::Range, sync::Arc};

impl NativeTopology {
    pub(super) fn empty(source_vertices: Vec<usize>, editing: Arc<MeshEditingData>) -> Self {
        Self { faces: vec![], triangles: vec![], edges: vec![], edge_faces: vec![], source_vertices,
            source_faces: vec![], face_offsets: vec![0], triangle_faces: vec![], editing }
    }
    pub(super) fn range(&self, face: usize) -> Option<Range<usize>> {
        Some(*self.face_offsets.get(face)?..*self.face_offsets.get(face+1)?)
    }

    pub(super) fn push_face(&mut self, ring: &[usize], triangles: impl IntoIterator<Item=([usize;3], NativeFaceSource)>,
        edges: &mut HashMap<[usize; 2], usize>) -> Result<(), String> {
        let face = self.faces.len();
        let mut corners = [0; feathrise_scene_content::MAX_EDITABLE_MESH_FACE_VERTICES];
        if ring.len() > corners.len() { return Err("编辑面边界超出可编辑范围".into()); }
        for (dst, &v) in corners.iter_mut().zip(ring) { *dst = v as u32; }
        self.faces.push(MeshFace::new(&corners[..ring.len()])?);
        for (triangle, source) in triangles {
            self.triangles.push(triangle);
            self.source_faces.push(source);
            self.triangle_faces.push(face);
        }
        self.face_offsets.push(self.triangles.len());
        for (&a, &b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
            let key = [a.min(b), a.max(b)];
            let index = *edges.entry(key).or_insert_with(|| {
                self.edges.push(key);
                self.edge_faces.push(Vec::new());
                self.edges.len() - 1
            });
            self.edge_faces[index].push(face);
        }
        Ok(())
    }

    pub(super) fn grouped(&self, editing: Arc<MeshEditingData>) -> Result<Self, String> {
        let index = self.source_faces.iter().enumerate()
            .map(|(i, s)| ((s.primitive, s.triangle), i)).collect::<HashMap<_, _>>();
        let mut assigned = vec![None; self.triangles.len()];
        let mut groups = Vec::with_capacity(editing.faces.len());
        for face in &editing.faces {
            let triangles = face.triangles.iter().map(|t|
                index.get(&(face.primitive, *t)).copied().ok_or("编辑面引用了退化三角"))
                .collect::<Result<Vec<_>,_>>()?;
            for &i in &triangles {
                if assigned[i].replace(groups.len()).is_some() { return Err("编辑面重复使用了三角".into()); }
            }
            let ring = face.boundary.iter().map(|offset| {
                let i = index.get(&(face.primitive, offset/3)).ok_or("缺少编辑面角")?;
                Ok(self.triangles[*i][offset%3])
            }).collect::<Result<Vec<_>,String>>()?;
            if triangles.iter().flat_map(|&i| self.triangles[i]).any(|v| !ring.contains(&v)) {
                return Err("编辑面在当前形态下的共享角已经分离".into());
            }
            groups.push(Some((ring, triangles)));
        }
        let mut result = Self::empty(self.source_vertices.clone(), editing);
        let mut edges = HashMap::new();
        for (i, group) in assigned.into_iter().enumerate() {
            let item = |i: usize| (self.triangles[i], self.source_faces[i]);
            match group {
                Some(id) => if let Some((ring, triangles)) = groups[id].take() {
                    result.push_face(&ring, triangles.into_iter().map(item), &mut edges)?;
                },
                None => result.push_face(&self.triangles[i], [item(i)], &mut edges)?,
            }
        }
        Ok(result)
    }

    fn encode(&self, ring: &[usize], triangles: &[usize]) -> Result<EditFace, String> {
        let primitive = self.source_faces[triangles[0]].primitive;
        let boundary = ring.iter().map(|v| triangles.iter().find_map(|&i| {
            self.triangles[i].iter().position(|p| p == v).map(|c| 3*self.source_faces[i].triangle+c)
        }).ok_or("编辑面缺少属性角")).collect::<Result<_,_>>()?;
        Ok(EditFace { primitive, boundary, triangles: triangles.iter().map(|&i| self.source_faces[i].triangle).collect() })
    }
}

impl WorldMesh {
    pub fn face_triangle_range(&self, face: usize) -> Option<Range<usize>> {
        match &self.topology { Topology::Native(t) => t.range(face), _ => None }
    }
    pub fn face_sources(&self, face: usize) -> Option<&[NativeFaceSource]> {
        self.source_faces()?.get(self.face_triangle_range(face)?)
    }
    /// 返回沿多边面边界的有向源角对。挤出侧壁不能取到三角化产生的内部对角线。
    pub fn face_edge_source(&self, face: usize, side: usize) -> Option<(usize,usize,usize)> {
        let ring = self.faces().get(face)?.indices();
        let a = *ring.get(side)? as usize;
        let b = ring[(side+1)%ring.len()] as usize;
        self.face_triangle_range(face)?.find_map(|i| {
            let tri = self.native_triangle(i)?;
            let j = tri.iter().position(|&v| v == a)?;
            let k = (j+1)%3;
            let source = &self.source_faces()?[i];
            (tri[k] == b).then_some((source.primitive, source.corners[j], source.corners[k]))
        })
    }
    pub fn triangle_face(&self, triangle: usize) -> Option<usize> {
        match &self.topology {
            Topology::Scene(s) => s.geometry.triangles_with_faces().get(triangle).map(|t| t.0),
            Topology::Native(t) => t.triangle_faces.get(triangle).copied(),
        }
    }
    pub fn native_triangle(&self, index: usize) -> Option<[usize;3]> {
        match &self.topology { Topology::Native(t) => t.triangles.get(index).copied(), _ => None }
    }
    pub fn seam_corners(&self) -> &[(usize, usize)] {
        match &self.topology {
            Topology::Native(t) => &t.editing.seams,
            _ => &[],
        }
    }

    /// 表面编辑按原图元的三角号和角序寻址。对共边写入两侧，属性拆点不能丢掉另一侧。
    pub fn edge_corners(&self, edge: usize) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.edge_faces(edge).filter_map(move |face| {
            let [a, b] = self.edges()[edge];
            self.face_triangle_range(face)?.find_map(|index| {
                let triangle = self.native_triangle(index)?;
                let i = triangle.iter().position(|&v| v == a)?;
                let side = if triangle[(i + 1) % 3] == b { i }
                    else if triangle[(i + 2) % 3] == b { (i + 2) % 3 } else { return None; };
                let source = self.source_faces()?[index];
                Some((source.primitive, source.triangle * 3 + side))
            })
        })
    }

    pub fn can_join_edge(&self, a: usize, b: usize) -> bool {
        let Topology::Native(t) = &self.topology else { return true; };
        let (Some([left]), Some([right])) = (self.face_sources(a), self.face_sources(b)) else { return false; };
        if left.primitive != right.primitive { return false; }
        let class = |i: usize| t.editing.corner_classes.get(left.primitive).map_or(i, |classes| classes[i]);
        let mut matched = 0;
        let first = t.triangles[t.face_offsets[a]];
        let second = t.triangles[t.face_offsets[b]];
        for (i, v) in first.iter().enumerate() {
            if let Some(j) = second.iter().position(|w| w == v) {
                if class(left.corners[i]) != class(right.corners[j]) { return false; }
                if !t.editing.seams.is_empty() && first[(i + 1) % 3] == second[(j + 2) % 3]
                    && (t.editing.seams.binary_search(&(left.primitive, left.triangle * 3 + i)).is_ok()
                        || t.editing.seams.binary_search(&(right.primitive, right.triangle * 3 + (j + 2) % 3)).is_ok()) {
                    return false;
                }
                matched += 1;
            }
        }
        matched == 2
    }

    pub fn join_native_faces(&self, pairs: &[(usize,usize,[usize;4])]) -> Result<Self, String> {
        let Topology::Native(t) = &self.topology else { return Err("需要原生图元".into()); };
        let mut faces = t.editing.faces.clone();
        for &(a,b,ring) in pairs {
            if !self.can_join_edge(a,b) { return Err("不能合并属性缝两侧的三角".into()); }
            faces.push(t.encode(&ring, &[t.face_offsets[a], t.face_offsets[b]])?);
        }
        let editing = Arc::new(MeshEditingData { faces, seams: t.editing.seams.clone(),
            corner_classes: t.editing.corner_classes.clone(), ..Default::default() });
        Ok(Self::new(self.vertices.clone(), Topology::Native(t.grouped(editing)?)))
    }

    pub fn write_face_groups(&self, output: &mut [NativePrimitiveTopology]) -> Result<(),String> {
        let Topology::Native(t) = &self.topology else { return Err("需要原生图元".into()); };
        for part in &mut *output { part.faces.clear(); }
        for face in &t.editing.faces {
            output.get_mut(face.primitive).ok_or("面来源图元已变化")?.faces.push(face.clone());
        }
        Ok(())
    }
}
