//! 把会话中已按面角拆分的输出行交给原生建模事务，顶点属性始终从打开时的图元继承。
use bevy::math::{DVec3, Vec2, Vec3};
use feathrise_editor_animation_model::data::{EditFace, GlbStructure, PrimitiveTopologyEdit, VertexSource};
use serde::Deserialize;
use std::sync::atomic::AtomicBool;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Surface {
    pub parts: Vec<SurfacePart>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SurfacePart {
    pub primitive: usize,
    pub positions: Vec<Vec3>,
    // 每个输出行包含一组 (原行号, 贡献权重)。同一原行可以在 UV 边界上产生多个属性角。
    pub sources: Vec<Vec<(usize, f64)>>,
    pub indices: Vec<u32>,
    pub uv: Vec<Vec<Vec2>>,
    pub faces: Vec<(Vec<usize>, Vec<usize>)>,
    pub seams: Vec<usize>,
}

pub(super) fn apply(doc: &mut GlbStructure, node: usize, surface: &Surface, cancel: &AtomicBool) -> Result<(), String> {
    let mesh = doc.node(node)?.mesh.ok_or("目标节点缺少网格")?;
    let mut originals = Vec::with_capacity(surface.parts.len());
    let mut seams = Vec::new();
    let mut faces = Vec::new();
    let mut uv = Vec::new();
    for part in &surface.parts {
        let primitive = part.primitive;
        let (points, indices) = doc.primitive_geometry_cancellable(node, primitive, cancel)?;
        if part.sources.len() != part.positions.len() { return Err("作者网格顶点来源数量不符".into()); }
        let mut vertices = Vec::with_capacity(part.sources.len());
        for (source, &position) in part.sources.iter().zip(&part.positions) {
            vertices.push(match source.as_slice() {
                &[(row, 1.0)] => {
                    let old = *points.get(row).ok_or("作者网格原顶点已不存在")?;
                    if old == position { VertexSource::Original(row) }
                    else { VertexSource::Offset { source: row, offset: position - old, flipped: false } }
                }
                // 来源权重决定继承哪些属性，插点后用户继续移动的距离只作用于基础位置。
                _ => {
                    let mut origin = DVec3::ZERO;
                    for &(row, weight) in source {
                        origin += points.get(row).ok_or("作者网格插值来源越界")?.as_dvec3() * weight;
                    }
                    let offset = (position.as_dvec3() - origin).as_vec3();
                    if !offset.is_finite() { return Err("作者网格插值偏移无效".into()); }
                    VertexSource::InterpolatedOffset { weights: source.clone(), offset }
                }
            });
        }
        originals.push((points, indices, vertices));
        seams.extend(part.seams.iter().map(|&corner| (primitive, corner)));
        faces.extend(part.faces.iter().map(|(triangles, boundary)| EditFace {
            primitive, triangles: triangles.clone(), boundary: boundary.clone(),
        }));
        uv.push(part.uv.as_slice());
    }
    let edits = surface.parts.iter().zip(&originals).map(|(part, (old, indices, vertices))| PrimitiveTopologyEdit {
        primitive: part.primitive, expected_positions: old, expected_indices: indices,
        vertices, positions: &part.positions, indices: &part.indices,
    }).collect::<Vec<_>>();
    doc.replace_surface_topology(node, mesh, &edits, &uv, faces, seams, cancel)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{apply as replay, switch};
    use super::super::super::author_mesh_tests::plane;
    use feathrise_editor_animation_model::data::{MeshModifiers, tests::skin_partition_fixture};
    use serde_json::json;

    #[test]
    fn surface_layers_and_seams_follow_actual_modifier_evaluation_then_restore_the_base() {
        let cancel = AtomicBool::new(false);
        for options in [MeshModifiers { subdivisions: 1, ..Default::default() },
                        MeshModifiers { array_count: 2, spacing_mm: 3000, ..Default::default() }] {
            let source = plane(options);
            let mut base = GlbStructure::from_bytes(&source).unwrap();
            let show = MeshModifiers { show_base: true, ..options };
            switch(&mut base, 1, show, &cancel).unwrap();
            let mesh = base.node(1).unwrap().mesh.unwrap();
            let part = base.primitive_geometry(1, 0).unwrap();
            let faces = base.mesh_editing_data(mesh, std::slice::from_ref(&part), &cancel).unwrap().faces;
            let (points, indices) = part;
            let uv = points.iter().map(|v| Vec2::new(v.x, v.z) * 0.5).collect::<Vec<_>>();
            let shift = Vec2::new(0.125, -0.25);
            let uv1 = uv.iter().map(|&v| v + shift).collect::<Vec<_>>();
            let sources = (0..points.len()).map(|i| [[i, 1]]).collect::<Vec<_>>();
            // 选取沿 Z 的实际外边，不能在隐藏的三角对角线上设缝。
            let edge = (0..indices.len()).find(|&i| points[indices[i] as usize].x ==
                points[indices[i / 3 * 3 + (i + 1) % 3] as usize].x).unwrap();
            let groups = faces.iter().map(|f| (&f.triangles, &f.boundary)).collect::<Vec<_>>();
            let request = json!({"nodes":[{"node":1,"weights":[],"points":[],"surface":{"parts":[{
                "primitive":0, "positions":points, "sources":sources, "indices":indices,
                "uv":[uv,uv1], "faces":groups, "seams":[edge]
            }]}}],"skeleton":[]});
            let saved = replay(&source, serde_json::from_value(request).unwrap()).unwrap().unwrap();
            let mut doc = GlbStructure::from_bytes(&saved).unwrap();
            assert!(doc.trusted_geometry(0).unwrap());
            assert_eq!(doc.mesh_modifiers(1).unwrap(), Some(options));
            for visible in [true, false] {
                if !visible { switch(&mut doc, 1, show, &cancel).unwrap(); }
                let output = bevy::gltf::gltf::Gltf::from_slice(&doc.encode().unwrap()).unwrap();
                let primitive = output.nodes().nth(1).unwrap().mesh().unwrap().primitives().next().unwrap();
                let reader = primitive.reader(|_| output.blob.as_deref());
                let layer = |i| reader.read_tex_coords(i).unwrap().into_f32().map(Vec2::from_array).collect::<Vec<_>>();
                let (a,b) = (layer(0), layer(1));
                assert_eq!(a.len(), b.len());
                if visible {
                    assert_eq!(doc.uv_seams(1).unwrap().len(), 2);
                    assert!(a.iter().zip(b).all(|(&u,v)| u + shift == v));
                } else {
                    assert_eq!(doc.uv_seams(1).unwrap(), [(0,edge)]);
                    assert_eq!(a, uv);
                    assert_eq!(b, uv1);
                }
            }
        }
    }

    #[test]
    fn surface_message_roundtrips_a_deleted_face_and_rejects_stale_rows() {
        let mut doc = GlbStructure::from_bytes(&skin_partition_fixture::original()).unwrap();
        let cancel = AtomicBool::new(false);
        // 删掉第一个三角形，保留的三角改一个点并新增一层 UV。位置相同也不能指向错误的原行。
        let mut data: Surface = serde_json::from_value(json!({"parts":[{
            "primitive":0, "positions":[[0,0,0],[1,1,0],[-0.125,1,0]], "indices":[0,1,2],
            "sources":[[[0,1]],[[2,1]],[[3,1]]], "uv":[[[0,0],[1,1],[0,1]]], "faces":[], "seams":[1]
        }]})).unwrap();
        apply(&mut doc, 0, &data, &cancel).unwrap();
        let saved = doc.encode().unwrap();
        let mut next = GlbStructure::from_bytes(&saved).unwrap();
        assert_eq!(next.primitive_geometry(0, 0).unwrap(), (data.parts[0].positions.clone(), vec![0,1,2]));
        assert_eq!(next.primitive_uv(0, 0).unwrap().unwrap(), data.parts[0].uv[0]);
        assert_eq!(next.uv_seams(0).unwrap(), [(0,1)]);
        data.parts[0].sources[0][0].0 = 99;
        assert!(apply(&mut next, 0, &data, &cancel).is_err());
        assert_eq!(next.encode().unwrap(), saved);
    }
}
