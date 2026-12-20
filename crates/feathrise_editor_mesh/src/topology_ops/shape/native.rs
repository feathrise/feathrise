//! 原生 GLB 适配。共享几何计划只决定增删关系，图元属性由既有拓扑事务逐角重建。

use super::{HashMap, HashSet, MeshElementKind, MeshSelection, ShapeEdit, changes, check_cancel};
use super::super::{native::{self, NativeSubdivision}, primitive::{compact, record_face, remap_faces}};
use feathrise_editor_mesh_model::geometry::WorldMesh;
use bevy::math::{DMat4, DVec3, Mat4, Vec3};
use feathrise_editor_animation_model::data::{PrimitiveVertexSource, VertexSource};
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};

pub(in super::super::super) fn shape_native_checked(
    primitives: &[(Vec<Vec3>, Vec<u32>)], mesh: &WorldMesh, world: Mat4, action: ShapeEdit,
    kind: MeshElementKind, selected: &MeshSelection, distance: f32, morph_offsets: Option<&[Option<Vec<Vec3>>]>,
    cancel: &AtomicBool,
) -> Result<NativeSubdivision, String> {
    if matches!(action, ShapeEdit::RecalculateNormals | ShapeEdit::FlipNormals) {
        return orient(primitives, mesh, world, action == ShapeEdit::FlipNormals, kind, selected, morph_offsets, cancel);
    }
    if matches!(action, ShapeEdit::Retopologize | ShapeEdit::RotateEdge) {
        return super::super::retopology::native(primitives, mesh, world, action, kind, selected, morph_offsets, cancel);
    }
    let work = native::source_work(primitives, mesh, morph_offsets, cancel)?;
    if action == ShapeEdit::SubdivisionSurface {
        return super::super::subdivision_surface::subdivide_native(primitives, mesh, world, &work, morph_offsets, cancel);
    }
    if action == ShapeEdit::ShadeSmooth {
        // 只指明跨 UV/材质缝的几何点，不把顶点合并成同一个属性角。显示和保存均按此映射重建方向。
        let mut output = native::original_topology(primitives, cancel)?;
        let ids = mesh.source_vertices();
        for (vertex, &point) in output.iter_mut().flat_map(|p| p.vertices.iter_mut()).zip(ids) {
            check_cancel(cancel)?;
            let VertexSource::Original(index) = vertex else { unreachable!() };
            *vertex = VertexSource::Smooth { source: *index, point };
        }
        mesh.write_face_groups(&mut output, cancel)?;
        let mesh = Arc::new(native::output_mesh(&output, morph_offsets, world, cancel)?);
        return Ok(NativeSubdivision { primitives: Arc::new(output), mesh, selected: selected.clone() });
    }
    let transform = DMat4::from_cols_array(&world.to_cols_array().map(f64::from));
    let changes = changes(&work, action, kind, selected, distance, |v| transform.transform_vector3(v), cancel)?;
    let faces = mesh.source_faces();
    let mut output = native::original_topology(primitives, cancel)?;
    mesh.write_face_groups(&mut output, cancel)?;
    let mut offsets = morph_offsets.map(<[Option<Vec<Vec3>>]>::to_vec);
    if !changes.caps.is_empty() {
        let needed: HashSet<_> = changes.caps.iter().flatten().copied().collect();
        let mut boundary = HashMap::<usize, Vec<PrimitiveVertexSource>>::new();
        for (i, origin) in faces.iter().enumerate() {
            check_cancel(cancel)?;
            let face = mesh.native_triangle(i).ok_or("新面缺少原始三角")?;
            for (&v, index) in face.iter().zip(origin.corners) {
                if !needed.contains(&v) { continue; }
                let source = PrimitiveVertexSource { primitive: origin.primitive, weights: vec![(index, 1.0)] };
                let entries = boundary.entry(v).or_default();
                if !entries.contains(&source) { entries.push(source); }
            }
        }
        native::append_caps(&mut output, &mut offsets, changes.caps, &work, &boundary, primitives, morph_offsets, cancel)?;
    }
    let mut copies = HashMap::new();
    for id in changes.mirrored {
        check_cancel(cancel)?;
        let range = mesh.face_triangle_range(id).ok_or("镜像面已失效")?;
        let p = faces[range.start].primitive;
        let part = &mut output[p];
        let mut ring = work.faces[id].clone();
        ring[1..].reverse();
        let mirrored = range.clone().map(|i| {
            let [a,b,c] = mesh.native_triangle(i).unwrap();
            [a,c,b]
        }).collect::<Vec<_>>();
        record_face(part, p, &ring, &mirrored)?;
        for v in faces[range].iter().flat_map(|source| {
            let [a,b,c] = source.corners;
            [a,c,b]
        }) {
            let index = match copies.entry((p, v)) {
                std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
                std::collections::hash_map::Entry::Vacant(entry) => {
                    let index = u32::try_from(part.positions.len()).map_err(|_| "镜像顶点超出 GLB 格式范围")?;
                    part.positions.push(super::reflect(part.positions[v].as_dvec3()).as_vec3());
                    if let Some(values) = offsets.as_mut().and_then(|offsets| offsets[p].as_mut()) {
                        values.push(super::reflect(values[v].as_dvec3()).as_vec3());
                    }
                    part.vertices.push(VertexSource::MirroredX(v));
                    *entry.insert(index)
                }
            };
            part.indices.push(index);
        }
    }
    if !changes.removed.is_empty() || action == ShapeEdit::Delete || !changes.groups.is_empty() {
        let mapping = mesh.source_vertices();
        let mut removed = vec![MeshSelection::default(); primitives.len()];
        for id in changes.removed.iter() {
            check_cancel(cancel)?;
            for face in mesh.face_sources(id).ok_or("删除面已失效")? { removed[face.primitive].insert(face.triangle); }
        }
        // 接缝有多个原角，合并中心按几何点计权。每个图元独立保存同一组来源，
        // 蒙皮、形态和颜色使用拓扑写回的跨图元插值，不把图元编号当成同一张顶点表。
        let mut representatives = vec![None; work.points.len()];
        let mut base = 0;
        for (p, (points, _)) in primitives.iter().enumerate() {
            for i in 0..points.len() {
                check_cancel(cancel)?;
                representatives[mapping[base + i]].get_or_insert((p, i));
            }
            base += points.len();
        }
        let mut group_at = HashMap::new();
        let mut centers = Vec::new();
        for group in changes.groups {
            let mut sources = Vec::with_capacity(group.len());
            let mut center = DVec3::ZERO;
            let mut offset = DVec3::ZERO;
            for v in group {
                check_cancel(cancel)?;
                let (p, i) = representatives[v].ok_or("合并缺少原图元顶点")?;
                group_at.insert(v, centers.len());
                sources.push((p, i));
                center += primitives[p].0[i].as_dvec3();
                if let Some(values) = morph_offsets.and_then(|offsets| offsets[p].as_ref()) {
                    offset += values[i].as_dvec3();
                }
            }
            let n = sources.len() as f64;
            centers.push((sources, (center / n).as_vec3(), (offset / n).as_vec3()));
        }
        let mut base = 0;
        for (p, part) in output.iter_mut().enumerate() {
            let count = part.positions.len();
            let ids = &mapping[base..base + count];
            base += count;
            let mut remap = Vec::with_capacity(count);
            let mut welded = HashMap::new();
            let mut values = offsets.as_mut().and_then(|offsets| offsets[p].as_mut());
            for (i, source) in ids.iter().enumerate() {
                check_cancel(cancel)?;
                if let Some(&group) = group_at.get(source) {
                    let first = *welded.entry(group).or_insert(i);
                    if first == i {
                        let (sources, position, offset) = &centers[group];
                        part.vertices[i] = VertexSource::Welded(sources.clone());
                        part.positions[i] = *position;
                        if let Some(values) = values.as_mut() { values[i] = *offset; }
                        else if *offset != Vec3::ZERO { return Err("跨材质合并的形态目标不一致".into()); }
                    }
                    remap.push(first as u32);
                } else { remap.push(i as u32); }
            }
            let old = std::mem::take(&mut part.indices);
            let mut triangles = vec![None; old.len()/3];
            for (triangle, corners) in old.chunks_exact(3).enumerate() {
                check_cancel(cancel)?;
                if removed[p].contains(triangle) { continue; }
                let [a, b, c] = [corners[0], corners[1], corners[2]];
                let mapped = [a, b, c].map(|i| remap[i as usize]);
                if a != b && a != c && b != c &&
                    (mapped[0] == mapped[1] || mapped[0] == mapped[2] || mapped[1] == mapped[2]) { continue; }
                triangles[triangle] = Some(part.indices.len()/3);
                part.indices.extend_from_slice(&mapped);
            }
            remap_faces(part, &triangles);
            if part.indices.is_empty() { return Err("这会清空一个材质图元，请保留至少一个面".into()); }
            compact(part, &primitives[p], values, None, cancel, |i| remap[i] != i as u32
                || action == ShapeEdit::Delete && kind == MeshElementKind::Vertex && selected.contains(ids[i]))?;
        }
    }
    let mesh = Arc::new(native::output_mesh(&output, offsets.as_deref(), world, cancel)?);
    if mesh.faces().is_empty() { return Err("操作后没有可编辑的三角面".into()); }
    Ok(NativeSubdivision { primitives: Arc::new(output), mesh, selected: MeshSelection::default() })
}

/// 手动翻面只复制被选区两侧共用的属性角。重算则始终沿用原顶点，用相同三角和对角线修正方向。
fn orient(primitives: &[(Vec<Vec3>, Vec<u32>)], mesh: &WorldMesh, world: Mat4, manual: bool,
    kind: MeshElementKind, selected: &MeshSelection, morph_offsets: Option<&[Option<Vec<Vec3>>]>,
    cancel: &AtomicBool) -> Result<NativeSubdivision, String> {
    if cancel.load(Ordering::Relaxed) { return Err("法线操作已取消".into()); }
    let reverse = if manual {
        if kind != MeshElementKind::Face || selected.is_empty() || !selected.fits(mesh.faces().len()) {
            return Err("请选择要翻转的面".into());
        }
        selected.clone()
    } else { crate::quality::corrections(mesh, Some(primitives), morph_offsets, cancel)? };
    let mut output = native::original_topology(primitives, cancel)?;
    mesh.write_face_groups(&mut output, cancel)?;
    let mut changed = vec![MeshSelection::default(); output.len()];
    for face in reverse.iter() {
        if cancel.load(Ordering::Relaxed) { return Err("法线操作已取消".into()); }
        for tri in mesh.face_sources(face).ok_or("翻转面缺少来源三角")? {
            changed[tri.primitive].insert(tri.triangle);
        }
    }
    let mut offsets = morph_offsets.map(<[Option<Vec<Vec3>>]>::to_vec);
    for (part_index, part) in output.iter_mut().enumerate() {
        if cancel.load(Ordering::Relaxed) { return Err("法线操作已取消".into()); }
        let reverse = &changed[part_index];
        if manual && reverse.is_empty() { continue; }
        let mut retained = vec![false; part.vertices.len()];
        if manual {
            for (i, tri) in part.indices.chunks_exact(3).enumerate() {
                if !reverse.contains(i) { for &v in tri { retained[v as usize] = true; } }
            }
        } else {
            for (i, v) in part.vertices.iter_mut().enumerate() { *v = VertexSource::Recalculated(i); }
        }
        let mut copies = HashMap::new();
        for triangle in reverse.iter() {
            if cancel.load(Ordering::Relaxed) { return Err("法线操作已取消".into()); }
            let corners = &mut part.indices[triangle*3..triangle*3+3];
            if manual {
                for corner in &mut *corners {
                    let vertex = *corner as usize;
                    if retained[vertex] {
                        let index = copies.entry(vertex).or_insert_with(|| {
                            let index = part.positions.len();
                            part.positions.push(part.positions[vertex]);
                            part.vertices.push(VertexSource::Flipped(vertex));
                            if let Some(values) = offsets.as_mut().and_then(|p| p[part_index].as_mut()) {
                                values.push(values[vertex]);
                            }
                            index
                        });
                        *corner = u32::try_from(*index).map_err(|_| "翻面结果超过 GLB 索引范围")?;
                    } else { part.vertices[vertex] = VertexSource::Flipped(vertex); }
                }
            }
            corners.swap(1, 2);
        }
        for face in &mut part.faces {
            if !reverse.contains(face.triangles[0]) { continue; }
            face.boundary[1..].reverse();
            for corner in &mut face.boundary { *corner = *corner / 3 * 3 + [0, 2, 1][*corner % 3]; }
        }
    }
    let after = Arc::new(native::output_mesh(&output, offsets.as_deref(), world, cancel)?);
    // 改正同向边后，原先拆开的属性角可能重新焊成同一工作点，边编号也会变化。
    // 原始三角仍按旧序存放，因此按源角恢复点、边；编辑面序号始终不变。
    let selected = match kind {
        MeshElementKind::Vertex if !reverse.is_empty() && !selected.is_empty() => {
            let before = mesh.source_vertices();
            let next = after.source_vertices();
            before.iter().zip(next).filter_map(|(&old,&new)| selected.contains(old).then_some(new)).collect()
        }
        MeshElementKind::Edge if !reverse.is_empty() && !selected.is_empty() => {
            let mut corners = HashSet::new();
            for edge in selected.iter() {
                for (p, i) in mesh.edge_corners(edge) {
                    let corner = if changed[p].contains(i/3) { i/3*3 + 2 - i%3 } else { i };
                    corners.insert((p, corner));
                }
            }
            (0..after.edges().len()).filter(|&edge| after.edge_corners(edge).any(|c| corners.contains(&c))).collect()
        }
        _ => selected.clone(),
    };
    Ok(NativeSubdivision { primitives: Arc::new(output), mesh: after, selected })
}
