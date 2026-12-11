//! 将公共单面挤出结果映射回各 GLB 图元；侧壁各角保留独立来源，避免覆盖接缝属性。

use super::native::{NativePrimitiveTopology, NativeSubdivision};
use crate::authoring::mesh_edit::{
    geometry::{NativeFaceSource, WorldMesh, native_world_mesh_morphed}, selection::MeshSelection,
};
use bevy::{math::DMat4, prelude::*};
use feathrise_editor_animation_model::data::{ExtrusionSide, VertexSource};
use std::sync::Arc;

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

pub(in super::super) fn extrude_native(
    primitives: &[(Vec<Vec3>, Vec<u32>)], mesh: &WorldMesh, world: Mat4, face: usize, distance: f32,
    morph_offsets: Option<&[Option<Vec<Vec3>>]>,
) -> Result<Option<NativeSubdivision>, String> {
    if distance == 0.0 { return Ok(None); }
    let faces = mesh.source_faces().ok_or("当前不是原生网格")?;
    let (source, corners, corner_offsets) = source_corners(primitives, mesh, face, morph_offsets)?;
    let (points, indices) = primitives.get(source.primitive).ok_or("原图元已失效")?;
    let transform = checked_transform(world)?;
    // 【需求设计】距离和法线来自默认形态画面；基础 POSITION 仅写回同一位移。
    let world_points = std::array::from_fn::<_, 3, _>(|index|
        transform.transform_vector3((corners[index] + corner_offsets[index]).as_dvec3()));
    let extrusion = feathrise_scene_content::extrude_face(
        &world_points, &source.corners, points.len(), f64::from(distance),
    )?;
    let delta = transform.inverse().transform_vector3(extrusion.delta).as_vec3();
    if !delta.is_finite() { return Err("挤出结果超出浮点坐标范围".into()); }
    let moved = corners.map(|point| point + delta);
    if moved == corners { return Ok(None); }
    if moved.iter().zip(corners).any(|(after, before)| *after == before || !after.is_finite()) {
        return Err("挤出距离无法在当前浮点精度下形成完整侧面".into());
    }

    let mut result = primitives.iter().map(|(points, indices)| NativePrimitiveTopology {
        vertices: (0..points.len()).map(VertexSource::Original).collect(),
        positions: points.clone(), indices: indices.clone(),
    }).collect::<Vec<_>>();
    let mut output_offsets = morph_offsets.map(<[Option<Vec<Vec3>>]>::to_vec);
    let part_offsets = output_offsets.as_mut().and_then(|offsets| offsets[source.primitive].as_mut());
    let output = &mut result[source.primitive];
    // 同一索引三角允许重复出现，沿原图元顺序逐项定位，不能只查找第一个相同角组。
    let mut cursor = 0;
    let mut source_start = None;
    for (index, original) in faces.iter().enumerate().filter(|(_, original)| original.primitive == source.primitive) {
        let expected = original.corners.map(|corner| corner as u32);
        loop {
            let triangle = indices.get(cursor..cursor + 3).ok_or("原面索引已变化")?;
            let start = cursor;
            cursor += 3;
            if triangle == expected.as_slice() {
                if index == face { source_start = Some(start); }
                break;
            }
        }
        if source_start.is_some() { break; }
    }
    let source_start = source_start.ok_or("原面身份已变化")?;
    let cap = extrusion.cap.iter().map(|&index| u32::try_from(index).map_err(|_| "顶点索引超出 GLB 范围"))
        .collect::<Result<Vec<_>, _>>()?;
    let mut part_offsets = part_offsets;
    for (corner, &position) in moved.iter().enumerate() {
        output.vertices.push(VertexSource::Extruded {
            source: Box::new(VertexSource::Original(source.corners[corner])), offset: delta, side: None,
        });
        output.positions.push(position);
        if let Some(values) = part_offsets.as_mut() { values.push(corner_offsets[corner]); }
    }
    output.indices[source_start..source_start + 3].copy_from_slice(&cap);
    for side in 0..source.corners.len() {
        let next = (side + 1) % source.corners.len();
        let start = u32::try_from(output.positions.len()).map_err(|_| "顶点索引超出 GLB 范围")?;
        let quad = [start, start.checked_add(1).ok_or("顶点索引超出 GLB 范围")?,
            start.checked_add(2).ok_or("顶点索引超出 GLB 范围")?,
            start.checked_add(3).ok_or("顶点索引超出 GLB 范围")?];
        let old = [side, next, next, side];
        let offsets = [Vec3::ZERO, Vec3::ZERO, delta, delta];
        for corner in 0..4 {
            output.positions.push(corners[old[corner]] + offsets[corner]);
            if let Some(values) = part_offsets.as_mut() { values.push(corner_offsets[old[corner]]); }
            output.vertices.push(VertexSource::Extruded {
                source: Box::new(VertexSource::Original(source.corners[old[corner]])),
                offset: offsets[corner], side: Some(ExtrusionSide { corners: quad, corner: corner as u8 }),
            });
        }
        output.indices.extend_from_slice(&[quad[0], quad[1], quad[2], quad[0], quad[2], quad[3]]);
    }
    let candidate = result.iter().map(|part| (part.positions.clone(), part.indices.clone())).collect::<Vec<_>>();
    let candidate = Arc::new(native_world_mesh_morphed(&candidate, output_offsets.as_deref(), world)?);
    Ok(Some(NativeSubdivision { primitives: Arc::new(result),
        mesh: candidate, selected: MeshSelection::single(face) }))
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
        let result = extrude_native(&primitives, &mesh, world, 0, 0.25, None).unwrap().unwrap();
        let changed = &result.primitives[0];
        assert_eq!((changed.positions.len(), changed.indices.len()), (18, 21));
        assert_eq!(&changed.indices[..3], &[3, 4, 5]);
        assert_eq!(result.primitives[1].positions, primitives[1].0);
        assert_eq!(result.primitives[1].indices, primitives[1].1);
        assert_eq!(result.selected, MeshSelection::single(0));
        for corner in 0..3 {
            let delta = world.transform_vector3(changed.positions[3 + corner] - primitives[0].0[corner]);
            assert!((delta - normal * 0.25).length() < 1e-6);
            assert!(matches!(&changed.vertices[3 + corner], VertexSource::Extruded { source, side: None, .. }
                if **source == VertexSource::Original(corner)));
        }
        for side in 0..3 {
            let start = 6 + side * 4;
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
        let result = extrude_native(std::slice::from_ref(&primitive), &mesh, Mat4::IDENTITY, 1, 0.5, None)
            .unwrap().unwrap();
        assert_eq!(&result.primitives[0].indices[..6], &[0, 1, 2, 3, 4, 5]);
        assert_eq!(result.selected, MeshSelection::single(1));
        assert!(extrude_native(&[primitive], &mesh, Mat4::IDENTITY, 1, 0.0, None).unwrap().is_none());
    }
}
