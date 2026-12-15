//! 当前网格的世界坐标缓存与选择。遮挡沿用作者几何共享的局部三角加速索引。

mod spatial;
mod polygons;
pub(super) mod uv; // UV 诊断复用同一包围盒索引，面号与三维工作网格严格一致。

use self::spatial::{Bounds, ScreenIndex};
use super::{author_affine::AuthorAffine, selection::MeshSelection, types::MeshElementKind};
use crate::authoring::placement_pose::placement_rotation;
use crate::viewport::placement_move::MoveCamera;
use bevy::{math::DVec3, prelude::*};
use feathrise_editor_animation_model::data::MeshEditingData;
use feathrise_scene_content::{EditableMeshGeometry, MeshFace, ScenePlacementAssetTarget, ScenePlacementRecord};
use std::{collections::HashMap, sync::Arc};

pub(super) struct WorldMesh {
    pub vertices: Vec<Vec3>,
    topology: Topology,
    screen: [Option<ScreenIndex>; 3],
}

enum Topology {
    Scene(SceneTopology),
    Native(NativeTopology),
}

struct SceneTopology {
    source: ScenePlacementAssetTarget,
    geometry: EditableMeshGeometry,
    translation: Vec3,
    rotation: Quat,
    scale: Vec3,
    space: AuthorAffine,
    world_override: Option<Mat4>,
}

/// 一项几何点可以对应多个图元角；源角身份独立保留，不能仅凭相同坐标焊接。
struct NativeTopology {
    faces: Vec<MeshFace>,
    triangles: Vec<[usize; 3]>,
    edges: Vec<[usize; 2]>,
    edge_faces: Vec<Vec<usize>>,
    source_vertices: Vec<usize>,
    source_faces: Vec<NativeFaceSource>,
    // 拾取和属性仍按真实三角执行，编辑工具按多边面访问同一份连续三角表。
    face_offsets: Vec<usize>,
    triangle_faces: Vec<usize>,
    editing: Arc<MeshEditingData>,
}

/// 每个组成三角的原图元身份。角索引用于恢复 UV、法线、蒙皮和形态数据。
#[derive(Clone, Copy)]
pub(super) struct NativeFaceSource {
    pub primitive: usize,
    /// 原图元内三角序号。退化三角不进入视口选区，不能用工作面序号反推源索引。
    pub triangle: usize,
    pub corners: [usize; 3],
}

impl Topology {
    fn edges(&self) -> &[[usize; 2]] {
        match self { Self::Scene(scene) => scene.geometry.edges(), Self::Native(native) => &native.edges }
    }
    fn faces(&self) -> &[MeshFace] {
        match self { Self::Scene(scene) => scene.geometry.faces(), Self::Native(native) => &native.faces }
    }
    fn face_triangles(&self, face: usize) -> Option<&[[usize; 3]]> {
        match self {
            Self::Scene(scene) => scene.geometry.face_triangles(face),
            Self::Native(native) => native.triangles.get(native.range(face)?),
        }
    }
}

fn point_ray_depth(point: DVec3, ray: Ray3d) -> (f64, f64) {
    let direction = ray.direction.as_dvec3();
    let distance = (point - ray.origin.as_dvec3()).dot(direction) / direction.length_squared();
    // 世界标记由 f32 投影，局部射线使用 f64；只容忍原有世界坐标的舍入误差。
    let epsilon = 0.00005 + distance.abs().max(point.abs().max_element()) * f64::from(f32::EPSILON) * 2.0;
    (distance, epsilon)
}

pub(super) fn world_mesh(record: &ScenePlacementRecord) -> Option<WorldMesh> {
    world_mesh_in(record, None)
}

/// 源文件节点采用冻结的完整世界矩阵；场景摆放沿用自身精度与坐标表示。
pub(super) fn world_mesh_in(record: &ScenePlacementRecord, world_override: Option<Mat4>) -> Option<WorldMesh> {
    let geometry = record.asset_target.editable_geometry()?;
    let translation = Vec3::from_array(record.translation);
    let scale = Vec3::from_array(record.scale);
    let rotation = placement_rotation(record);
    let space = AuthorAffine::new(record, world_override).ok()?;
    let vertices: Vec<_> = geometry.vertices().iter().map(|point| {
        let local = Vec3::from_array(point.map(|value| value as f32 * 0.0005));
        world_override.map_or_else(|| translation + rotation * (local * scale), |world| world.transform_point3(local))
    }).collect();
    if vertices.iter().any(|point| !point.is_finite()) {
        return None;
    }

    Some(WorldMesh::new(vertices, Topology::Scene(SceneTopology {
        source: record.asset_target.clone(), geometry, translation, rotation, scale, space, world_override,
    })))
}

/// 原生图元只适配数据和空间变换；拾取、选区及工具始终走场景的同一套工作台。
/// 调用者需在后台冻结图元，且按 source_vertices 映射将编辑顶点路由回原图元。
#[cfg(any(test, feature = "validation"))]
pub(super) fn native_world_mesh(primitives: &[(Vec<Vec3>, Vec<u32>)], world: Mat4) -> Result<WorldMesh, String> {
    native_edit_mesh(primitives, None, world, Default::default())
}

#[cfg(test)]
pub(super) fn native_world_mesh_morphed(primitives: &[(Vec<Vec3>, Vec<u32>)],
    offsets: Option<&[Option<Vec<Vec3>>]>, world: Mat4) -> Result<WorldMesh, String> {
    native_edit_mesh(primitives, offsets, world, Default::default())
}

/// 静置形态只改变显示与拾取坐标；源角仍按基础 POSITION 路由回原图元。
pub(super) fn native_edit_mesh(primitives: &[(Vec<Vec3>, Vec<u32>)],
    offsets: Option<&[Option<Vec<Vec3>>]>, world: Mat4, editing: Arc<MeshEditingData>) -> Result<WorldMesh, String> {
    if offsets.is_some() {
        build_native_world_mesh(primitives, offsets, world, editing, |base, displayed| (point_key(base), point_key(displayed)))
    } else {
        build_native_world_mesh(primitives, None, world, editing, |base, _| point_key(base))
    }
}

pub(super) fn point_key(point: Vec3) -> [u32; 3] {
    point.to_array().map(|value| if value == 0.0 { 0 } else { value.to_bits() })
}

fn build_native_world_mesh<K: Copy + Eq + Ord + std::hash::Hash>(
    primitives: &[(Vec<Vec3>, Vec<u32>)], offsets: Option<&[Option<Vec<Vec3>>]>, world: Mat4,
    editing: Arc<MeshEditingData>, key: impl Fn(Vec3, Vec3) -> K,
) -> Result<WorldMesh, String> {
    if !world.is_finite() { return Err("网格节点的世界变换无效".into()); }
    if offsets.is_some_and(|offsets| offsets.len() != primitives.len()) {
        return Err("静置形态的图元数量不一致".into());
    }
    let mut source_points = Vec::new();
    let mut displayed_points = offsets.map(|_| Vec::new());
    let mut source_triangles = Vec::new();
    for (primitive, (positions, indices)) in primitives.iter().enumerate() {
        let base = source_points.len();
        let end = base.checked_add(positions.len()).ok_or("网格顶点数量超出可编辑范围")?;
        if end > u32::MAX as usize || !indices.len().is_multiple_of(3) {
            return Err("原生网格顶点数量或三角索引无效".into());
        }
        if positions.iter().any(|point| !point.is_finite()) { return Err("原生网格包含无效坐标".into()); }
        source_points.extend_from_slice(positions);
        if let Some(displayed) = displayed_points.as_mut() {
            let offsets = offsets.and_then(|offsets| offsets[primitive].as_deref());
            if offsets.is_some_and(|offsets| offsets.len() != positions.len()) {
                return Err("静置形态的顶点数量不一致".into());
            }
            for (index, &point) in positions.iter().enumerate() {
                let point = point + offsets.map_or(Vec3::ZERO, |offsets| offsets[index]);
                if !point.is_finite() { return Err("静置形态包含无效坐标".into()); }
                displayed.push(point);
            }
        }
        for (triangle_index, triangle) in indices.chunks_exact(3).enumerate() {
            if triangle.iter().any(|&index| index as usize >= positions.len()) {
                return Err("原生网格三角索引超出图元顶点范围".into());
            }
            let triangle = [base + triangle[0] as usize, base + triangle[1] as usize, base + triangle[2] as usize];
            // 零面积索引是合法的渲染输入，但没有可编辑的面或边。
            if triangle[0] == triangle[1] || triangle[1] == triangle[2] || triangle[2] == triangle[0] { continue; }
            let [a, b, c] = triangle.map(|index| displayed_points.as_ref()
                .map_or(source_points[index], |points| points[index]).as_dvec3());
            if (b - a).cross(c - a) == DVec3::ZERO { continue; }
            source_triangles.push((triangle, NativeFaceSource { primitive, triangle: triangle_index,
                corners: [triangle[0] - base, triangle[1] - base, triangle[2] - base] }));
        }
    }
    // 两侧基础位置和静置画面都相同时才能焊接；形态把接缝拉开后必须保留独立点。
    type CornerEdge = (usize, usize, usize, bool);
    let mut coincident = HashMap::<[K; 2], Vec<CornerEdge>>::new();
    for (face, (triangle, _)) in source_triangles.iter().enumerate() {
        for [a, b] in [[triangle[0], triangle[1]], [triangle[1], triangle[2]], [triangle[2], triangle[0]]] {
            let key_at = |index| key(source_points[index], displayed_points.as_ref()
                .map_or(source_points[index], |points| points[index]));
            let (ka, kb) = (key_at(a), key_at(b));
            if ka == kb { continue; }
            let forward = ka < kb;
            coincident.entry(if forward { [ka, kb] } else { [kb, ka] }).or_default()
                .push((face, a, b, forward));
        }
    }
    let mut shared_faces = HashMap::<[usize; 2], usize>::new();
    for edges in coincident.values() {
        if let [(a, _, _, da), (b, _, _, db)] = edges.as_slice() {
            if a != b && da != db {
                *shared_faces.entry([(*a).min(*b), (*a).max(*b)]).or_default() += 1;
            }
        }
    }
    let mut parents: Vec<_> = (0..source_points.len()).collect();
    fn root(parents: &mut [usize], mut vertex: usize) -> usize {
        while parents[vertex] != vertex {
            parents[vertex] = parents[parents[vertex]];
            vertex = parents[vertex];
        }
        vertex
    }
    for edges in coincident.values() {
        if let [(a, a0, a1, da), (b, b0, b1, db)] = edges.as_slice() {
            if a == b || da == db || shared_faces[&[(*a).min(*b), (*a).max(*b)]] != 1 { continue; }
            for (left, right) in [(*a0, *b1), (*a1, *b0)] {
                let left = root(&mut parents, left);
                let right = root(&mut parents, right);
                parents[right] = left;
            }
        }
    }
    let mut vertices = Vec::new();
    let mut root_to_vertex = HashMap::<usize, usize>::new();
    let mut source_vertices = Vec::with_capacity(source_points.len());
    for (source_index, &point) in source_points.iter().enumerate() {
        let representative = root(&mut parents, source_index);
        let vertex = *root_to_vertex.entry(representative).or_insert_with(|| {
            let index = vertices.len();
            let displayed = displayed_points.as_ref().map_or(point, |points| points[source_index]);
            vertices.push(world.transform_point3(displayed));
            index
        });
        source_vertices.push(vertex);
    }
    if vertices.iter().any(|point| !point.is_finite()) { return Err("网格世界坐标无效".into()); }
    let mut native = NativeTopology::empty(source_vertices, editing.clone());
    let mut edges = HashMap::new();
    for (source, origin) in source_triangles {
        let triangle = source.map(|vertex| native.source_vertices[vertex]);
        if triangle[0] == triangle[1] || triangle[1] == triangle[2] || triangle[2] == triangle[0] { continue; }
        if editing.faces.is_empty() {
            native.push_face(&triangle, [(triangle, origin)], &mut edges)?;
        } else {
            // 有分组时只收集真实角。等边界确定后再构造一次邻接及空间索引。
            native.triangles.push(triangle);
            native.source_faces.push(origin);
        }
    }
    if !editing.faces.is_empty() { native = native.grouped(editing)?; }
    Ok(WorldMesh::new(vertices, Topology::Native(native)))
}

impl WorldMesh {
    /// 图元拼接后的每个源顶点所对应的工作台几何点，源属性仍逐角保存。
    pub fn source_vertices(&self) -> Option<&[usize]> {
        match &self.topology { Topology::Native(native) => Some(&native.source_vertices), Topology::Scene(_) => None }
    }

    pub fn source_faces(&self) -> Option<&[NativeFaceSource]> {
        match &self.topology { Topology::Native(native) => Some(&native.source_faces), Topology::Scene(_) => None }
    }

    fn new(vertices: Vec<Vec3>, topology: Topology) -> Self {
        let edges = topology.edges();
        let faces = topology.faces();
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

    pub fn matches_record_in(&self, record: &ScenePlacementRecord, world: Option<Mat4>) -> bool {
        let Topology::Scene(SceneTopology { source, geometry, translation, rotation, scale, world_override, .. }) = &self.topology else {
            return false;
        };
        *world_override == world && translation.to_array() == record.translation
            && *rotation == placement_rotation(record)
            && scale.to_array() == record.scale
            && match &record.asset_target {
                ScenePlacementAssetTarget::EditableMesh { geometry: authored, .. } => geometry.same_storage(authored),
                authored => source == authored,
            }
    }

    pub fn edges(&self) -> &[[usize; 2]] {
        self.topology.edges()
    }

    pub fn faces(&self) -> &[MeshFace] {
        self.topology.faces()
    }

    /// 滑移、质量检查按实际渲染三角形验证，尤其要保留非平面四边面的原始对角线。
    pub fn face_triangles(&self, face: usize) -> Option<&[[usize; 3]]> {
        self.topology.face_triangles(face)
    }

    /// 朝向以局部坐标为准，实例负缩放不属于源网格翻面。
    pub fn recipe_points(&self) -> Option<&[[i32; 3]]> {
        match &self.topology { Topology::Scene(s) => Some(s.geometry.vertices()), Topology::Native(_) => None }
    }

    pub fn edge_faces(&self, edge: usize) -> impl Iterator<Item = usize> {
        let faces: &[usize] = match &self.topology {
            Topology::Scene(scene) => scene.geometry.edge_faces().get(edge).map_or(&[], |faces| faces.as_slice()),
            Topology::Native(native) => native.edge_faces.get(edge).map_or(&[], Vec::as_slice),
        };
        faces.iter().copied().filter(|&face| face != usize::MAX)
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
    fn nearest_triangle_within(&self, origin: DVec3, direction: DVec3, max_distance: f64) -> Option<(usize, f64)> {
        match &self.topology {
            Topology::Scene(SceneTopology { geometry, space, .. }) => {
                // 射线逆变换后方向保留尺度，交距参数继续以世界米计，非均匀缩放也可比较遮挡。
                let origin = space.local_point(origin);
                let direction = space.local_vector(direction);
                geometry.nearest_triangle(origin, direction, max_distance)
            }
            Topology::Native(native) => {
                let mut nearest: Option<(usize, f64)> = None;
                let mut triangle = |face: usize| {
                    let [a, b, c] = native.triangles[face].map(|vertex| self.vertices[vertex].as_dvec3());
                    let ab = b - a;
                    let ac = c - a;
                    let cross = direction.cross(ac);
                    let determinant = ab.dot(cross);
                    if determinant == 0.0 { return; }
                    let offset = origin - a;
                    let u = offset.dot(cross) / determinant;
                    let normal = offset.cross(ab);
                    let v = direction.dot(normal) / determinant;
                    let distance = ac.dot(normal) / determinant;
                    if u >= -1e-12 && v >= -1e-12 && u + v <= 1.0 + 1e-12
                        && distance >= 0.0 && distance <= max_distance
                        && nearest.is_none_or(|(best_face, best)| (distance, face) < (best, best_face)) {
                        nearest = Some((face, distance));
                    }
                };
                let mut test = |face: usize| {
                    for t in native.face_offsets[face]..native.face_offsets[face+1] { triangle(t); }
                };
                if let Some(index) = &self.screen[2] {
                    index.visit_ray(origin, direction, max_distance, &mut test);
                } else {
                    (0..native.faces.len()).for_each(test);
                }
                nearest
            }
        }
    }
    fn nearest_face_within(&self, origin: DVec3, direction: DVec3, max_distance: f64) -> Option<(usize, f64)> {
        let (triangle, distance) = self.nearest_triangle_within(origin, direction, max_distance)?;
        Some((self.triangle_face(triangle)?, distance))
    }
    pub fn nearest_triangle(&self, ray: Ray3d) -> Option<(usize, f32)> {
        self.nearest_triangle_within(ray.origin.as_dvec3(), ray.direction.as_dvec3(), f64::INFINITY)
            .map(|(t, distance)| (t, distance as f32))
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
            self.topology.face_triangles(index)?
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
        let t = first + (last - first) * along;
        let point = match &self.topology {
            Topology::Scene(SceneTopology { geometry, space, .. }) => {
                let [start, end] = indices.map(|i| DVec3::from_array(geometry.vertices()[i].map(f64::from)));
                space.point(start.lerp(end, t))
            }
            Topology::Native(_) => self.vertices[indices[0]].as_dvec3().lerp(self.vertices[indices[1]].as_dvec3(), t),
        };
        Some((point, cursor))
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
    pub(super) fn visit_candidates(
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

#[cfg(test)]
mod native_tests {
    use super::*;

    #[test]
    fn author_mesh_picks_the_displayed_face_under_mirror_and_parent_shear() {
        let record: ScenePlacementRecord = serde_json::from_value(serde_json::json!({
            "id":"affine-pick", "asset_path":"", "asset_target":ScenePlacementAssetTarget::DEFAULT_CUBOID,
            "translation":[3,2,-4], "yaw_degrees":37, "scale":[1.2,2.1,0.7]
        })).unwrap();
        let world = Mat4::from_scale_rotation_translation(
            Vec3::new(-2.0, 3.0, 0.8), Quat::from_rotation_y(0.43), Vec3::new(8.0, -5.0, 2.0),
        ) * Mat4::from_scale_rotation_translation(
            Vec3::new(1.0, 0.6, 1.7), Quat::from_rotation_z(0.71), Vec3::new(0.5, 1.0, -0.8),
        );
        let mesh = world_mesh_in(&record, Some(world)).unwrap();
        let geometry = record.asset_target.editable_geometry().unwrap();
        for (point, &local) in mesh.vertices.iter().zip(geometry.vertices()) {
            let expected = world.transform_point3(Vec3::from_array(local.map(|v| v as f32 * 0.0005)));
            assert!(point.distance(expected) < 1e-5);
        }
        let indices = mesh.faces()[0].indices();
        let a = mesh.vertices[indices[0] as usize];
        let b = mesh.vertices[indices[1] as usize];
        let c = mesh.vertices[indices[2] as usize];
        let center = (a + b + c) / 3.0;
        let normal = (b - a).cross(c - a).normalize();
        let ray = Ray3d::new(center + normal * 0.01, Dir3::new(-normal).unwrap());
        let (face, distance) = mesh.nearest_face(ray).unwrap();
        assert_eq!(face, 0);
        assert!((distance - 0.01).abs() < 0.0001);
        assert!(mesh.matches_record_in(&record, Some(world)));
        assert!(!mesh.matches_record_in(&record, None));
    }

    #[test]
    fn split_corners_share_only_an_unambiguous_edge_and_keep_source_identities() {
        let p = |x, y| Vec3::new(x, y, 0.000_123);
        let primitives = vec![
            (vec![p(-1.0, -1.0), p(1.0, -1.0), p(-1.0, 1.0)], vec![0, 1, 2]),
            (vec![p(1.0, -1.0), p(1.0, 1.0), p(-1.0, 1.0)], vec![0, 1, 2]),
        ];
        let mesh = native_world_mesh(&primitives, Mat4::IDENTITY).unwrap();
        let source = mesh.source_vertices().unwrap();
        assert_eq!(mesh.vertices.len(), 4);
        assert_eq!(source.len(), 6);
        assert_eq!(source[1], source[3]);
        assert_eq!(source[2], source[5]);
        assert_eq!(mesh.vertices[source[0]].z, 0.000_123, "原生浮点精度不得量化为场景半毫米");
        let shared = mesh.edges().iter().position(|edge| edge.contains(&source[1]) && edge.contains(&source[2])).unwrap();
        assert_eq!(mesh.edge_faces(shared).collect::<Vec<_>>(), vec![0, 1]);
        let ray = Ray3d::new(Vec3::new(-0.5, -0.5, 1.0), Dir3::NEG_Z);
        assert_eq!(mesh.nearest_face(ray).map(|hit| hit.0), Some(0));
    }

    #[test]
    fn coincident_points_and_overlapping_faces_do_not_imply_connectivity() {
        let a = Vec3::ZERO;
        let b = Vec3::X;
        let c = Vec3::Y;
        let mesh = native_world_mesh(&[
            (vec![a, b, c], vec![0, 1, 2]),
            (vec![a, c, b], vec![0, 1, 2]),
            (vec![a, -b, -c], vec![0, 1, 2]),
        ], Mat4::IDENTITY).unwrap();
        let source = mesh.source_vertices().unwrap();
        assert_eq!(mesh.vertices.len(), 9);
        assert_ne!(source[0], source[3]);
        assert_ne!(source[0], source[6]);
    }

    #[test]
    fn large_native_mesh_uses_the_common_index_for_precise_ray_hits() {
        let mut positions = Vec::new();
        let mut indices = Vec::new();
        for x in 0..100_u32 {
            let base = positions.len() as u32;
            let x = x as f32 * 3.0;
            positions.extend([Vec3::new(x, 0.0, 0.0), Vec3::new(x + 1.0, 0.0, 0.0), Vec3::new(x, 1.0, 0.0)]);
            indices.extend([base, base + 1, base + 2]);
        }
        let mesh = native_world_mesh(&[(positions, indices)], Mat4::IDENTITY).unwrap();
        let ray = Ray3d::new(Vec3::new(42.0 * 3.0 + 0.25, 0.25, 2.0), Dir3::NEG_Z);
        assert_eq!(mesh.nearest_face(ray), Some((42, 2.0)));
        assert!(mesh.nearest_face_within(ray.origin.as_dvec3(), ray.direction.as_dvec3(), 1.5).is_none());
    }

    #[test]
    fn malformed_native_indices_are_rejected_without_constructing_a_partial_mesh() {
        assert!(native_world_mesh(&[(vec![Vec3::ZERO; 3], vec![0, 1, 3])], Mat4::IDENTITY).is_err());
        assert!(native_world_mesh(&[(vec![Vec3::ZERO; 3], vec![0, 1])], Mat4::IDENTITY).is_err());
        assert!(native_world_mesh(&[(vec![Vec3::NAN; 3], vec![0, 1, 2])], Mat4::IDENTITY).is_err());
    }
}
