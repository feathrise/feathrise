//! 连续面按共边分区挤出。场景与 GLB 共用边界和位移，原生侧壁保留逐角来源。

use super::{mesh::{MeshWork, chosen, edge}, native::{self, NativePrimitiveTopology, NativeSubdivision}};
use crate::authoring::mesh_edit::{
    author_affine::AuthorAffine, geometry::{NativeFaceSource, WorldMesh, native_world_mesh_morphed}, selection::MeshSelection,
};
use bevy::{math::{DMat4, DVec3}, prelude::*};
use feathrise_editor_animation_model::data::{ExtrusionSide, VertexSource};
use feathrise_scene_content::ScenePlacementRecord;
use std::{collections::HashMap, sync::Arc};

/// 初始法线和实际挤出采用同一精确面角及世界线性变换，不使用显示坐标的差值猜测。
pub(in super::super) fn extrusion_normal_native(
    primitives: &[(Vec<Vec3>, Vec<u32>)], mesh: &WorldMesh, world: Mat4, face: usize,
    morph_offsets: Option<&[Option<Vec<Vec3>>]>,
) -> Result<Vec3, String> {
    let (_, corners, offsets) = source_corners(primitives, mesh, face, morph_offsets)?;
    let transform = checked_transform(world)?;
    let points = std::array::from_fn::<_, 3, _>(|index|
        transform.transform_vector3((corners[index] + offsets[index]).as_dvec3()));
    Ok(feathrise_scene_content::extrusion_face_normal(&points)?.as_vec3())
}

/// 每个共边连通区共享一个面积加权的世界法线。内部公共边只参与连通性，不生成夹层。
struct Region {
    faces: Vec<usize>,
    boundary: Vec<(usize, usize)>, // 面号与有向边在该面中的起点
    delta: DVec3,
}

fn regions(work: &MeshWork, selected: &MeshSelection, distance: f32,
    world_vector: impl Fn(DVec3) -> DVec3) -> Result<Vec<Region>, String> {
    let faces = chosen(selected, work.faces.len())?;
    if faces.is_empty() || !distance.is_finite() { return Err("请选择需要挤出的面并输入有效距离".into()); }
    let mut owners = HashMap::new();
    let mut links = HashMap::new();
    for &id in &faces {
        let face = &work.faces[id];
        for (i, &a) in face.iter().enumerate() {
            let b = face[(i + 1) % face.len()];
            if let Some((other, j, start)) = owners.insert(edge(a, b), (id, i, a)) {
                if start == a || links.insert((other, j), id).is_some() {
                    return Err("选区含重复面、翻面或非流形边，无法确定挤出边界".into());
                }
                links.insert((id, i), other);
            }
        }
    }
    let mut visited = MeshSelection::default();
    let mut result = Vec::new();
    for seed in faces {
        if visited.contains(seed) { continue; }
        let mut region = Region { faces: vec![seed], boundary: Vec::new(), delta: DVec3::ZERO };
        visited.insert(seed);
        let mut area = DVec3::ZERO;
        let mut cursor = 0;
        while cursor < region.faces.len() {
            let id = region.faces[cursor];
            cursor += 1;
            let face = &work.faces[id];
            let origin = work.points[face[0]];
            for (i, &a) in face.iter().enumerate() {
                let b = face[(i + 1) % face.len()];
                area += world_vector(work.points[a] - origin).cross(world_vector(work.points[b] - origin));
                if let Some(&other) = links.get(&(id, i)) {
                    if !visited.contains(other) { region.faces.push(other); visited.insert(other); }
                } else { region.boundary.push((id, i)); }
            }
        }
        if region.boundary.is_empty() { return Err("请只选取有外沿的面区，不能挤出整个闭壳".into()); }
        region.delta = area.try_normalize().ok_or("选区法线相互抵消，请分区挤出")? * f64::from(distance);
        result.push(region);
    }
    Ok(result)
}

pub(in super::super) fn extrude_record(before: &ScenePlacementRecord, selected: &MeshSelection,
    distance: f32, world: Option<Mat4>) -> Result<ScenePlacementRecord, String> {
    if distance == 0.0 { return Ok(before.clone()); }
    let space = AuthorAffine::new(before, world)?;
    let mut work = MeshWork::from_local_record_in(before, world)?;
    let regions = regions(&work, selected, distance, |v| space.vector(v))?;
    for region in regions {
        let delta = space.local_vector(region.delta);
        if delta.round() == DVec3::ZERO { return Ok(before.clone()); }
        let mut moved = HashMap::new();
        for &id in &region.faces {
            for i in 0..work.faces[id].len() {
                let v = work.faces[id][i];
                if let std::collections::hash_map::Entry::Vacant(entry) = moved.entry(v) {
                    entry.insert(work.push_point(work.points[v] + delta)?);
                }
            }
        }
        for (id, i) in region.boundary {
            let face = &work.faces[id];
            let (a, b) = (face[i], face[(i + 1) % face.len()]);
            work.faces.push(vec![a, b, moved[&b], moved[&a]]);
        }
        // 顶帽保留面号，确认后继续 E 时仍命中原区域。
        for id in region.faces {
            for v in &mut work.faces[id] { *v = moved[v]; }
        }
    }
    work.finish_local(before)
}

pub(in super::super) fn extrude_native(
    primitives: &[(Vec<Vec3>, Vec<u32>)], mesh: &WorldMesh, world: Mat4, selected: &MeshSelection, distance: f32,
    morph_offsets: Option<&[Option<Vec<Vec3>>]>,
) -> Result<Option<NativeSubdivision>, String> {
    if distance == 0.0 { return Ok(None); }
    let transform = checked_transform(world)?;
    let work = native::source_work(primitives, mesh, morph_offsets)?;
    let regions = regions(&work, selected, distance, |v| transform.transform_vector3(v))?;
    let faces = mesh.source_faces().ok_or("当前不是原生网格")?;
    let mut result = native::original_topology(primitives);
    let mut offsets = morph_offsets.map(<[Option<Vec<Vec3>>]>::to_vec);
    let mut added = vec![0; primitives.len()];
    for region in regions {
        // 静置形态决定法线，实际偏移只加在基础 POSITION 上。共享顶点按源角复用，不能跨 UV 接缝合并。
        let delta = transform.inverse().transform_vector3(region.delta).as_vec3();
        if !delta.is_finite() || delta == Vec3::ZERO { return Err("挤出距离超出浮点精度".into()); }
        let mut caps = HashMap::new();
        for id in region.faces {
            let NativeFaceSource { primitive, corners, triangle } = faces[id];
            let output = &mut result[primitive];
            if output.indices.get(triangle * 3..triangle * 3 + 3) != Some(&corners.map(|v| v as u32)[..]) {
                return Err("所选原图元三角已变化".into());
            }
            for (i, corner) in corners.into_iter().enumerate() {
                let index = match caps.entry((primitive, corner)) {
                    std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        let index = u32::try_from(output.positions.len()).map_err(|_| "顶点索引超出 GLB 范围")?;
                        append_corner(output, &mut offsets, primitive, corner, delta, None)?;
                        *entry.insert(index)
                    }
                };
                output.indices[triangle * 3 + i] = index;
            }
        }
        for (id, i) in region.boundary {
            let NativeFaceSource { primitive, corners, .. } = faces[id];
            let output = &mut result[primitive];
            let start = u32::try_from(output.positions.len()).map_err(|_| "顶点索引超出 GLB 范围")?;
            start.checked_add(3).ok_or("顶点索引超出 GLB 范围")?;
            let quad = [start, start + 1, start + 2, start + 3];
            let (a, b) = (corners[i], corners[(i + 1) % 3]);
            for (j, corner) in [a, b, b, a].into_iter().enumerate() {
                append_corner(output, &mut offsets, primitive, corner, if j < 2 { Vec3::ZERO } else { delta },
                    Some(ExtrusionSide { corners: quad, corner: j as u8 }))?;
            }
            output.indices.extend_from_slice(&[quad[0], quad[1], quad[2], quad[0], quad[2], quad[3]]);
            added[primitive] += 2;
        }
    }
    for (p, part) in result.iter_mut().enumerate() {
        part.compact(&primitives[p], offsets.as_mut().and_then(|values| values[p].as_mut()), |_| false);
    }
    // 每个图元在自己的索引尾部追加侧壁，后续图元的顶帽序号因此需要平移。
    let mut preceding = 0;
    for count in &mut added { preceding += *count; *count = preceding - *count; }
    let selected = selected.iter().map(|id| id + added[faces[id].primitive]).collect();
    let candidate = result.iter().map(|part| (part.positions.clone(), part.indices.clone())).collect::<Vec<_>>();
    let candidate = Arc::new(native_world_mesh_morphed(&candidate, offsets.as_deref(), world)?);
    if candidate.faces().len() != faces.len() + preceding { return Err("挤出会产生退化面，请调整距离或选择".into()); }
    Ok(Some(NativeSubdivision { primitives: Arc::new(result), mesh: candidate, selected }))
}

fn append_corner(output: &mut NativePrimitiveTopology, offsets: &mut Option<Vec<Option<Vec<Vec3>>>>,
    primitive: usize, corner: usize, delta: Vec3, side: Option<ExtrusionSide>) -> Result<(), String> {
    let point = output.positions[corner];
    let moved = point + delta;
    if !moved.is_finite() || delta != Vec3::ZERO && moved == point {
        return Err("挤出距离无法在当前浮点精度下形成完整侧面".into());
    }
    output.positions.push(moved);
    output.vertices.push(VertexSource::Extruded { source: Box::new(VertexSource::Original(corner)), offset: delta, side });
    if let Some(values) = offsets.as_mut().and_then(|values| values[primitive].as_mut()) {
        values.push(values[corner]);
    }
    Ok(())
}

/// 输入帧只核对所选图元与三个角，不能为法线扫描整个大网格。
fn source_corners(
    primitives: &[(Vec<Vec3>, Vec<u32>)], mesh: &WorldMesh, face: usize,
    morph_offsets: Option<&[Option<Vec<Vec3>>]>,
) -> Result<(NativeFaceSource, [Vec3; 3], [Vec3; 3]), String> {
    if morph_offsets.is_some_and(|offsets| offsets.len() != primitives.len()) {
        return Err("静置形态的图元数量不一致".into());
    }
    let source = *mesh.source_faces().and_then(|faces| faces.get(face)).ok_or("所选面已失效")?;
    let points = &primitives.get(source.primitive).ok_or("原图元已失效")?.0;
    let morph = morph_offsets.and_then(|offsets| offsets[source.primitive].as_deref());
    if morph.is_some_and(|offsets| offsets.len() != points.len()) {
        return Err("静置形态的顶点数量不一致".into());
    }
    let corners = source.corners.map(|index| points.get(index).copied().ok_or("原面角已失效"));
    let [a, b, c] = corners;
    let corners = [a?, b?, c?];
    let offsets = source.corners.map(|index| morph.map_or(Vec3::ZERO, |values| values[index]));
    if corners.iter().zip(offsets).any(|(point, offset)| !(*point + offset).is_finite()) {
        return Err("静置形态包含无效坐标".into());
    }
    Ok((source, corners, offsets))
}

fn checked_transform(world: Mat4) -> Result<DMat4, String> {
    let transform = DMat4::from_cols_array(&world.to_cols_array().map(f64::from));
    if !transform.is_finite() || !transform.inverse().is_finite() {
        return Err("网格节点世界变换无效或不可逆".into());
    }
    Ok(transform)
}

#[cfg(test)]
#[path = "native_morph_extrusion_tests.rs"]
mod morph_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authoring::mesh_edit::geometry::native_world_mesh;

    #[test]
    fn extrusion_splits_side_corners_and_preserves_other_primitive_under_shear() {
        let primitives = vec![
            (vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![0, 1, 2]),
            (vec![Vec3::X, Vec3::ZERO, -Vec3::Y], vec![0, 1, 2]),
        ];
        let world = Mat4::from_cols(Vec4::new(-2.0, 0.0, 0.0, 0.0), Vec4::new(0.4, 3.0, 0.0, 0.0),
            Vec4::new(0.2, 0.3, 0.5, 0.0), Vec4::new(4.0, 5.0, 6.0, 1.0));
        let mesh = native_world_mesh(&primitives, world).unwrap();
        let normal = extrusion_normal_native(&primitives, &mesh, world, 0, None).unwrap();
        let result = extrude_native(&primitives, &mesh, world, &MeshSelection::single(0), 0.25, None).unwrap().unwrap();
        let changed = &result.primitives[0];
        assert_eq!((changed.positions.len(), changed.indices.len()), (15, 21));
        assert_eq!(&changed.indices[..3], &[0, 1, 2]);
        assert_eq!(result.primitives[1].positions, primitives[1].0);
        assert_eq!(result.primitives[1].indices, primitives[1].1);
        assert_eq!(result.selected, MeshSelection::single(0));
        for corner in 0..3 {
            let delta = world.transform_vector3(changed.positions[corner] - primitives[0].0[corner]);
            assert!((delta - normal * 0.25).length() < 1e-6);
            assert!(matches!(&changed.vertices[corner], VertexSource::Extruded { source, side: None, .. }
                if **source == VertexSource::Original(corner)));
        }
        for side in 0..3 {
            let start = 3 + side * 4;
            let quad = [start as u32, (start + 1) as u32, (start + 2) as u32, (start + 3) as u32];
            assert_eq!(&changed.indices[3 + side * 6..9 + side * 6],
                &[quad[0], quad[1], quad[2], quad[0], quad[2], quad[3]]);
            for corner in 0..4 {
                assert!(matches!(&changed.vertices[start + corner],
                    VertexSource::Extruded { side: Some(ExtrusionSide { corners, corner: number }), .. }
                        if *corners == quad && *number == corner as u8));
            }
        }
    }

    #[test]
    fn extrusion_changes_only_selected_occurrence_of_duplicate_triangle() {
        let primitive = (vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![0, 1, 2, 0, 1, 2]);
        let mesh = native_world_mesh(std::slice::from_ref(&primitive), Mat4::IDENTITY).unwrap();
        let result = extrude_native(std::slice::from_ref(&primitive), &mesh, Mat4::IDENTITY, &MeshSelection::single(1), 0.5, None)
            .unwrap().unwrap();
        assert_eq!(&result.primitives[0].indices[..6], &[0, 1, 2, 3, 4, 5]);
        assert_eq!(result.selected, MeshSelection::single(1));
        assert!(extrude_native(&[primitive], &mesh, Mat4::IDENTITY, &MeshSelection::single(1), 0.0, None).unwrap().is_none());
    }
}
