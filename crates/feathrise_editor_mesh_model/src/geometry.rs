//! 所有编辑入口共用浮点顶点、图元角、多边面和同一份拾取索引。

mod spatial;
mod polygons;
pub mod uv; // UV 诊断复用同一包围盒索引，面号与三维工作网格严格一致。

use self::spatial::{Bounds, ScreenIndex};
use super::{check_cancel, selection::MeshSelection, MeshElementKind};
#[cfg(any(test, feature = "test-support", feature = "validation"))]
pub use fixtures::world_mesh;
#[cfg(any(test, feature = "test-support"))]
pub use fixtures::{native_world_mesh, native_world_mesh_morphed};
use feathrise_editor_animation_model::gizmo::GizmoCamera;
use bevy::{math::DVec3, prelude::*};
use feathrise_editor_animation_model::data::MeshEditingData;
use feathrise_scene_content::{MeshFace, ScenePlacementRecord};
#[cfg(test)]
use feathrise_scene_content::ScenePlacementAssetTarget;
use std::{collections::HashMap, sync::{Arc, atomic::{AtomicBool, Ordering}}};

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    pub static TRIANGLE_TESTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    // 在指定三角处模拟取消，避免回归依赖调度时机或硬件速度。值为零时不注入。
    pub static CANCEL_AT_TRIANGLE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub struct WorldMesh {
    pub vertices: Vec<Vec3>,
    topology: NativeTopology,
    screen: [Option<ScreenIndex>; 3],
}

/// 共用经过相机裁剪的真实命中。选面和雕刻映射到多边面，绘制仍按组成三角插值。
pub struct SurfaceHit {
    pub triangle: usize,
    pub ray: Ray3d,
    distance: f32,
}

impl SurfaceHit {
    pub fn point(&self) -> Vec3 { self.ray.get_point(self.distance) }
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
pub struct NativeFaceSource {
    pub primitive: usize,
    /// 原图元内三角序号。退化三角不进入视口选区，不能用工作面序号反推源索引。
    pub triangle: usize,
    pub corners: [usize; 3],
}

fn point_ray_depth(point: DVec3, ray: Ray3d) -> (f64, f64) {
    let direction = ray.direction.as_dvec3();
    let distance = (point - ray.origin.as_dvec3()).dot(direction) / direction.length_squared();
    // 世界标记由 f32 投影，局部射线使用 f64；只容忍原有世界坐标的舍入误差。
    let epsilon = 0.00005 + distance.abs().max(point.abs().max_element()) * f64::from(f32::EPSILON) * 2.0;
    (distance, epsilon)
}

/// 几何测试及验收起始数据。这里只组装输入，不为夹具另建拓扑、选择或拾取算法。
#[cfg(any(test, feature = "test-support", feature = "validation"))]
mod fixtures {
    use super::{Mat4, ScenePlacementRecord, Vec3, WorldMesh, native_edit_mesh, record_parts};

    pub fn world_mesh(record: &ScenePlacementRecord) -> Option<WorldMesh> {
        let world = Mat4::from_scale_rotation_translation(
            Vec3::from_array(record.scale), record.rotation(), Vec3::from_array(record.translation));
        let (parts, editing) = record_parts(record)?;
        native_edit_mesh(&parts, None, world, editing).ok()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn native_world_mesh(
        parts: &[(Vec<Vec3>, Vec<u32>)], world: Mat4,
    ) -> Result<WorldMesh, String> {
        native_edit_mesh(parts, None, world, Default::default())
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn native_world_mesh_morphed(
        parts: &[(Vec<Vec3>, Vec<u32>)], offsets: Option<&[Option<Vec<Vec3>>]>, world: Mat4,
    ) -> Result<WorldMesh, String> {
        native_edit_mesh(parts, offsets, world, Default::default())
    }
}

/// 空气墙从领域记录导入一次。每个面角保留原三角编号，与 GLB 使用相同的工作拓扑。
pub fn record_parts(record: &ScenePlacementRecord) -> Option<(Vec<(Vec<Vec3>, Vec<u32>)>, Arc<MeshEditingData>)> {
    let geometry = record.asset_target.editable_geometry()?;
    let positions = geometry.vertices().iter().map(|point| Vec3::from_array(point.map(|v| v as f32 * 0.0005))).collect();
    let mut indices = Vec::new();
    let mut editing = MeshEditingData::default();
    for (i, face) in geometry.faces().iter().enumerate() {
        let start = indices.len();
        for triangle in geometry.face_triangles(i)? {
            indices.extend(triangle.map(|v| v as u32));
        }
        if face.indices().len() > 3 {
            let boundary = face.indices().iter().map(|v| indices[start..].iter().position(|id| id == v)
                .map(|i| start+i)).collect::<Option<_>>()?;
            editing.faces.push(feathrise_editor_animation_model::data::EditFace {
                primitive: 0, triangles: (start/3..indices.len()/3).collect(), boundary,
            });
        }
    }
    Some((vec![(positions, indices)], Arc::new(editing)))
}

/// 空气墙的持久化单位为半毫米；编辑和拓扑运算始终保留浮点坐标。
fn boundary_point(p: Vec3) -> [i32; 3] { (p * 2000.).to_array().map(|v| v.round() as i32) }

/// 位置编辑沿用原面表，拓扑工具传入新的工作网格。量化后未发生变化时，
/// 保留原来的长方体等参数化配方，避免空操作产生可编辑网格和历史记录。
pub fn write_boundary(
    before: &ScenePlacementRecord, positions: impl Iterator<Item = Vec3>, topology: Option<&WorldMesh>,
) -> Result<ScenePlacementRecord, String> {
    let geometry = before.asset_target.editable_geometry().ok_or("缺少边界几何")?;
    let next = if let Some(mesh) = topology {
        let next = boundary_geometry(mesh, positions)?;
        if next == geometry { return Ok(before.clone()); }
        next
    } else {
        let vertices = positions.map(boundary_point).collect::<Vec<_>>();
        if vertices == geometry.vertices() { return Ok(before.clone()); }
        geometry.with_vertices(vertices)?
    };
    let mut record = before.clone();
    record.asset_target = before.asset_target.with_editable_geometry(next)?;
    Ok(record)
}

fn boundary_geometry(mesh: &WorldMesh, positions: impl Iterator<Item = Vec3>)
    -> Result<feathrise_scene_content::EditableMeshGeometry, String> {
    let mut vertices = vec![[0; 3]; mesh.vertices.len()];
    for (&id, point) in mesh.source_vertices().iter().zip(positions) {
        vertices[id] = boundary_point(point);
    }
    let faces = mesh.faces().to_vec();
    use feathrise_scene_content::EditableMeshGeometry;
    if mesh.edges().len()*2 == faces.iter().map(|f| f.indices().len()).sum::<usize>() {
        EditableMeshGeometry::from_owned_parts(vertices, faces)
    } else {
        EditableMeshGeometry::from_open_surface(vertices, faces)
    }
}

/// 原生图元只适配数据和空间变换；拾取、选区及工具始终走场景的同一套工作台。
/// 调用者需在后台冻结图元，且按 source_vertices 映射将编辑顶点路由回原图元。
/// 静置形态只改变显示与拾取坐标；源角仍按基础 POSITION 路由回原图元。
#[cfg(any(test, feature = "test-support", feature = "validation"))]
pub fn native_edit_mesh(primitives: &[(Vec<Vec3>, Vec<u32>)],
    offsets: Option<&[Option<Vec<Vec3>>]>, world: Mat4, editing: Arc<MeshEditingData>) -> Result<WorldMesh, String> {
    native_edit_mesh_checked(primitives, offsets, world, editing, &AtomicBool::new(false))
}

pub fn native_edit_mesh_checked(primitives: &[(Vec<Vec3>, Vec<u32>)],
    offsets: Option<&[Option<Vec<Vec3>>]>, world: Mat4, editing: Arc<MeshEditingData>, cancel: &AtomicBool)
    -> Result<WorldMesh, String> {
    check_cancel(cancel)?;
    if offsets.is_some() {
        build_native_world_mesh(primitives, offsets, world, editing, cancel, |base, displayed| (point_key(base), point_key(displayed)))
    } else {
        build_native_world_mesh(primitives, None, world, editing, cancel, |base, _| point_key(base))
    }
}

pub fn point_key(point: Vec3) -> [u32; 3] {
    point.to_array().map(|value| if value == 0.0 { 0 } else { value.to_bits() })
}

fn build_native_world_mesh<K: Copy + Eq + Ord + std::hash::Hash>(
    primitives: &[(Vec<Vec3>, Vec<u32>)], offsets: Option<&[Option<Vec<Vec3>>]>, world: Mat4,
    editing: Arc<MeshEditingData>, cancel: &AtomicBool, key: impl Fn(Vec3, Vec3) -> K,
) -> Result<WorldMesh, String> {
    if !world.is_finite() { return Err("网格节点的世界变换无效".into()); }
    if offsets.is_some_and(|offsets| offsets.len() != primitives.len()) {
        return Err("静置形态的图元数量不一致".into());
    }
    let mut source_points = Vec::new();
    let mut displayed_points = offsets.map(|_| Vec::new());
    let mut source_triangles = Vec::new();
    for (primitive, (positions, indices)) in primitives.iter().enumerate() {
        check_cancel(cancel)?;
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
                check_cancel(cancel)?;
                let point = point + offsets.map_or(Vec3::ZERO, |offsets| offsets[index]);
                if !point.is_finite() { return Err("静置形态包含无效坐标".into()); }
                displayed.push(point);
            }
        }
        for (triangle_index, triangle) in indices.chunks_exact(3).enumerate() {
            check_cancel(cancel)?;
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
        check_cancel(cancel)?;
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
        check_cancel(cancel)?;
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
        check_cancel(cancel)?;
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
        check_cancel(cancel)?;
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
        check_cancel(cancel)?;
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
    if !editing.faces.is_empty() { native = native.grouped(editing, cancel)?; }
    WorldMesh::new(vertices, native, cancel)
}

impl WorldMesh {
    /// 图元拼接后的每个源顶点所对应的工作台几何点，源属性仍逐角保存。
    pub fn source_vertices(&self) -> &[usize] {
        &self.topology.source_vertices
    }

    pub fn source_faces(&self) -> &[NativeFaceSource] {
        &self.topology.source_faces
    }

    fn new(vertices: Vec<Vec3>, topology: NativeTopology, cancel: &AtomicBool) -> Result<Self, String> {
        let edges = &topology.edges;
        let faces = &topology.faces;
        // 候选索引随冻结的几何构建一次，所有来源复用实际视口的点选和框选。
        let screen = [
            ScreenIndex::new(vertices.len(), cancel, |i| Bounds::point(vertices[i]))?,
            ScreenIndex::new(edges.len(), cancel, |i| {
                let [a, b] = edges[i];
                Bounds::point(vertices[a]).include(vertices[b])
            })?,
            ScreenIndex::new(faces.len(), cancel, |i| {
                let face = faces[i].indices();
                face.iter().fold(Bounds::point(vertices[face[0] as usize]), |bounds, &v| {
                    bounds.include(vertices[v as usize])
                })
            })?,
        ];
        Ok(Self { vertices, topology, screen })
    }

    pub fn edges(&self) -> &[[usize; 2]] {
        &self.topology.edges
    }

    pub fn faces(&self) -> &[MeshFace] {
        &self.topology.faces
    }

    /// 滑移、质量检查按实际渲染三角形验证，尤其要保留非平面四边面的原始对角线。
    pub fn face_triangles(&self, face: usize) -> Option<&[[usize; 3]]> {
        self.topology.triangles.get(self.topology.range(face)?)
    }

    pub fn edge_faces(&self, edge: usize) -> impl Iterator<Item = usize> {
        let faces = self.topology.edge_faces.get(edge).map_or(&[][..], Vec::as_slice);
        faces.iter().copied().filter(|&face| face != usize::MAX)
    }
    /// 点选和框选的每个候选都可能发出遮挡射线。同三个共享点可以被任意多个三角引用，
    /// 同步预算须同时约束候选数及实际三角面角数，不能仅按去重后的顶点或边计费。
    pub fn immediate_pick(&self, kind: MeshElementKind) -> bool {
        use crate::IMMEDIATE_VERTICES;
        self.count(kind) <= IMMEDIATE_VERTICES && self.topology.triangles.len() <= IMMEDIATE_VERTICES / 3
    }

    /// 沿用现有 64 顶点同步预算，按实际读取的边界角计费；单击一个高编号元素仍是局部计算。
    pub fn local_selection(&self, kind: MeshElementKind, indices: impl Iterator<Item = usize>) -> bool {
        let mut remaining = crate::IMMEDIATE_VERTICES;
        for index in indices {
            let count = match kind {
                MeshElementKind::Vertex => 1,
                MeshElementKind::Edge => 2,
                MeshElementKind::Face => self.faces().get(index).map_or(1, |face| face.indices().len()),
            };
            let Some(left) = remaining.checked_sub(count) else { return false; };
            remaining = left;
        }
        true
    }

    pub fn count(&self, kind: MeshElementKind) -> usize {
        match kind {
            MeshElementKind::Vertex => self.vertices.len(),
            MeshElementKind::Edge => self.edges().len(),
            MeshElementKind::Face => self.faces().len(),
        }
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn all(&self, kind: MeshElementKind) -> MeshSelection {
        MeshSelection::all(self.count(kind))
    }

    fn for_each_element_vertex(&self, kind: MeshElementKind, index: usize, f: impl FnMut(usize)) {
        match kind {
            MeshElementKind::Vertex => std::iter::once(index).for_each(f),
            MeshElementKind::Edge => self.edges()[index].into_iter().for_each(f),
            MeshElementKind::Face => self.faces()[index].indices().iter().map(|&v| v as usize).for_each(f),
        }
    }
    pub fn selected_vertices(&self, kind: MeshElementKind, selected: &MeshSelection) -> MeshSelection {
        self.selected_vertices_checked(kind, selected, &AtomicBool::new(false)).expect("即时顶点映射没有取消来源")
    }

    pub fn selected_vertices_checked(&self, kind: MeshElementKind, selected: &MeshSelection, cancel: &AtomicBool)
        -> Result<MeshSelection, String> {
        check_cancel(cancel)?;
        let count = self.count(kind);
        if selected.is_empty() || kind == MeshElementKind::Vertex && selected.fits(count) {
            return Ok(selected.clone());
        }
        let mut vertices = MeshSelection::default();
        for index in selected.iter().take_while(|&i| i < count) {
            check_cancel(cancel)?;
            self.for_each_element_vertex(kind, index, |vertex| vertices.insert(vertex));
        }
        Ok(vertices)
    }

    pub fn convert_selection(&self, old: MeshElementKind, new: MeshElementKind,
        selected: &MeshSelection, cancel: &AtomicBool) -> Result<MeshSelection, String> {
        check_cancel(cancel)?;
        // 重按当前模式必须保留原元素。把两条对边还原为四个顶点再投影，会意外加入另一对边。
        if old == new || selected.is_empty() { return Ok(selected.clone()); }
        let vertices = self.selected_vertices_checked(old, selected, cancel)?;
        if new == MeshElementKind::Vertex || vertices.is_empty() { return Ok(vertices); }
        let mut result = MeshSelection::default();
        for index in 0..self.count(new) {
            check_cancel(cancel)?;
            let mut complete = true;
            self.for_each_element_vertex(new, index, |v| complete &= vertices.contains(v));
            if complete { result.insert(index); }
        }
        Ok(result)
    }
    fn trace(&self, origin: DVec3, direction: DVec3, max_distance: f64, occlusion: bool,
        cancel: Option<&AtomicBool>) -> Option<(usize, f64)> {
        let native = &self.topology;
        let mut nearest: Option<(usize, f64)> = None;
        let mut triangle = |face: usize| {
            #[cfg(any(test, feature = "test-support"))]
            {
                TRIANGLE_TESTS.set(TRIANGLE_TESTS.get() + 1);
                if TRIANGLE_TESTS.get() == CANCEL_AT_TRIANGLE.get() && let Some(cancel) = cancel {
                    cancel.store(true, Ordering::Release);
                }
            }
            let [a, b, c] = native.triangles[face].map(|vertex| self.vertices[vertex].as_dvec3());
            let ab = b - a;
            let ac = c - a;
            let cross = direction.cross(ac);
            let determinant = ab.dot(cross);
            if determinant == 0.0 { return false; }
            let offset = origin - a;
            let u = offset.dot(cross) / determinant;
            let normal = offset.cross(ab);
            let v = direction.dot(normal) / determinant;
            let distance = ac.dot(normal) / determinant;
            if u >= -1e-12 && v >= -1e-12 && u + v <= 1.0 + 1e-12
                && distance >= 0.0 && distance <= max_distance
                && nearest.is_none_or(|(best_face, best)| (distance, face) < (best, best_face)) {
                nearest = Some((face, distance));
                // 与可见性判定的开区间保持一致，贴着深度容差边界时继续寻找真正的前景。
                if occlusion && distance < max_distance { return true; }
            }
            false
        };
        let mut test = |face: usize| {
            cancel.is_some_and(|flag| flag.load(Ordering::Relaxed))
                || (native.face_offsets[face]..native.face_offsets[face+1]).any(&mut triangle)
        };
        if let Some(index) = &self.screen[2] {
            index.visit_ray(origin, direction, max_distance, cancel, &mut test);
        } else {
            (0..native.faces.len()).any(test);
        }
        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) { None } else { nearest }
    }

    pub fn surface_hit(&self, camera: GizmoCamera, cursor: Vec2, mirror: Mat4,
        cancel: Option<&AtomicBool>) -> Option<SurfaceHit> {
        let mut ray = camera.ray(cursor)?;
        if mirror != Mat4::IDENTITY {
            ray = Ray3d::new(mirror.transform_point3(ray.origin),
                Dir3::new(mirror.transform_vector3(*ray.direction)).ok()?);
        }
        let (triangle, distance) = self.trace(ray.origin.as_dvec3(), ray.direction.as_dvec3(), f64::INFINITY, false, cancel)?;
        let hit = SurfaceHit { triangle, ray, distance: distance as f32 };
        // 只裁剪实际命中处，保留部分可见的面。镜像是自身的逆变换，原观察位置和落笔处都须在深度范围内。
        camera.project(hit.point())?;
        if mirror != Mat4::IDENTITY { camera.project(mirror.transform_point3(hit.point()))?; }
        Some(hit)
    }

    /// 几何测试用无限射线作裁剪负对照。正式视口只能通过 surface_hit 查询表面。
    #[cfg(any(test, feature = "test-support"))]
    pub fn nearest_triangle(&self, ray: Ray3d) -> Option<(usize, f32)> {
        self.trace(ray.origin.as_dvec3(), ray.direction.as_dvec3(), f64::INFINITY, false, None)
            .map(|(t, distance)| (t, distance as f32))
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn nearest_face(&self, ray: Ray3d) -> Option<(usize, f32)> {
        let (triangle, distance) = self.nearest_triangle(ray)?;
        Some((self.triangle_face(triangle)?, distance))
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn visible(&self, camera: GizmoCamera, point: Vec3) -> bool {
        self.visible_checked(camera, point, None)
    }
    pub fn visible_checked(&self, camera: GizmoCamera, point: Vec3, cancel: Option<&AtomicBool>) -> bool {
        camera.project(point).is_some_and(|screen| self.visible_at(camera, point.as_dvec3(), screen, cancel))
    }
    fn visible_at(&self, camera: GizmoCamera, point: DVec3, screen: Vec2, cancel: Option<&AtomicBool>) -> bool {
        let Some(ray) = camera.ray(screen) else {
            return false;
        };
        let (distance, epsilon) = point_ray_depth(point, ray);
        let limit = distance - epsilon;
        let direction = ray.direction.as_dvec3();
        // 保留观察方向和近面起点深度，由已知几何点锚定射线，避免投影往返将轮廓角移出前方包围盒。
        let origin = point - direction * distance;
        let visible = limit <= 0.0 || self.trace(origin, direction, limit, true, cancel).is_none_or(|(_, hit)| hit >= limit);
        visible && !cancel.is_some_and(|flag| flag.load(Ordering::Relaxed))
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
    #[cfg(any(test, feature = "test-support", feature = "validation"))]
    pub fn visible_representative(
        &self,
        kind: MeshElementKind,
        index: usize,
        camera: GizmoCamera,
    ) -> Option<Vec3> {
        self.visible_representative_checked(kind, index, camera, None)
    }

    /// 面标记与框选共用实际可见三角的重心；凹面均值可能落在面外。
    fn visible_representative_checked(&self, kind: MeshElementKind, index: usize, camera: GizmoCamera,
        cancel: Option<&AtomicBool>) -> Option<Vec3> {
        if kind == MeshElementKind::Face {
            self.face_triangles(index)?
                .iter()
                .map(|&[a, b, c]| (self.vertices[a] + self.vertices[b] + self.vertices[c]) / 3.0)
                .find(|&point| {
                    let Some(hit) = camera.project(point)
                        .and_then(|screen| self.surface_hit(camera, screen, Mat4::IDENTITY, cancel)) else {
                        return false;
                    };
                    let (distance, epsilon) = point_ray_depth(point.as_dvec3(), hit.ray);
                    // 标记必须能由正常点击命中同一处表面，侧朝视线的零面积三角不显示标记。
                    self.triangle_face(hit.triangle) == Some(index) && (f64::from(hit.distance) - distance).abs() <= epsilon
                })
        } else {
            let point = self.center(kind, index);
            self.visible_checked(camera, point, cancel).then_some(point)
        }
    }
    pub fn pick(&self, kind: MeshElementKind, camera: GizmoCamera, cursor: Vec2) -> Option<usize> {
        self.pick_checked(kind, camera, cursor, None)
    }
    pub fn pick_checked(&self, kind: MeshElementKind, camera: GizmoCamera, cursor: Vec2,
        cancel: Option<&AtomicBool>) -> Option<usize> {
        if !cursor.is_finite() {
            return None;
        }
        if kind == MeshElementKind::Face {
            let hit = self.surface_hit(camera, cursor, Mat4::IDENTITY, cancel)?;
            return self.triangle_face(hit.triangle);
        }
        let logical = camera.size * camera.inverse_scale;
        let pointer = cursor * logical;
        let radius = Vec2::splat(10.0) / logical;
        let mut nearest = None;
        self.visit_while(kind, camera, cursor - radius, cursor + radius, |index| {
            if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) { return false; }
            let candidate = match kind {
                MeshElementKind::Vertex => {
                    let point = self.vertices[index];
                    camera.project(point).map(|screen| (point.as_dvec3(), screen))
                }
                MeshElementKind::Edge => self.edge_pick_point(index, camera, logical, pointer),
                MeshElementKind::Face => unreachable!(),
            };
            let Some((point, screen)) = candidate else { return true; };
            let distance = pointer.distance(screen * logical);
            if distance <= 10.0
                && nearest.is_none_or(|(best_index, best)| (distance, index) < (best, best_index))
                && self.visible_at(camera, point, screen, cancel)
            {
                nearest = Some((index, distance));
            }
            true
        });
        nearest.map(|(i, _)| i)
    }
    fn edge_pick_point(
        &self,
        index: usize,
        camera: GizmoCamera,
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
        let point = self.vertices[indices[0]].as_dvec3().lerp(self.vertices[indices[1]].as_dvec3(), t);
        Some((point, cursor))
    }
    /// 框内点、边中点或可见面标记才被纳入；与绘制共用真实面片代表点。
    pub fn in_box(
        &self,
        kind: MeshElementKind,
        camera: GizmoCamera,
        start: Vec2,
        end: Vec2,
        cancel: &AtomicBool,
    ) -> Result<MeshSelection, String> {
        check_cancel(cancel)?;
        if !start.is_finite() || !end.is_finite() { return Ok(MeshSelection::default()); }
        let min = start.min(end);
        let max = start.max(end);
        let mut selection = MeshSelection::default();
        self.visit_while(kind, camera, min, max, |index| {
            if cancel.load(Ordering::Relaxed) { return false; }
            // 点/边先筛投影框再查遮挡；大网格的小框不为框外元素发射射线。
            let in_box = |screen: Vec2| screen.cmpge(min).all() && screen.cmple(max).all();
            let match_selection = if kind == MeshElementKind::Face {
                self.visible_representative_checked(kind, index, camera, Some(cancel))
                    .and_then(|point| camera.project(point)).is_some_and(in_box)
            } else {
                let point = self.center(kind, index);
                camera.project(point).is_some_and(|screen| {
                    in_box(screen) && self.visible_at(camera, point.as_dvec3(), screen, Some(cancel))
                })
            };
            if match_selection {
                selection.insert(index);
            }
            true
        });
        check_cancel(cancel)?;
        Ok(selection)
    }
    /// 框选或绘制取消时同时停止叶内测试和整棵树的遍历。
    pub fn visit_while(&self, kind: MeshElementKind, camera: GizmoCamera, min: Vec2, max: Vec2,
        callback: impl FnMut(usize) -> bool) {
        let index = match kind {
            MeshElementKind::Vertex => 0,
            MeshElementKind::Edge => 1,
            MeshElementKind::Face => 2,
        };
        if let Some(tree) = &self.screen[index] {
            tree.visit(camera, min, max, callback);
        } else {
            (0..self.count(kind)).all(callback);
        }
    }
}

pub fn primitive_vertices(mesh: &WorldMesh, primitives: &[(Vec<Vec3>, Vec<u32>)], primitive: usize,
    kind: MeshElementKind, selected: &MeshSelection) -> Result<Vec<usize>, String>
{
    let belongs = |face: usize| mesh.face_sources(face).is_some_and(|values| values.iter().all(|s| s.primitive == primitive));
    let outside = "请仅选择当前图元内的点、边或面";
    if kind == MeshElementKind::Face {
        // 面有明确的原三角角号，不能连带写入相邻面上同位置的 UV 拆点。
        let mut result = Vec::new();
        for face in selected.iter() {
            if !belongs(face) { return Err(outside.into()); }
            for source in mesh.face_sources(face).ok_or("图元面映射已失效")? { result.extend(source.corners); }
        }
        result.sort_unstable();
        result.dedup();
        return Ok(result);
    }
    if kind == MeshElementKind::Edge && !selected.iter().all(|edge| mesh.edge_faces(edge).any(belongs)) {
        return Err(outside.into());
    }
    // 共享点、边可以对应多个源角，限于选中的图元。其他图元由 GLB 写入器补零。
    let count = primitives.get(primitive).ok_or("所选图元已变化")?.0.len();
    let start: usize = primitives[..primitive].iter().map(|(positions, _)| positions.len()).sum();
    let indices = mesh.source_vertices().get(start..start + count).ok_or("图元顶点映射已失效")?;
    let vertices = mesh.selected_vertices(kind, selected);
    let mut covered = MeshSelection::default();
    let mut result = Vec::new();
    for (index, &vertex) in indices.iter().enumerate() {
        if vertices.contains(vertex) {
            covered.insert(vertex);
            result.push(index);
        }
    }
    if covered != vertices || result.is_empty() { return Err(outside.into()); }
    Ok(result)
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
        let (parts, editing) = record_parts(&record).unwrap();
        let mesh = native_edit_mesh(&parts, None, world, editing).unwrap();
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
        assert_ne!(mesh.vertices, world_mesh(&record).unwrap().vertices);
    }

    #[test]
    fn split_corners_share_only_an_unambiguous_edge_and_keep_source_identities() {
        let p = |x, y| Vec3::new(x, y, 0.000_123);
        let primitives = vec![
            (vec![p(-1.0, -1.0), p(1.0, -1.0), p(-1.0, 1.0)], vec![0, 1, 2]),
            (vec![p(1.0, -1.0), p(1.0, 1.0), p(-1.0, 1.0)], vec![0, 1, 2]),
        ];
        let mesh = native_world_mesh(&primitives, Mat4::IDENTITY).unwrap();
        let source = mesh.source_vertices();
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
        let source = mesh.source_vertices();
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
        assert!(mesh.trace(ray.origin.as_dvec3(), ray.direction.as_dvec3(), 1.5, false, None).is_none());
    }

    #[test]
    fn malformed_native_indices_are_rejected_without_constructing_a_partial_mesh() {
        assert!(native_world_mesh(&[(vec![Vec3::ZERO; 3], vec![0, 1, 3])], Mat4::IDENTITY).is_err());
        assert!(native_world_mesh(&[(vec![Vec3::ZERO; 3], vec![0, 1])], Mat4::IDENTITY).is_err());
        assert!(native_world_mesh(&[(vec![Vec3::NAN; 3], vec![0, 1, 2])], Mat4::IDENTITY).is_err());
    }
}
