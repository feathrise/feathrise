//! 原生图元适配共同细分算法；几何连接与每个原三角的属性角分别保存。

use super::{
    bevel::bevel_work,
    cuts::knife_work,
    inset::inset_work,
    loop_cut::loop_cut_work,
    mesh::{MeshWork, positive_amount, triangulate},
    subdivide::{Subdivided, SubdivisionOptions, subdivide_work},
};
use crate::authoring::mesh_edit::{
    geometry::{WorldMesh, native_edit_mesh_checked}, jobs::check_cancel, selection::MeshSelection, types::MeshElementKind,
};
#[cfg(test)]
use crate::authoring::mesh_edit::geometry::{native_world_mesh, native_world_mesh_morphed};
use bevy::{math::{DMat4, DVec3}, prelude::*};
use feathrise_editor_animation_model::data::{BevelCorner, PrimitiveVertexSource, VertexSource};
use std::{collections::{HashMap, HashSet}, sync::{Arc, atomic::AtomicBool}};

#[derive(Clone)]
pub(in super::super) struct NativePrimitiveTopology {
    pub faces: Vec<feathrise_editor_animation_model::data::EditFace>,
    pub vertices: Vec<VertexSource>,
    pub positions: Vec<Vec3>,
    pub indices: Vec<u32>,
}

impl NativePrimitiveTopology {
    /// 删除、焊接、重拓扑都会压紧三角序号。局部变化不能破坏同图元中其余多边面。
    pub(super) fn remap_faces(&mut self, indices: &[Option<usize>]) {
        self.faces.retain_mut(|face| {
            for t in &mut face.triangles {
                let Some(new) = indices[*t] else { return false; };
                *t = new;
            }
            for c in &mut face.boundary { *c = indices[*c/3].unwrap()*3 + *c%3; }
            true
        });
    }

    /// 记录即将写入的三角组。面边界和原图元角只在这里建立一次对应。
    pub(super) fn record_face(&mut self, primitive: usize, ring: &[usize], triangles: &[[usize; 3]]) -> Result<(),String> {
        if ring.len() <= 3 || ring.len() > feathrise_scene_content::MAX_EDITABLE_MESH_FACE_VERTICES {
            return Ok(());
        }
        let offset = self.indices.len();
        let mut boundary = ring.iter().map(|v| triangles.iter().flatten().position(|p| p == v)
            .map(|i| offset+i).ok_or("三角化遗漏了边界角")).collect::<Result<Vec<_>,_>>()?;
        if ring.len() == 4 && !triangles.iter().all(|t| t.contains(&ring[0])) { boundary.rotate_left(1); }
        self.faces.push(feathrise_editor_animation_model::data::EditFace {
            primitive, triangles: (offset/3..offset/3+triangles.len()).collect(), boundary,
        });
        Ok(())
    }

    pub(super) fn push_quad(&mut self, primitive: usize, [a,b,c,d]: [u32;4]) {
        let i = self.indices.len();
        self.faces.push(feathrise_editor_animation_model::data::EditFace {
            primitive, triangles: vec![i/3,i/3+1], boundary: vec![i,i+1,i+2,i+5],
        });
        self.indices.extend_from_slice(&[a,b,c,a,c,d]);
    }

    /// 删除和挤出后只回收本次失去引用的角；原始文件自带的孤点保留其原生属性。
    /// 新面身份指向候选角表，必须同步重排，原角属性来源则继续指向输入图元。
    pub(super) fn compact(&mut self, original: &(Vec<Vec3>, Vec<u32>), mut offsets: Option<&mut Vec<Vec3>>,
        mut work_vertices: Option<&mut Vec<usize>>, cancel: &AtomicBool, drop_loose: impl Fn(usize) -> bool) -> Result<(), String> {
        let mut used = vec![false; self.positions.len()];
        for (i, slot) in used[..original.0.len()].iter_mut().enumerate() {
            check_cancel(cancel)?;
            *slot = !drop_loose(i);
        }
        for &i in &original.1 { check_cancel(cancel)?; used[i as usize] = false; }
        for &i in &self.indices { check_cancel(cancel)?; used[i as usize] = true; }
        if used.iter().all(|&v| v) { return Ok(()); }
        let mut remap = vec![0; used.len()];
        let mut next = 0;
        for (i, keep) in used.into_iter().enumerate() {
            check_cancel(cancel)?;
            if !keep { continue; }
            remap[i] = next as u32;
            self.vertices.swap(next, i);
            self.positions.swap(next, i);
            if let Some(ids) = work_vertices.as_mut() { ids.swap(next, i); }
            if let Some(values) = offsets.as_mut() { values.swap(next, i); }
            next += 1;
        }
        self.vertices.truncate(next);
        self.positions.truncate(next);
        if let Some(ids) = work_vertices { ids.truncate(next); }
        if let Some(values) = offsets { values.truncate(next); }
        for index in &mut self.indices { check_cancel(cancel)?; *index = remap[*index as usize]; }
        for vertex in &mut self.vertices {
            check_cancel(cancel)?;
            match vertex {
                VertexSource::Extruded { side: Some(side), .. } => side.corners = side.corners.map(|i| remap[i as usize]),
                VertexSource::Beveled(corner) => corner.triangle = corner.triangle.map(|i| remap[i as usize]),
                _ => {}
            }
        }
        Ok(())
    }
}

pub(in super::super) struct NativeSubdivision {
    pub primitives: Arc<Vec<NativePrimitiveTopology>>,
    pub mesh: Arc<WorldMesh>,
    pub selected: MeshSelection,
}

pub(super) fn original_topology(primitives: &[(Vec<Vec3>, Vec<u32>)], cancel: &AtomicBool)
    -> Result<Vec<NativePrimitiveTopology>, String> {
    // 单个图元也可能占满整份网格。先按批次构建来源表，再复制连续的位置和索引。
    primitives.iter().map(|(positions, indices)| {
        let mut vertices = Vec::with_capacity(positions.len());
        for block in positions.chunks(4096) {
            check_cancel(cancel)?;
            let first = vertices.len();
            vertices.extend((first..first + block.len()).map(VertexSource::Original));
        }
        Ok(NativePrimitiveTopology { faces: Vec::new(), vertices, positions: positions.clone(), indices: indices.clone() })
    }).collect()
}

pub(super) fn output_mesh(output: &[NativePrimitiveTopology], offsets: Option<&[Option<Vec<Vec3>>]>, world: Mat4,
    cancel: &AtomicBool) -> Result<WorldMesh, String> {
    let mut parts = Vec::with_capacity(output.len());
    let mut faces = Vec::new();
    for part in output {
        check_cancel(cancel)?;
        parts.push((part.positions.clone(), part.indices.clone()));
        for face in &part.faces {
            check_cancel(cancel)?;
            faces.push(face.clone());
        }
    }
    native_edit_mesh_checked(&parts, offsets, world, Arc::new(
        feathrise_editor_animation_model::data::MeshEditingData { faces, ..Default::default() }), cancel)
}

/// 细分始终在线性局部坐标中执行；一个生成角只从其所属原图元三角插值。
pub(in super::super) fn subdivide_native(
    primitives: &[(Vec<Vec3>, Vec<u32>)], mesh: &WorldMesh, world: Mat4,
    kind: MeshElementKind, selected: &MeshSelection, options: SubdivisionOptions,
    morph_offsets: Option<&[Option<Vec<Vec3>>]>, cancel: &AtomicBool,
) -> Result<NativeSubdivision, String> {
    let work = source_work(primitives, mesh, morph_offsets, cancel)?;
    let Subdivided { work, parent_faces, mut selected_vertices, original_vertices } =
        subdivide_work(work, kind, selected, options, cancel)?;
    for vertex in original_vertices..work.points.len() {
        check_cancel(cancel)?;
        selected_vertices.insert(vertex);
    }
    finish_native(primitives, mesh, world, work, parent_faces, selected_vertices, kind, morph_offsets, cancel)
}

/// 切割平面先由世界空间转到来源局部空间；几何及每个原面角继续复用细分的写回适配。
pub(in super::super) fn knife_native(
    primitives: &[(Vec<Vec3>, Vec<u32>)], mesh: &WorldMesh, world: Mat4,
    origin_world: Vec3, normal_world: Vec3, morph_offsets: Option<&[Option<Vec<Vec3>>]>, cancel: &AtomicBool,
) -> Result<Option<NativeSubdivision>, String> {
    if !world.is_finite() || !origin_world.is_finite() || !normal_world.is_finite() {
        return Err("切割平面或节点变换无效".into());
    }
    let inverse = world.inverse();
    if !inverse.is_finite() { return Err("网格节点变换不可逆".into()); }
    let origin = inverse.transform_point3(origin_world).as_dvec3();
    let normal = (Mat3::from_mat4(world).transpose() * normal_world).try_normalize()
        .ok_or("切割平面或节点变换无效")?.as_dvec3();
    let Some((work, parent_faces)) = knife_work(source_work(primitives, mesh, morph_offsets, cancel)?, origin, normal)? else {
        return Ok(None);
    };
    let mut result = finish_native(primitives, mesh, world, work, parent_faces,
        MeshSelection::default(), MeshElementKind::Face, morph_offsets, cancel)?;
    result.selected = MeshSelection::all_checked(result.mesh.faces().len(), cancel)?;
    Ok(Some(result))
}

/// 原生环切复用公共拓扑传播，结果按原三角映射图元属性和选区。
pub(in super::super) fn loop_cut_native(
    primitives: &[(Vec<Vec3>, Vec<u32>)], mesh: &WorldMesh, world: Mat4,
    kind: MeshElementKind, selected: &MeshSelection, factor: f32, morph_offsets: Option<&[Option<Vec<Vec3>>]>, cancel: &AtomicBool,
) -> Result<Option<NativeSubdivision>, String> {
    let Some((work, parents, selected)) = loop_cut_work(source_work(primitives, mesh, morph_offsets, cancel)?, kind, selected, factor)? else {
        return Ok(None);
    };
    finish_native(primitives, mesh, world, work, parents, selected, kind, morph_offsets, cancel).map(Some)
}

/// 内插宽度与场景一样按世界米制计算，结果转回原生局部浮点和逐角属性来源。
pub(in super::super) fn inset_native(
    primitives: &[(Vec<Vec3>, Vec<u32>)], mesh: &WorldMesh, world: Mat4,
    kind: MeshElementKind, selected: &MeshSelection, width: f32, morph_offsets: Option<&[Option<Vec<Vec3>>]>, cancel: &AtomicBool,
) -> Result<Option<NativeSubdivision>, String> {
    if !world.is_finite() { return Err("网格节点变换无效".into()); }
    let transform = DMat4::from_cols_array(&world.to_cols_array().map(f64::from));
    let inverse = transform.inverse();
    if !inverse.is_finite() { return Err("网格节点变换不可逆".into()); }
    let mut work = source_work(primitives, mesh, morph_offsets, cancel)?;
    for point in &mut work.points { *point = transform.transform_point3(*point); }
    let Some((mut work, parent_faces)) = inset_work(work, kind, selected, f64::from(width))? else {
        return Ok(None);
    };
    for point in &mut work.points { *point = inverse.transform_point3(*point); }
    let mut result = finish_native(primitives, mesh, world, work, parent_faces,
        MeshSelection::default(), MeshElementKind::Face, morph_offsets, cancel)?;
    result.selected = selected.clone();
    Ok(Some(result))
}

/// GLB 和场景共用同一个世界尺度倒角；新面只适配材料及逐原图元角点来源。
pub(in super::super) fn bevel_native(
    primitives: &[(Vec<Vec3>, Vec<u32>)], mesh: &WorldMesh, world: Mat4,
    kind: MeshElementKind, selected: &MeshSelection, width: f32,
    morph_offsets: Option<&[Option<Vec<Vec3>>]>, cancel: &AtomicBool,
) -> Result<Option<NativeSubdivision>, String> {
    let width = positive_amount(width, "倒角宽度")?;
    if width == 0.0 { return Ok(None); }
    let transform = DMat4::from_cols_array(&world.to_cols_array().map(f64::from));
    let inverse = transform.inverse();
    if !transform.is_finite() || !inverse.is_finite() { return Err("网格节点世界变换无效或不可逆".into()); }
    let mut work = source_work(primitives, mesh, morph_offsets, cancel)?;
    let original_count = work.faces.len();
    // 平移不影响倒角的世界宽度；使用线性部分避免远离原点时丢失小模型精度。
    for point in &mut work.points { *point = transform.transform_vector3(*point); }
    let mut work = bevel_work(work, kind, selected, width, transform.determinant() < 0.0)?;
    for point in &mut work.points { *point = inverse.transform_vector3(*point); }
    let caps = work.faces.split_off(original_count);
    let cap_vertices = caps.iter().flatten().copied().collect::<HashSet<_>>();
    let mut boundary = HashMap::<usize, Vec<PrimitiveVertexSource>>::new();
    for (parent, face) in work.faces.iter().enumerate() {
        for &vertex in face.iter().filter(|vertex| cap_vertices.contains(vertex)) {
            let source = point_source(mesh, parent, &work.points, vertex)?;
            let entries = boundary.entry(vertex).or_default();
            if !entries.contains(&source) { entries.push(source); }
        }
    }
    let parents = (0..original_count).collect::<Vec<_>>();
    let (mut output, _, mut output_offsets) = topology_from_work(primitives, mesh, &work, &parents, morph_offsets, cancel)?;
    append_caps(&mut output, &mut output_offsets, caps, &work, &boundary, primitives, morph_offsets, cancel)?;
    let mesh = Arc::new(output_mesh(&output, output_offsets.as_deref(), world, cancel)?);
    let selected = MeshSelection::all_checked(mesh.faces().len(), cancel)?;
    Ok(Some(NativeSubdivision { primitives: Arc::new(output), mesh, selected }))
}

/// 倒角、补洞和桥接都从相邻原角继承材质、颜色、形态和蒙皮，独立重建新面的法线与 UV。
pub(super) fn append_caps(
    output: &mut [NativePrimitiveTopology], output_offsets: &mut Option<Vec<Option<Vec<Vec3>>>>,
    caps: Vec<Vec<usize>>, work: &MeshWork, boundary: &HashMap<usize, Vec<PrimitiveVertexSource>>,
    primitives: &[(Vec<Vec3>, Vec<u32>)], morph_offsets: Option<&[Option<Vec<Vec3>>]>,
    cancel: &AtomicBool,
) -> Result<(), String> {
    for cap in caps {
        check_cancel(cancel)?;
        let cap_triangles = triangulate_native(&cap, &work.points)?;
        let first = *cap_triangles.first().ok_or("新面为空")?;
        let material = cap.iter().find_map(|vertex| boundary.get(vertex).and_then(|sources| sources.first()))
            .ok_or("新面缺少材质来源")?.primitive;
        // 【需求设计】新面在静置画面计算，方向和 UV 的基础参考系仍来自原 POSITION。
        let frame = first.map(|vertex| boundary_source(boundary, vertex, material).and_then(|source|
            boundary_coordinates(source, work.points[vertex], primitives, morph_offsets).map(|(base, _)| base)));
        let [a, b, c] = frame;
        let frame = [a?, b?, c?];
        if morph_offsets.is_some() && (frame[1].as_dvec3() - frame[0].as_dvec3())
            .cross(frame[2].as_dvec3() - frame[0].as_dvec3()).try_normalize().is_none() {
            return Err("新面的基础参考面退化，无法安全写回形态".into());
        }
        let part = output.get_mut(material).ok_or("新面材质图元已变化")?;
        part.record_face(material, &cap, &cap_triangles)?;
        for triangle in cap_triangles {
            check_cancel(cancel)?;
            let start = u32::try_from(part.positions.len()).map_err(|_| "顶点索引超出 GLB 范围")?;
            let indices = [start, start.checked_add(1).ok_or("顶点索引超出 GLB 范围")?,
                start.checked_add(2).ok_or("顶点索引超出 GLB 范围")?];
            for (corner, vertex) in triangle.into_iter().enumerate() {
                let origins = boundary.get(&vertex).ok_or("新面边界缺少原三角来源")?;
                let source = boundary_source(boundary, vertex, material)?;
                let alternatives = origins.iter().filter(|other| *other != source).cloned().collect();
                let (position, offset) = boundary_coordinates(source, work.points[vertex], primitives, morph_offsets)?;
                if let Some(offsets) = output_offsets.as_mut() {
                    let values = offsets.get_mut(material).ok_or("新面形态图元已变化")?;
                    if values.is_none() && offset != Vec3::ZERO {
                        *values = Some(vec![Vec3::ZERO; part.positions.len()]);
                    }
                    if let Some(values) = values { values.push(offset); }
                }
                part.positions.push(position);
                part.vertices.push(VertexSource::Beveled(Box::new(BevelCorner {
                    source: source.clone(), alternatives, triangle: indices, corner: corner as u8, frame,
                })));
            }
            part.indices.extend_from_slice(&indices);
        }
    }
    Ok(())
}

fn boundary_source(boundary: &HashMap<usize, Vec<PrimitiveVertexSource>>, vertex: usize, material: usize)
    -> Result<&PrimitiveVertexSource, String> {
    let origins = boundary.get(&vertex).ok_or("新面边界缺少原三角来源")?;
    origins.iter().find(|source| source.primitive == material)
        .or_else(|| origins.first()).ok_or_else(|| "新面边界缺少原三角来源".into())
}

/// 同一组来源权重分别插值基础位置与默认形态，不把静置画面写进 POSITION。
fn boundary_coordinates(source: &PrimitiveVertexSource, displayed: DVec3,
    primitives: &[(Vec<Vec3>, Vec<u32>)], morph_offsets: Option<&[Option<Vec<Vec3>>]>) -> Result<(Vec3, Vec3), String> {
    let Some(morph) = morph_offsets.and_then(|offsets| offsets.get(source.primitive)).and_then(Option::as_deref)
        else { return Ok((displayed.as_vec3(), Vec3::ZERO)); };
    let points = &primitives.get(source.primitive).ok_or("新面来源图元已变化")?.0;
    let (mut base, mut offset) = (DVec3::ZERO, DVec3::ZERO);
    for &(vertex, weight) in &source.weights {
        base += points.get(vertex).ok_or("新面来源顶点已变化")?.as_dvec3() * weight;
        offset += morph.get(vertex).ok_or("新面形态顶点已变化")?.as_dvec3() * weight;
    }
    let (base, offset) = (base.as_vec3(), offset.as_vec3());
    if !base.is_finite() || !offset.is_finite() { return Err("新面形态坐标无效".into()); }
    Ok((base, offset))
}

/// 复用公共耳切前先按面尺度归一化，让微小模型与普通模型得到同样的三角划分。
fn triangulate_native(face: &[usize], points: &[DVec3]) -> Result<Vec<[usize; 3]>, String> {
    let origin = *points.get(*face.first().ok_or("新面为空")?).ok_or("新面顶点已变化")?;
    let span = face.iter().map(|&index| (points[index] - origin).length()).fold(0.0_f64, f64::max);
    if !span.is_finite() || span == 0.0 { return Err("新面退化".into()); }
    let local = face.iter().map(|&index| (points[index] - origin) / span).collect::<Vec<_>>();
    let indices = (0..face.len()).collect::<Vec<_>>();
    Ok(triangulate(&indices, &local)?.into_iter().map(|triangle| triangle.map(|index| face[index])).collect())
}

pub(super) fn source_work(primitives: &[(Vec<Vec3>, Vec<u32>)], mesh: &WorldMesh,
    morph_offsets: Option<&[Option<Vec<Vec3>>]>, cancel: &AtomicBool) -> Result<MeshWork, String> {
    check_cancel(cancel)?;
    let source_vertices = mesh.source_vertices();
    if morph_offsets.is_some_and(|offsets| offsets.len() != primitives.len()) {
        return Err("静置形态图元数量已变化".into());
    }
    let mut points = vec![None; mesh.vertices.len()];
    let mut offset = 0;
    for (primitive, (positions, _)) in primitives.iter().enumerate() {
        let morph = morph_offsets.and_then(|offsets| offsets[primitive].as_deref());
        if morph.is_some_and(|values| values.len() != positions.len()) {
            return Err("静置形态顶点数量已变化".into());
        }
        for (index, position) in positions.iter().enumerate() {
            check_cancel(cancel)?;
            let vertex = *source_vertices.get(offset + index).ok_or("原顶点身份已变化")?;
            let slot = points.get_mut(vertex).ok_or("工作顶点身份已变化")?;
            // 【需求设计】拓扑计算采用与画面/拾取相同的静置坐标，写回仍由原角来源恢复基础 POSITION。
            let displayed = *position + morph.map_or(Vec3::ZERO, |values| values[index]);
            if !displayed.is_finite() || slot.is_some_and(|previous| previous != displayed.as_dvec3()) {
                return Err("接缝两侧的静置坐标不一致".into());
            }
            *slot = Some(displayed.as_dvec3());
        }
        offset += positions.len();
    }
    if offset != source_vertices.len() { return Err("原图元顶点数量已变化".into()); }
    let points = points.into_iter().collect::<Option<Vec<_>>>().ok_or("工作网格含无来源顶点")?;
    let mut faces = Vec::with_capacity(mesh.faces().len());
    for face in mesh.faces() {
        check_cancel(cancel)?;
        faces.push(face.indices().iter().map(|&i| i as usize).collect());
    }
    Ok(MeshWork { points, faces, edges: mesh.edges().to_vec() })
}

fn finish_native(
    primitives: &[(Vec<Vec3>, Vec<u32>)], mesh: &WorldMesh, world: Mat4,
    work: MeshWork, parent_faces: Vec<usize>, selected_vertices: MeshSelection, kind: MeshElementKind,
    morph_offsets: Option<&[Option<Vec<Vec3>>]>, cancel: &AtomicBool,
) -> Result<NativeSubdivision, String> {
    let (output, work_vertex, output_offsets) = topology_from_work(primitives, mesh, &work, &parent_faces, morph_offsets, cancel)?;
    let mesh = Arc::new(output_mesh(&output, output_offsets.as_deref(), world, cancel)?);
    let mut selected_output = MeshSelection::default();
    let mut offset = 0;
    let mapping = mesh.source_vertices();
    for (primitive, vertices) in output.iter().zip(&work_vertex) {
        for (index, &vertex) in vertices.iter().enumerate() {
            check_cancel(cancel)?;
            if selected_vertices.contains(vertex) { selected_output.insert(mapping[offset + index]); }
        }
        offset += primitive.positions.len();
    }
    let selected = mesh.convert_selection(MeshElementKind::Vertex, kind, &selected_output, cancel)?;
    Ok(NativeSubdivision { primitives: Arc::new(output), mesh, selected })
}

/// 按原三角恢复图元顶点和属性来源；倒角在同一结果上追加新面，避免重复构建空间索引。
fn topology_from_work(
    primitives: &[(Vec<Vec3>, Vec<u32>)], mesh: &WorldMesh,
    work: &MeshWork, parent_faces: &[usize], morph_offsets: Option<&[Option<Vec<Vec3>>]>,
    cancel: &AtomicBool,
) -> Result<(Vec<NativePrimitiveTopology>, Vec<Vec<usize>>, Option<Vec<Option<Vec<Vec3>>>>), String> {
    let source_vertices = mesh.source_vertices();
    let source_faces = mesh.source_faces();
    if work.faces.len() != parent_faces.len() { return Err("拓扑结果缺少原面身份".into()); }

    // 先以原图元编号生成面，完成后仅回收本次失去引用的角，保留源文件自带的孤点。
    let mut output = primitives.iter().map(|(positions, _)| NativePrimitiveTopology {
        faces: Vec::new(),
        vertices: (0..positions.len()).map(VertexSource::Original).collect(),
        positions: positions.clone(), indices: Vec::new(),
    }).collect::<Vec<_>>();
    let mut output_offsets = morph_offsets.map(<[Option<Vec<Vec3>>]>::to_vec);
    let mut work_vertex = Vec::with_capacity(primitives.len());
    let mut base = 0;
    for (positions, _) in primitives {
        work_vertex.push(source_vertices[base..base + positions.len()].to_vec());
        base += positions.len();
    }
    let mut cached = vec![HashMap::<(usize, Vec<usize>), u32>::new(); primitives.len()];
    let mut cursors = vec![0; primitives.len()];
    let mut used = primitives.iter().map(|(_, ids)| vec![false; ids.len()/3]).collect::<Vec<_>>();
    for source in source_faces {
        check_cancel(cancel)?;
        used[source.primitive][source.triangle] = true;
    }
    let mut previous_parent = None;
    for (face, &parent) in work.faces.iter().zip(parent_faces) {
        check_cancel(cancel)?;
        let sources = mesh.face_sources(parent).ok_or("原面身份已变化")?;
        let p = sources[0].primitive;
        if previous_parent != Some(parent) {
            if previous_parent.is_some_and(|previous| parent <= previous) { return Err("拓扑结果的原面顺序已变化".into()); }
            previous_parent = Some(parent);
            let first = sources.iter().map(|t| t.triangle).min().ok_or("原面缺少三角")?;
            // 跳过已写出的非连续组成三角，保留未参加编辑的退化索引和孤点。
            for t in cursors[p]..first {
                if !used[p][t] { output[p].indices.extend_from_slice(&primitives[p].1[t*3..t*3+3]); }
            }
            cursors[p] = first + 1;
        }
        if mesh.faces()[parent].indices().iter().map(|v| *v as usize).eq(face.iter().copied()) {
            let triangles = mesh.face_triangle_range(parent).unwrap().map(|i| mesh.native_triangle(i).unwrap()).collect::<Vec<_>>();
            output[p].record_face(p, face, &triangles)?;
            for source in sources { output[p].indices.extend(source.corners.map(|i| i as u32)); }
            continue;
        }
        let triangles = triangulate_native(face, &work.points)?;
        output[p].record_face(p, face, &triangles)?;
        let morph = morph_offsets.and_then(|offsets| offsets[p].as_deref());
        for vertex in triangles.into_iter().flatten() {
            let sources = point_source(mesh, parent, &work.points, vertex)?.weights;
            let index = if sources.len() == 1 { sources[0].0 as u32 } else {
                let key = (vertex, sources.iter().map(|(index, _)| *index).collect::<Vec<_>>());
                if let Some(&index) = cached[p].get(&key) { index }
                else {
                    let primitive = &mut output[p];
                    let index = u32::try_from(primitive.positions.len()).map_err(|_| "顶点索引超出 GLB 范围")?;
                    let position = if morph.is_some() {
                        sources.iter().fold(DVec3::ZERO, |sum, &(index, weight)|
                            sum + primitives[p].0[index].as_dvec3() * weight).as_vec3()
                    } else { work.points[vertex].as_vec3() };
                    primitive.positions.push(position);
                    if let Some(values) = output_offsets.as_mut().and_then(|offsets| offsets[p].as_mut()) {
                        let source = morph.expect("输出静置位移必须有同版来源");
                        values.push(sources.iter().fold(DVec3::ZERO, |sum, &(index, weight)|
                            sum + source[index].as_dvec3() * weight).as_vec3());
                    }
                    primitive.vertices.push(VertexSource::Interpolated(sources));
                    work_vertex[p].push(vertex);
                    cached[p].insert(key, index);
                    index
                }
            };
            output[p].indices.push(index);
        }
    }
    for (p, (_, indices)) in primitives.iter().enumerate() {
        for t in cursors[p]..indices.len()/3 {
            check_cancel(cancel)?;
            if !used[p][t] { output[p].indices.extend_from_slice(&indices[t*3..t*3+3]); }
        }
        // 多边面重建会让原对角线的重复面角失去引用。同步压实选区与形态来源，避免生成孤点。
        output[p].compact(&primitives[p], output_offsets.as_mut().and_then(|v| v[p].as_mut()),
            Some(&mut work_vertex[p]), cancel, |_| false)?;
    }
    Ok((output, work_vertex, output_offsets))
}

/// 一个新角只从实际包围它的原三角插值，不能始终取多边面的第一个三角。
fn point_source(mesh: &WorldMesh, parent: usize, points: &[DVec3], vertex: usize)
    -> Result<PrimitiveVertexSource, String> {
    let faces = mesh.source_faces();
    for t in mesh.face_triangle_range(parent).ok_or("原面已变化")? {
        let source = &faces[t];
        let triangle = mesh.native_triangle(t).ok_or("原三角已变化")?;
        let weights = if let Some(i) = triangle.iter().position(|&v| v == vertex) {
            vec![(source.corners[i], 1.)]
        } else {
            let Ok(weights) = barycentric(points[vertex], triangle.map(|v| points[v])) else { continue; };
            let mut values = source.corners.into_iter().zip(weights).filter(|(_, w)| *w > 0.0).collect::<Vec<_>>();
            values.sort_by_key(|(i,_)| *i);
            let sum: f64 = values.iter().map(|(_, w)| *w).sum();
            for (_, w) in &mut values { *w /= sum; }
            values
        };
        return Ok(PrimitiveVertexSource { primitive: source.primitive, weights });
    }
    Err("新角超出原面，不能安全插值属性".into())
}

/// 使用原三角的尺度归一化，避免微小模型被世界坐标阈值误判为退化。
fn barycentric(point: DVec3, triangle: [DVec3; 3]) -> Result<[f64; 3], String> {
    let [a, b, c] = triangle;
    let scale = (b - a).length().max((c - a).length());
    if !scale.is_finite() || scale == 0.0 { return Err("原三角退化，不能插值属性".into()); }
    let (ab, ac, ap) = ((b - a) / scale, (c - a) / scale, (point - a) / scale);
    let normal = ab.cross(ac);
    let denominator = normal.length_squared();
    if !denominator.is_finite() || denominator == 0.0 {
        return Err("原三角退化，不能插值属性".into());
    }
    if ap.dot(normal).abs() > normal.length() * 1e-8 {
        return Err("细分顶点离开原三角，不能安全插值属性".into());
    }
    let v = ap.cross(ac).dot(normal) / denominator;
    let w = ab.cross(ap).dot(normal) / denominator;
    let mut weights = [1.0 - v - w, v, w];
    if weights.iter().any(|weight| !weight.is_finite() || *weight < -1e-8 || *weight > 1.0 + 1e-8) {
        return Err("细分顶点超出其原三角，不能安全插值属性".into());
    }
    for weight in &mut weights { *weight = weight.clamp(0.0, 1.0); }
    Ok(weights)
}

#[cfg(test)]
#[path = "native_morph_tests.rs"]
pub(super) mod morph_tests;

#[cfg(test)]
#[path = "native_morph_linear_tests.rs"]
mod morph_linear_tests;

#[cfg(test)]
#[path = "native_morph_bevel_tests.rs"]
mod morph_bevel_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// 内存中构造真正的多材质 GLB，六个图元共享骨骼、UV 和形态目标。
    fn skinned_cube_glb() -> Vec<u8> {
        skinned_glb(1.0, 6)
    }

    pub(super) fn skinned_glb(scale: f32, primitive_count: usize) -> Vec<u8> {
        let mut binary = Vec::new();
        let points = (0..8).map(|index| Vec3::new(
            if index & 1 == 0 { -1.0 } else { 1.0 },
            if index & 2 == 0 { -1.0 } else { 1.0 },
            if index & 4 == 0 { -1.0 } else { 1.0 },
        ) * scale).collect::<Vec<_>>();
        for values in [
            points.iter().flat_map(|point| point.to_array()).collect::<Vec<_>>(),
            (0..8).flat_map(|_| [0.0_f32, 1.0, 0.0]).collect(),
            points.iter().flat_map(|point| [point.x / scale * 0.5 + 0.5, point.y / scale * 0.5 + 0.5]).collect(),
        ] {
            binary.extend(values.into_iter().flat_map(f32::to_le_bytes));
        }
        binary.extend((0..8).flat_map(|_| [0_u16, 1, 0, 0]).flat_map(u16::to_le_bytes));
        binary.extend((0..8).flat_map(|_| [0.25_f32, 0.75, 0.0, 0.0]).flat_map(f32::to_le_bytes));
        binary.extend(points.iter().flat_map(|point| (point * 0.1).to_array()).flat_map(f32::to_le_bytes));
        for face in feathrise_scene_content::EDITABLE_CUBOID_FACES {
            binary.extend([face[0], face[1], face[2], face[0], face[2], face[3]]
                .into_iter().flat_map(|index| (index as u16).to_le_bytes()));
        }
        assert_eq!(binary.len(), 616);
        let mut views = vec![
            serde_json::json!({"buffer":0,"byteOffset":0,"byteLength":96}),
            serde_json::json!({"buffer":0,"byteOffset":96,"byteLength":96}),
            serde_json::json!({"buffer":0,"byteOffset":192,"byteLength":64}),
            serde_json::json!({"buffer":0,"byteOffset":256,"byteLength":64}),
            serde_json::json!({"buffer":0,"byteOffset":320,"byteLength":128}),
            serde_json::json!({"buffer":0,"byteOffset":448,"byteLength":96}),
        ];
        let mut accessors = vec![
            serde_json::json!({"bufferView":0,"componentType":5126,"count":8,"type":"VEC3","min":[-scale,-scale,-scale],"max":[scale,scale,scale]}),
            serde_json::json!({"bufferView":1,"componentType":5126,"count":8,"type":"VEC3"}),
            serde_json::json!({"bufferView":2,"componentType":5126,"count":8,"type":"VEC2"}),
            serde_json::json!({"bufferView":3,"componentType":5123,"count":8,"type":"VEC4"}),
            serde_json::json!({"bufferView":4,"componentType":5126,"count":8,"type":"VEC4"}),
            serde_json::json!({"bufferView":5,"componentType":5126,"count":8,"type":"VEC3"}),
        ];
        let mut primitives = Vec::new();
        for face in 0..primitive_count {
            views.push(serde_json::json!({"buffer":0,"byteOffset":544 + face * 12,"byteLength":12}));
            accessors.push(serde_json::json!({"bufferView":6 + face,"componentType":5123,"count":6,"type":"SCALAR"}));
            primitives.push(serde_json::json!({"attributes":{"POSITION":0,"NORMAL":1,"TEXCOORD_0":2,
                "JOINTS_0":3,"WEIGHTS_0":4},"indices":6 + face,"material":face,"targets":[{"POSITION":5}]}));
        }
        let value = serde_json::json!({"asset":{"version":"2.0"},"scene":0,
            "scenes":[{"nodes":[0,1,2]}],"nodes":[{"mesh":0,"skin":0},{},{}],
            "skins":[{"joints":[1,2]}],"meshes":[{"primitives":primitives,"weights":[0]}],
            "materials":[{},{},{},{},{},{}],"buffers":[{"byteLength":binary.len()}],
            "bufferViews":views,"accessors":accessors});
        let mut json = serde_json::to_vec(&value).unwrap();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut glb = b"glTF".to_vec();
        glb.extend(2_u32.to_le_bytes());
        glb.extend(((28 + json.len() + binary.len()) as u32).to_le_bytes());
        glb.extend((json.len() as u32).to_le_bytes());
        glb.extend(b"JSON");
        glb.extend(json);
        glb.extend((binary.len() as u32).to_le_bytes());
        glb.extend(b"BIN\0");
        glb.extend(binary);
        glb
    }

    #[test]
    fn bevel_skinned_multimaterial_glb_clips_each_source_triangle_without_losing_its_provenance() {
        let bytes = skinned_cube_glb();
        let parsed = bevy::gltf::gltf::Gltf::from_slice(&bytes).unwrap();
        let gltf_mesh = parsed.meshes().next().unwrap();
        assert_eq!(gltf_mesh.primitives().count(), 6);
        assert!(gltf_mesh.primitives().all(|primitive| primitive.morph_targets().count() == 1));
        assert!(parsed.nodes().any(|node| node.skin().is_some()));
        let document = feathrise_editor_animation_model::data::GlbStructure::from_bytes(&bytes).unwrap();
        let primitives = (0..6).map(|index| document.primitive_geometry(0, index).unwrap()).collect::<Vec<_>>();
        let mesh = native_world_mesh(&primitives, Mat4::IDENTITY).unwrap();
        let target = [Vec3::splat(-1.0), Vec3::new(1.0, -1.0, -1.0)];
        let edge = mesh.edges().iter().position(|&[a, b]| {
            target.contains(&mesh.vertices[a]) && target.contains(&mesh.vertices[b])
        }).unwrap();
        let original_faces = mesh.source_faces();
        let work = source_work(&primitives, &mesh, None, &Default::default()).unwrap();
        let result = super::super::bevel::bevel_work(work, MeshElementKind::Edge,
            &MeshSelection::single(edge), 0.25, false).unwrap();
        let mut affected = std::collections::BTreeSet::new();
        for (face, source) in result.faces.iter().zip(original_faces) {
            let triangle = source.corners.map(|corner| primitives[source.primitive].0[corner].as_dvec3());
            for &vertex in face {
                let weights = barycentric(result.points[vertex], triangle).unwrap();
                if weights.iter().filter(|&&weight| weight > 1e-8).count() > 1 { affected.insert(source.primitive); }
            }
        }
        assert!(affected.len() >= 3, "邻面和端面须分别保留各图元的三角角点来源");
        let cap = result.faces.last().unwrap();
        assert!(original_faces.iter().all(|source| {
            let triangle = source.corners.map(|corner| primitives[source.primitive].0[corner].as_dvec3());
            cap.iter().any(|&vertex| barycentric(result.points[vertex], triangle).is_err())
        }), "新倒角带不能伪装为任意一个旧三角的属性来源");
    }

    #[test]
    fn bevel_multimaterial_glb_round_trips_closed_geometry_under_instance_transforms() {
        use feathrise_editor_animation_model::data::{GlbStructure, PrimitiveTopologyEdit};
        let shear = Mat4::from_cols(Vec4::new(-2.0, 0.0, 0.0, 0.0), Vec4::new(0.4, 3.0, 0.0, 0.0),
            Vec4::new(0.2, 0.3, 0.5, 0.0), Vec4::new(4.0, 5.0, 6.0, 1.0));
        for (world, width) in [(Mat4::IDENTITY, 0.25), (shear, 0.1),
            (Mat4::from_scale(Vec3::splat(1e-10)), 0.25e-10)] {
            let before = skinned_cube_glb();
            let mut glb = GlbStructure::from_bytes(&before).unwrap();
            let primitives = (0..6).map(|index| glb.primitive_geometry(0, index).unwrap()).collect::<Vec<_>>();
            let mesh = native_world_mesh(&primitives, world).unwrap();
            // 第一个图元可能保留未引用顶点，应从实际三角角点找到工作网格的边。
            let (face, source) = mesh.source_faces().iter().enumerate()
                .find(|(_, source)| source.corners.contains(&0) && source.corners.contains(&1)).unwrap();
            let vertices = mesh.faces()[face].indices();
            let endpoints = [0, 1].map(|corner| vertices[source.corners.iter().position(|&value| value == corner).unwrap()] as usize);
            let edge = mesh.edges().iter().position(|pair| pair.contains(&endpoints[0]) && pair.contains(&endpoints[1])).unwrap();
            let result = bevel_native(&primitives, &mesh, world, MeshElementKind::Edge,
                &MeshSelection::single(edge), width, None, &Default::default()).unwrap().unwrap();
            let edits = primitives.iter().zip(result.primitives.iter()).enumerate()
                .map(|(primitive, ((before, indices), after))| PrimitiveTopologyEdit {
                    primitive, expected_positions: before, expected_indices: indices,
                    vertices: &after.vertices, positions: &after.positions, indices: &after.indices,
                }).collect::<Vec<_>>();
            assert!(glb.replace_mesh_topology(0, 0, &edits).unwrap());
            let bytes = glb.encode().unwrap();
            GlbStructure::verify_mesh_geometry_transition(&before, &bytes, 0).unwrap();
            let reopened = GlbStructure::from_bytes(&bytes).unwrap();
            let parsed = bevy::gltf::gltf::Gltf::from_slice(&bytes).unwrap();
            let decoded = parsed.meshes().next().unwrap().primitives().collect::<Vec<_>>();
            assert_eq!(decoded.len(), 6);
            assert!(decoded.iter().enumerate().all(|(index, primitive)|
                primitive.material().index() == Some(index) && primitive.morph_targets().count() == 1));
            for (primitive, output) in result.primitives.iter().enumerate() {
                assert_eq!(reopened.primitive_geometry(0, primitive).unwrap(),
                    (output.positions.clone(), output.indices.clone()));
            }
            // 每条几何边必须恰好属于两个方向相反的三角，包含各图元与新面之间的接缝。
            let mut incidence = std::collections::BTreeMap::<[usize; 2], (usize, isize)>::new();
            for i in 0..result.mesh.source_faces().len() {
                let [a, b, c] = result.mesh.native_triangle(i).unwrap();
                for (from, to) in [(a, b), (b, c), (c, a)] {
                    let entry = incidence.entry([from.min(to), from.max(to)]).or_default();
                    entry.0 += 1;
                    entry.1 += if from < to { 1 } else { -1 };
                }
            }
            assert!(incidence.values().all(|&(count, direction)| count == 2 && direction == 0));
            assert_eq!(result.selected, result.mesh.all(MeshElementKind::Face));
        }
    }

    #[test]
    fn native_quad_uses_one_boundary_for_hits_and_modeling_but_keeps_both_paint_triangles() {
        let parts = vec![(vec![Vec3::ZERO, Vec3::X, Vec3::X+Vec3::Y, Vec3::Y], vec![0,1,2,0,2,3])];
        let world = Mat4::IDENTITY;
        let raw = native_world_mesh(&parts, world).unwrap();
        assert_eq!((raw.edges().len(), raw.faces().len()), (5, 2));
        let mesh = raw.join_native_faces(&[(0, 1, [0,1,2,3])], &Default::default()).unwrap();
        assert_eq!((mesh.edges().len(), mesh.faces().len()), (4, 1));
        for (i, x) in [0.75, 0.25].into_iter().enumerate() {
            let ray = Ray3d::new(Vec3::new(x, 0.5, 1.), Dir3::NEG_Z);
            assert_eq!(mesh.nearest_face(ray), Some((0, 1.)));
            assert_eq!(mesh.nearest_triangle(ray), Some((i, 1.)));
        }
        let selected = MeshSelection::single(0);
        let face = MeshElementKind::Face;
        let verify = |child: &WorldMesh, count| {
            assert_eq!(child.faces().len(), count);
            assert_eq!(child.source_faces().len(), count * 2);
            assert!(child.faces().iter().all(|face| face.indices().len() == 4));
        };
        verify(&loop_cut_native(&parts, &mesh, world, MeshElementKind::Edge, &selected, 0.5, None, &Default::default()).unwrap().unwrap().mesh, 2);
        verify(&knife_native(&parts, &mesh, world, Vec3::X * 0.5, Vec3::X, None, &Default::default()).unwrap().unwrap().mesh, 2);
        verify(&subdivide_native(&parts, &mesh, world, face, &selected, SubdivisionOptions::default(), None, &Default::default()).unwrap().mesh, 4);
        verify(&inset_native(&parts, &mesh, world, face, &selected, 0.1, None, &Default::default()).unwrap().unwrap().mesh, 5);
        verify(&super::super::extrusion::extrude_native(&parts, &mesh, world, &selected, 0.2, None, &Default::default()).unwrap().unwrap().mesh, 5);
    }

    #[test]
    fn subdividing_a_quad_with_split_diagonal_corners_leaves_no_new_loose_vertices() {
        // GLB 可以为每个三角单独存角。细分后只有原本就孤立的点可以继续独立存在。
        let quad = vec![Vec3::ZERO, Vec3::X, Vec3::X + Vec3::Y, Vec3::ZERO, Vec3::X + Vec3::Y, Vec3::Y];
        let primitives = vec![(quad, vec![0, 1, 2, 3, 4, 5])];
        let mut source = original_topology(&primitives, &Default::default()).unwrap();
        source[0].faces.push(feathrise_editor_animation_model::data::EditFace {
            primitive: 0, boundary: vec![0, 1, 2, 5], triangles: vec![0, 1],
        });
        let mesh = output_mesh(&source, None, Mat4::IDENTITY, &Default::default()).unwrap();
        assert_eq!(mesh.vertices.len(), 4);
        let cancel = AtomicBool::new(true);
        let cancelled = subdivide_native(&primitives, &mesh, Mat4::IDENTITY, MeshElementKind::Face,
            &MeshSelection::single(0), SubdivisionOptions::default(), None, &cancel);
        assert!(cancelled.err().unwrap().contains("取消"));
        let result = subdivide_native(&primitives, &mesh, Mat4::IDENTITY,
            MeshElementKind::Face, &MeshSelection::single(0), SubdivisionOptions::default(), None, &Default::default()).unwrap();
        assert_eq!((result.mesh.vertices.len(), result.mesh.edges().len(), result.mesh.faces().len()), (9, 12, 4));
        assert_eq!(result.mesh.source_faces().len(), 8);
    }

    #[test]
    fn subdivision_keeps_per_primitive_seam_sources_and_float_precision() {
        let scale = 0.000_01;
        let primitives = vec![
            (vec![Vec3::ZERO, Vec3::X * scale, Vec3::Y * scale], vec![0, 1, 2]),
            (vec![Vec3::X * scale, Vec3::ZERO, -Vec3::Y * scale], vec![0, 1, 2]),
        ];
        let mesh = native_world_mesh(&primitives, Mat4::IDENTITY).unwrap();
        let result = subdivide_native(&primitives, &mesh, Mat4::IDENTITY,
            MeshElementKind::Face, &MeshSelection::single(0), SubdivisionOptions::default(), None, &Default::default()).unwrap();
        for primitive in result.primitives.iter() {
            assert_eq!(&primitive.vertices[..3], &[VertexSource::Original(0), VertexSource::Original(1), VertexSource::Original(2)]);
            let midpoint = primitive.positions.iter().position(|point| *point == Vec3::X * scale * 0.5).unwrap();
            let VertexSource::Interpolated(sources) = &primitive.vertices[midpoint] else { panic!("接缝点必须保留原图元插值来源"); };
            assert_eq!(sources.iter().map(|(index, _)| *index).collect::<Vec<_>>(), [0, 1]);
            assert!(sources.iter().all(|(_, weight)| (*weight - 0.5).abs() < 1e-9));
        }
        assert_eq!(result.primitives[0].indices.len(), 12);
        assert!(result.primitives[1].indices.len() >= 6, "相邻面的公共边也要细分");
        assert!(!result.selected.is_empty());
    }

    #[test]
    fn barycentric_rejects_invalid_and_accepts_small_triangle() {
        let triangle = [DVec3::ZERO, DVec3::X * 1e-12, DVec3::Y * 1e-12];
        let weights = barycentric(DVec3::new(2e-13, 3e-13, 0.0), triangle).unwrap();
        assert!((weights[0] - 0.5).abs() < 1e-12);
        assert!(barycentric(DVec3::X, triangle).is_err());
        assert!(barycentric(DVec3::ZERO, [DVec3::ZERO; 3]).is_err());
    }

    #[test]
    fn knife_preserves_seam_sources_with_small_model_and_instance_transform() {
        let scale = 1e-12;
        let primitives = vec![
            (vec![Vec3::ZERO, Vec3::X * scale, Vec3::Y * scale], vec![0, 1, 2]),
            (vec![Vec3::X * scale, Vec3::ZERO, -Vec3::Y * scale], vec![0, 1, 2]),
        ];
        let world = Mat4::from_scale_rotation_translation(
            Vec3::new(2.0, 3.0, 1.0), Quat::from_rotation_z(0.4), Vec3::ZERO,
        );
        let mesh = native_world_mesh(&primitives, world).unwrap();
        let origin = world.transform_point3(Vec3::X * scale * 0.5);
        let normal = Mat3::from_mat4(world).inverse().transpose() * Vec3::X;
        let result = knife_native(&primitives, &mesh, world, origin, normal, None, &Default::default()).unwrap().unwrap();
        for primitive in result.primitives.iter() {
            assert_eq!(primitive.indices.len(), 9);
            let midpoint = primitive.positions.iter().position(|point|
                (point.x - scale * 0.5).abs() < scale * 1e-6 && point.y == 0.0).unwrap();
            let VertexSource::Interpolated(sources) = &primitive.vertices[midpoint] else {
                panic!("切割接缝必须保留当前图元的角点来源");
            };
            assert_eq!(sources.iter().map(|(index, _)| *index).collect::<Vec<_>>(), [0, 1]);
            assert!(sources.iter().all(|(_, weight)| (*weight - 0.5).abs() < 1e-6));
        }
        assert_eq!(result.selected.len(), result.mesh.count(MeshElementKind::Face));
        assert!(knife_native(&primitives, &mesh, world, world.transform_point3(Vec3::X * scale * 2.0), normal, None, &Default::default())
            .unwrap().is_none());
    }

    #[test]
    fn triangle_loop_cuts_both_sides_of_a_seam_with_distinct_attribute_sources() {
        let primitives = vec![
            (vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![0, 1, 2]),
            (vec![Vec3::X, Vec3::ZERO, -Vec3::Y], vec![0, 1, 2]),
        ];
        let mesh = native_world_mesh(&primitives, Mat4::IDENTITY).unwrap();
        let seed = mesh.edges().iter().position(|&[a, b]| {
            let pair = [mesh.vertices[a], mesh.vertices[b]];
            pair.contains(&Vec3::ZERO) && pair.contains(&Vec3::X)
        }).unwrap();
        let result = loop_cut_native(&primitives, &mesh, Mat4::IDENTITY,
            MeshElementKind::Edge, &MeshSelection::single(seed), 0.5, None, &Default::default()).unwrap().unwrap();
        for primitive in result.primitives.iter() {
            assert_eq!(primitive.indices.len(), 9);
            let midpoint = primitive.positions.iter().position(|point| *point == Vec3::X * 0.5).unwrap();
            let VertexSource::Interpolated(sources) = &primitive.vertices[midpoint] else {
                panic!("接缝两侧应使用各自图元的角点插值");
            };
            assert_eq!(sources.iter().map(|(index, _)| *index).collect::<Vec<_>>(), [0, 1]);
            assert!(sources.iter().all(|(_, weight)| (*weight - 0.5).abs() < 1e-9));
        }
        assert_eq!(result.selected.len(), 2);
    }

    #[test]
    fn loop_cut_small_skinned_glb_round_trips_geometry_and_attributes() {
        use feathrise_editor_animation_model::data::{GlbStructure, PrimitiveTopologyEdit};
        let scale = 1e-10;
        // 只取立方体的一个面，形成两三角的真实开放表面。
        let before = skinned_glb(scale, 1);
        let mut glb = GlbStructure::from_bytes(&before).unwrap();
        let primitives = vec![glb.primitive_geometry(0, 0).unwrap()];
        let mesh = native_world_mesh(&primitives, Mat4::IDENTITY).unwrap();
        let source = mesh.source_vertices();
        let indices = &primitives[0].1;
        let endpoints = [source[indices[0] as usize], source[indices[2] as usize]];
        let seed = mesh.edges().iter().position(|edge|
            edge.contains(&endpoints[0]) && edge.contains(&endpoints[1])).unwrap();
        let result = loop_cut_native(&primitives, &mesh, Mat4::IDENTITY,
            MeshElementKind::Edge, &MeshSelection::single(seed), 0.5, None, &Default::default()).unwrap().unwrap();
        let output = &result.primitives[0];
        let edits = [PrimitiveTopologyEdit { primitive: 0, expected_positions: &primitives[0].0,
            expected_indices: &primitives[0].1, vertices: &output.vertices,
            positions: &output.positions, indices: &output.indices }];
        assert!(glb.replace_mesh_topology(0, 0, &edits).unwrap());
        let bytes = glb.encode().unwrap();
        GlbStructure::verify_mesh_geometry_transition(&before, &bytes, 0).unwrap();
        let reopened = GlbStructure::from_bytes(&bytes).unwrap();
        assert_eq!(reopened.primitive_geometry(0, 0).unwrap(), (output.positions.clone(), output.indices.clone()));
        let parsed = bevy::gltf::gltf::Gltf::from_slice(&bytes).unwrap();
        assert!(parsed.nodes().any(|node| node.skin().is_some()));
        let primitive = parsed.meshes().next().unwrap().primitives().next().unwrap();
        assert_eq!(primitive.material().index(), Some(0));
        let reader = primitive.reader(|_| parsed.blob.as_deref());
        let uv = reader.read_tex_coords(0).unwrap().into_f32().collect::<Vec<_>>();
        let joints = reader.read_joints(0).unwrap().into_u16().collect::<Vec<_>>();
        let weights = reader.read_weights(0).unwrap().into_f32().collect::<Vec<_>>();
        let morph = reader.read_morph_targets().next().unwrap().0.unwrap().collect::<Vec<_>>();
        assert_eq!((uv.len(), joints.len(), weights.len(), morph.len()),
            (output.positions.len(), output.positions.len(), output.positions.len(), output.positions.len()));
        assert!(output.positions.len() > primitives[0].0.len());
        for (index, point) in output.positions.iter().enumerate() {
            assert!((uv[index][0] - (point.x / scale * 0.5 + 0.5)).abs() < 1e-5);
            assert!((uv[index][1] - (point.y / scale * 0.5 + 0.5)).abs() < 1e-5);
            for (joint, expected) in [(0, 0.25), (1, 0.75)] {
                let weight: f32 = joints[index].iter().zip(weights[index]).filter_map(|(&id, value)|
                    (id == joint).then_some(value)).sum();
                assert!((weight - expected).abs() < 1e-6);
            }
            assert!(Vec3::from_array(morph[index]).abs_diff_eq(*point * 0.1, scale * 1e-5));
        }
    }

    #[test]
    fn subdivision_preserves_degenerate_triangles_and_unreferenced_attributes_in_order() {
        let primitives = vec![(
            vec![Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::new(0.5, 0.5, 0.0)],
            vec![0, 0, 1, 0, 1, 2, 1, 3, 2],
        )];
        let mesh = native_world_mesh(&primitives, Mat4::IDENTITY).unwrap();
        assert_eq!(mesh.count(MeshElementKind::Face), 1);
        let result = subdivide_native(&primitives, &mesh, Mat4::IDENTITY,
            MeshElementKind::Face, &MeshSelection::single(0), SubdivisionOptions::default(), None, &Default::default()).unwrap();
        let output = &result.primitives[0];
        assert_eq!(&output.indices[..3], &[0, 0, 1]);
        assert_eq!(&output.indices[output.indices.len() - 3..], &[1, 3, 2]);
        assert_eq!(output.indices.len(), 18);
        assert_eq!(output.vertices[3], VertexSource::Original(3));
        assert_eq!(output.positions[3], primitives[0].0[3]);
    }

    #[test]
    fn inset_uses_world_width_and_keeps_each_primitive_source() {
        let scale = 0.000_01;
        let primitives = vec![
            (vec![Vec3::ZERO, Vec3::X * scale, Vec3::Y * scale], vec![0, 1, 2]),
            (vec![Vec3::X * scale, Vec3::ZERO, -Vec3::Y * scale], vec![0, 1, 2]),
        ];
        let rotation = Quat::from_rotation_z(0.4);
        let world = Mat4::from_scale_rotation_translation(Vec3::new(2.0, 3.0, 1.0), rotation, Vec3::ZERO);
        let mesh = native_world_mesh(&primitives, world).unwrap();
        let width = 0.000_001;
        let result = inset_native(&primitives, &mesh, world, MeshElementKind::Face,
            &MeshSelection::single(0), width, None, &Default::default()).unwrap().unwrap();
        assert_eq!(result.primitives[0].indices.len(), 21);
        assert_eq!(result.primitives[1].indices, [0, 1, 2]);
        let corner = result.primitives[0].positions[3];
        let unrotated = rotation.inverse() * world.transform_point3(corner);
        assert!((unrotated.x - width).abs() < width * 1e-5);
        assert!((unrotated.y - width).abs() < width * 1e-5);
        assert!(matches!(&result.primitives[0].vertices[3], VertexSource::Interpolated(sources)
            if sources.len() == 3 && (sources.iter().map(|(_, weight)| weight).sum::<f64>() - 1.0).abs() < 1e-12));
        assert_eq!(result.selected, MeshSelection::single(0));
        assert!(inset_native(&primitives, &mesh, world, MeshElementKind::Face,
            &MeshSelection::single(0), 0.0, None, &Default::default()).unwrap().is_none());
    }
}
