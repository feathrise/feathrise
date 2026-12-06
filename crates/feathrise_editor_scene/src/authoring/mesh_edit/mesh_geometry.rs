//! 当前网格的世界坐标缓存与选择。遮挡沿用作者几何共享的局部三角加速索引。

mod spatial;

use self::spatial::{Bounds, ScreenIndex};
use super::{selection::MeshSelection, types::MeshElementKind};
use crate::authoring::placement_pose::placement_rotation;
use crate::viewport::placement_move::MoveCamera;
use bevy::{math::{DQuat, DVec3}, prelude::*};
use feathrise_scene_content::{EditableMeshGeometry, MeshFace, ScenePlacementAssetTarget, ScenePlacementRecord};

pub(super) struct WorldMesh {
    pub vertices: Vec<Vec3>,
    topology: Topology,
    screen: [Option<ScreenIndex>; 3],
}

struct Topology {
    source: ScenePlacementAssetTarget,
    geometry: EditableMeshGeometry,
    translation: Vec3,
    rotation: Quat,
    scale: Vec3,
    inverse_rotation: DQuat,
}

fn point_ray_depth(point: DVec3, ray: Ray3d) -> (f64, f64) {
    let direction = ray.direction.as_dvec3();
    let distance = (point - ray.origin.as_dvec3()).dot(direction) / direction.length_squared();
    // 世界标记由 f32 投影，局部射线使用 f64；只容忍原有世界坐标的舍入误差。
    let epsilon = 0.00005 + distance.abs().max(point.abs().max_element()) * f64::from(f32::EPSILON) * 2.0;
    (distance, epsilon)
}

pub(super) fn world_mesh(record: &ScenePlacementRecord) -> Option<WorldMesh> {
    let geometry = record.asset_target.editable_geometry()?;
    let translation = Vec3::from_array(record.translation);
    let scale = Vec3::from_array(record.scale);
    let rotation = placement_rotation(record);
    if !translation.is_finite() || !scale.is_finite() || scale.min_element() <= 0.0
        || !rotation.is_finite() {
        return None;
    }
    let vertices: Vec<_> = geometry.vertices().iter().map(|point| {
        let local = Vec3::from_array(point.map(|value| value as f32 * 0.0005));
        translation + rotation * (local * scale)
    }).collect();
    if vertices.iter().any(|point| !point.is_finite()) {
        return None;
    }

    Some(WorldMesh::new(vertices, Topology {
        source: record.asset_target.clone(), geometry, translation, rotation, scale,
        inverse_rotation: rotation.as_dquat().normalize().inverse(),
    }))
}

impl WorldMesh {
    fn new(vertices: Vec<Vec3>, topology: Topology) -> Self {
        let edges = topology.geometry.edges();
        let faces = topology.geometry.faces();
        // 候选索引随冻结的几何构建一次，所有来源复用实际视口的点选和框选。
        let screen = [
            ScreenIndex::new(vertices.len(), |i| Bounds::point(vertices[i])),
            ScreenIndex::new(edges.len(), |i| {
                let [a, b] = edges[i];
                Bounds::point(vertices[a]).include(vertices[b])
            }),
            ScreenIndex::new(faces.len(), |i| {
                let face = faces[i].indices();
                face.iter().fold(Bounds::point(vertices[face[0] as usize]), |bounds, &v| {
                    bounds.include(vertices[v as usize])
                })
            }),
        ];
        Self { vertices, topology, screen }
    }

    pub fn matches_record(&self, record: &ScenePlacementRecord) -> bool {
        let Topology { source, geometry, translation, rotation, scale, .. } = &self.topology;
        translation.to_array() == record.translation
            && *rotation == placement_rotation(record)
            && scale.to_array() == record.scale
            && match &record.asset_target {
                ScenePlacementAssetTarget::EditableMesh { geometry: authored, .. } => geometry.same_storage(authored),
                authored => source == authored,
            }
    }

    pub fn edges(&self) -> &[[usize; 2]] {
        self.topology.geometry.edges()
    }

    pub fn faces(&self) -> &[MeshFace] {
        self.topology.geometry.faces()
    }

    pub fn edge_faces(&self, edge: usize) -> impl Iterator<Item = usize> {
        self.topology.geometry.adjacent_faces(edge)
    }
    pub fn count(&self, kind: MeshElementKind) -> usize {
        match kind {
            MeshElementKind::Vertex => self.vertices.len(),
            MeshElementKind::Edge => self.edges().len(),
            MeshElementKind::Face => self.faces().len(),
        }
    }
    pub fn all(&self, kind: MeshElementKind) -> MeshSelection {
        MeshSelection::all(self.count(kind))
    }
    #[cfg(test)]
    pub fn element_mask(&self, kind: MeshElementKind, index: usize) -> MeshSelection {
        let mut selection = MeshSelection::default();
        self.for_each_element_vertex(kind, index, |vertex| selection.insert(vertex));
        selection
    }
    fn for_each_element_vertex(&self, kind: MeshElementKind, index: usize, f: impl FnMut(usize)) {
        match kind {
            MeshElementKind::Vertex => std::iter::once(index).for_each(f),
            MeshElementKind::Edge => self.edges()[index].into_iter().for_each(f),
            MeshElementKind::Face => self.faces()[index].indices().iter().map(|&v| v as usize).for_each(f),
        }
    }
    pub fn selected_vertices(&self, kind: MeshElementKind, selected: &MeshSelection) -> MeshSelection {
        let count = self.count(kind);
        if kind == MeshElementKind::Vertex {
            // 生产选择始终来自当前拓扑；仍丢弃来自旧夹具或失效状态的越界 ID。
            if selected.iter().all(|i| i < count) {
                return selected.clone();
            }
            return selected.iter().take_while(|&i| i < count).collect();
        }
        let mut vertices = MeshSelection::default();
        for index in selected.iter().take_while(|&i| i < count) {
            self.for_each_element_vertex(kind, index, |vertex| vertices.insert(vertex));
        }
        vertices
    }
    pub fn convert_selection(
        &self,
        old: MeshElementKind,
        new: MeshElementKind,
        selected: &MeshSelection,
    ) -> MeshSelection {
        let vertices = self.selected_vertices(old, selected);
        match new {
            MeshElementKind::Vertex => vertices,
            MeshElementKind::Edge => self.edges().iter().enumerate().filter_map(|(index, &[a, b])| {
                (vertices.contains(a) && vertices.contains(b)).then_some(index)
            }).collect(),
            MeshElementKind::Face => self.faces().iter().enumerate().filter_map(|(index, face)| {
                face.indices().iter().all(|&v| vertices.contains(v as usize)).then_some(index)
            }).collect(),
        }
    }
    fn nearest_face_within(&self, origin: DVec3, direction: DVec3, max_distance: f64) -> Option<(usize, f64)> {
        let Topology { geometry, translation, inverse_rotation, scale, .. } = &self.topology;
        let half_mm = 2_000.0 / scale.as_dvec3();
        // 射线逆变换后方向保留尺度，交距参数继续以世界米计，非均匀缩放也可比较遮挡。
        let origin = (*inverse_rotation * (origin - translation.as_dvec3())) * half_mm;
        let direction = (*inverse_rotation * direction) * half_mm;
        let (triangle, distance) = geometry.nearest_triangle(origin, direction, max_distance)?;
        Some((geometry.triangles_with_faces()[triangle].0, distance))
    }
    pub fn nearest_face(&self, ray: Ray3d) -> Option<(usize, f32)> {
        self.nearest_face_within(ray.origin.as_dvec3(), ray.direction.as_dvec3(), f64::INFINITY)
            .map(|(face, distance)| (face, distance as f32))
    }
    pub fn visible(&self, camera: MoveCamera, point: Vec3) -> bool {
        camera.project(point).is_some_and(|screen| self.visible_at(camera, point.as_dvec3(), screen))
    }
    fn visible_at(&self, camera: MoveCamera, point: DVec3, screen: Vec2) -> bool {
        let Some(ray) = camera.ray(screen) else {
            return false;
        };
        let (distance, epsilon) = point_ray_depth(point, ray);
        let limit = distance - epsilon;
        let direction = ray.direction.as_dvec3();
        // 保留观察方向和近面起点深度，由已知几何点锚定射线，避免投影往返将轮廓角移出前方包围盒。
        let origin = point - direction * distance;
        limit <= 0.0 || self.nearest_face_within(origin, direction, limit).is_none_or(|(_, hit)| hit >= limit)
    }
    pub fn center(&self, kind: MeshElementKind, index: usize) -> Vec3 {
        let mut sum = DVec3::ZERO;
        let mut count = 0;
        self.for_each_element_vertex(kind, index, |vertex| {
            sum += self.vertices[vertex].as_dvec3();
            count += 1;
        });
        (sum / f64::from(count)).as_vec3()
    }
    /// 面标记与框选共用实际可见三角的重心；凹面均值可能落在面外。
    pub fn visible_representative(
        &self,
        kind: MeshElementKind,
        index: usize,
        camera: MoveCamera,
    ) -> Option<Vec3> {
        if kind == MeshElementKind::Face {
            let geometry = &self.topology.geometry;
            geometry.face_triangles(index)?
                .iter()
                .map(|&[a, b, c]| (self.vertices[a] + self.vertices[b] + self.vertices[c]) / 3.0)
                .find(|&point| {
                    let Some(ray) = camera.project(point).and_then(|screen| camera.ray(screen)) else {
                        return false;
                    };
                    let (distance, epsilon) = point_ray_depth(point.as_dvec3(), ray);
                    // 标记必须能由正常点击命中同一处表面，侧朝视线的零面积三角不显示标记。
                    self.nearest_face(ray).is_some_and(|(face, hit)| {
                        face == index && (f64::from(hit) - distance).abs() <= epsilon
                    })
                })
        } else {
            let point = self.center(kind, index);
            self.visible(camera, point).then_some(point)
        }
    }
    pub fn pick(&self, kind: MeshElementKind, camera: MoveCamera, cursor: Vec2) -> Option<usize> {
        if !cursor.is_finite() {
            return None;
        }
        if kind == MeshElementKind::Face {
            let ray = camera.ray(cursor)?;
            let (face, distance) = self.nearest_face(ray)?;
            // 只核对真实命中的远裁面，部分裁剪后仍可见的表面继续接受点击。
            return camera.project(ray.get_point(distance)).map(|_| face);
        }
        let logical = camera.size * camera.inverse_scale;
        let pointer = cursor * logical;
        let radius = Vec2::splat(10.0) / logical;
        let mut nearest = None;
        self.visit_candidates(kind, camera, cursor - radius, cursor + radius, |index| {
            let candidate = match kind {
                MeshElementKind::Vertex => {
                    let point = self.vertices[index];
                    camera.project(point).map(|screen| (point.as_dvec3(), screen))
                }
                MeshElementKind::Edge => self.edge_pick_point(index, camera, logical, pointer),
                MeshElementKind::Face => unreachable!(),
            };
            let Some((point, screen)) = candidate else { return; };
            let distance = pointer.distance(screen * logical);
            if distance <= 10.0
                && nearest.is_none_or(|(best_index, best)| (distance, index) < (best, best_index))
                && self.visible_at(camera, point, screen)
            {
                nearest = Some((index, distance));
            }
        });
        nearest.map(|(i, _)| i)
    }
    fn edge_pick_point(
        &self,
        index: usize,
        camera: MoveCamera,
        logical: Vec2,
        pointer: Vec2,
    ) -> Option<(DVec3, Vec2)> {
        let indices = self.edges()[index];
        let [start, end] = indices.map(|vertex| camera.clip(self.vertices[vertex]).as_dvec4());
        if !start.is_finite() || !end.is_finite() {
            return None;
        }
        let (mut first, mut last) = (0.0_f64, 1.0_f64);
        // 反向深度两侧都按齐次坐标裁剪，保留穿过近/远平面后仍可点击的边。
        for (a, b) in [(start.z, end.z), (start.w - start.z, end.w - end.z)] {
            if a < 0.0 && b < 0.0 {
                return None;
            }
            if a < 0.0 {
                first = first.max(a / (a - b));
            } else if b < 0.0 {
                last = last.min(a / (a - b));
            }
        }
        if first >= last {
            return None;
        }
        let a = start.lerp(end, first);
        let b = start.lerp(end, last);
        if a.w <= 0.0 || b.w <= 0.0 {
            return None;
        }
        let screen = |p: bevy::math::DVec4| {
            Vec2::new((p.x / p.w) as f32, (-p.y / p.w) as f32) * 0.5
        };
        let screen_start = screen(a);
        let edge = (screen(b) - screen_start) * logical;
        let squared = edge.length_squared();
        if !squared.is_finite() || squared < 0.01 {
            return None;
        }
        let t = ((pointer - screen_start * logical).dot(edge) / squared).clamp(0.0, 1.0);
        let cursor = screen_start + edge / logical * t;
        if pointer.distance_squared(cursor * logical) > 100.0 {
            return None;
        }
        // 用屏幕比例与透视 w 反算源边参数，遮挡射线锚在共享 BVH 的真实边上。
        let t = f64::from(t);
        let along = t * a.w / ((1.0 - t) * b.w + t * a.w);
        let Topology { geometry, translation, scale, inverse_rotation, .. } = &self.topology;
        let [start, end] = indices.map(|i| DVec3::from_array(geometry.vertices()[i].map(f64::from)));
        let local = start.lerp(end, first + (last - first) * along) * (scale.as_dvec3() * 0.0005);
        Some((translation.as_dvec3() + inverse_rotation.conjugate() * local, cursor))
    }
    /// 框内点、边中点或可见面标记才被纳入；与绘制共用真实面片代表点。
    pub fn in_box(
        &self,
        kind: MeshElementKind,
        camera: MoveCamera,
        start: Vec2,
        end: Vec2,
    ) -> MeshSelection {
        if !start.is_finite() || !end.is_finite() {
            return MeshSelection::default();
        }
        let min = start.min(end);
        let max = start.max(end);
        let mut selection = MeshSelection::default();
        self.visit_candidates(kind, camera, min, max, |index| {
            // 点/边先筛投影框再查遮挡；大网格的小框不为框外元素发射射线。
            let in_box = |screen: Vec2| screen.cmpge(min).all() && screen.cmple(max).all();
            let match_selection = if kind == MeshElementKind::Face {
                self.visible_representative(kind, index, camera)
                    .and_then(|point| camera.project(point)).is_some_and(in_box)
            } else {
                let point = self.center(kind, index);
                camera.project(point).is_some_and(|screen| {
                    in_box(screen) && self.visible_at(camera, point.as_dvec3(), screen)
                })
            };
            if match_selection {
                selection.insert(index);
            }
        });
        selection
    }
    fn visit_candidates(
        &self,
        kind: MeshElementKind,
        camera: MoveCamera,
        min: Vec2,
        max: Vec2,
        callback: impl FnMut(usize),
    ) {
        let index = match kind {
            MeshElementKind::Vertex => 0,
            MeshElementKind::Edge => 1,
            MeshElementKind::Face => 2,
        };
        if let Some(tree) = &self.screen[index] {
            tree.visit(camera, min, max, callback);
        } else {
            (0..self.count(kind)).for_each(callback);
        }
    }
}
