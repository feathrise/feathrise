//! 源三角只在读取文档时映射一次。拾取、诊断与绘制均复用同一套编辑面和几何边号。

use super::{DVec2, MeshSelection, NativeSource, Projection, Vec2, WorldMesh, check_cancel};
use feathrise_editor_animation_model::data::AnimationDocument;
use std::{collections::HashMap, sync::atomic::AtomicBool};

pub(super) const NONE: usize = usize::MAX;

pub(super) struct Layout {
    pub uv: Vec<Option<Vec<Vec2>>>,
    pub fitted: Projection,
    pub islands: Vec<usize>,
    pub count: usize,
    pub edges: Vec<[usize; 3]>,
    pub seams: MeshSelection,
}

impl Layout {
    pub fn load(source: &NativeSource, mesh: &WorldMesh, document: &AnimationDocument,
        cancel: &AtomicBool) -> Result<Self, String> {
        let (uv, islands) = document.inspect_structure(|draft| draft.uv_layout(source.node, cancel))?;
        check_cancel(cancel)?;
        Self::build(mesh, uv, islands, cancel)
    }

    pub(super) fn build(mesh: &WorldMesh, uv: Vec<Option<Vec<Vec2>>>, groups: Vec<Vec<(usize, usize)>>,
        cancel: &AtomicBool) -> Result<Self, String> {
        let mut min = DVec2::ZERO;
        let mut max = DVec2::ONE;
        for point in uv.iter().flatten().flatten() {
            check_cancel(cancel)?;
            if !point.is_finite() { return Err("UV 坐标无效".into()); }
            min = min.min(point.as_dvec2());
            max = max.max(point.as_dvec2());
        }
        let fitted = Projection { center: (max + min) * 0.5, scale: 0.94 / (max - min).max_element() };
        let faces = mesh.source_faces();
        // 工作三角按编辑面分组，GLB 保持原图元顺序，不能直接套用组中的三角序号。
        let mut islands = vec![NONE; faces.len()];
        let mut count = 0;
        let mut ids = HashMap::with_capacity(faces.len());
        for (i, face) in faces.iter().enumerate() {
            check_cancel(cancel)?;
            ids.insert((face.primitive, face.triangle), i);
        }
        for group in groups {
            let mut visible = false;
            for key in group {
                check_cancel(cancel)?;
                if let Some(&i) = ids.get(&key) {
                    islands[i] = count;
                    visible = true;
                }
            }
            count += usize::from(visible);
        }
        // 只枚举几何边所绑定的实际面角，隐藏对角线不会参与拾取或绘制。
        let mut seams = MeshSelection::default();
        let mut edges = vec![[NONE; 3]; faces.len()];
        for edge in 0..mesh.edges().len() {
            check_cancel(cancel)?;
            for (primitive, corner) in mesh.edge_corners(edge) {
                let i = *ids.get(&(primitive, corner / 3)).ok_or("编辑面缺少原图元角")?;
                edges[i][corner % 3] = edge;
                if mesh.seam_corners().binary_search(&(primitive, corner)).is_ok() { seams.insert(edge); }
            }
        }
        Ok(Self { uv, fitted, islands, count, edges, seams })
    }

    pub fn triangle(&self, source: &super::NativeFaceSource, projection: Projection) -> Option<[DVec2; 3]> {
        let uv = self.uv[source.primitive].as_ref()?;
        Some(source.corners.map(|corner| projection.project(uv[corner])))
    }
}
