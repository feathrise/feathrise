//! 局部重拓扑采用三角形重心加点、共面内边换向。跨折痕或属性缝不换边，保留输入表面的边界。

use super::super::{
    geometry::WorldMesh,
    selection::MeshSelection,
    types::{MeshElementKind, ShapeEdit},
};
use super::{
    mesh::{MeshWork, chosen, edge, triangulate},
    native as glb,
};
use bevy::math::{DVec3, Mat4, Vec3};
use feathrise_editor_animation_model::data::VertexSource;
use feathrise_scene_content::ScenePlacementRecord;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

#[derive(Default)]
struct Region {
    faces: MeshSelection,
    edges: HashSet<[usize; 2]>,
    seams: HashSet<[usize; 2]>,
}

/// 只有新旧两个三角对都同向且共面时，换边才会覆盖完全相同的表面。凹四边形禁止换边。
fn flippable(points: &[DVec3], quad: [usize; 4]) -> bool {
    let [a, b, c, d] = quad.map(|i| points[i]);
    let normal = (b - a).cross(c - a);
    let other = (a - b).cross(d - b);
    normal.dot(other) > 0.0
        && normal.cross(other).length_squared()
            <= 1e-12 * normal.length_squared() * other.length_squared()
        && normal.dot((d - c).cross(b - c)) > 0.0
        && normal.dot((c - d).cross(a - d)) > 0.0
}

fn center(points: &[DVec3], [a, b, c]: [usize; 3]) -> DVec3 {
    (points[a] + points[b] + points[c]) / 3.0
}

/// 只在原三角面内增加顶点。返回其三个插值来源，供原生属性和静置形态同步重建。
fn rebuild(
    work: &mut MeshWork,
    region: Region,
    mut displayed: Option<Vec<DVec3>>,
) -> Result<Vec<[usize; 3]>, String> {
    let automatic = !region.faces.is_empty();
    let mut centers = Vec::new();
    let mut adjacent = HashMap::<[usize; 2], Vec<(usize, [usize; 3])>>::new();
    let mut occupied = HashSet::new();
    for (id, face) in std::mem::take(&mut work.faces).into_iter().enumerate() {
        for (&a, &b) in face.iter().zip(face.iter().cycle().skip(1)) {
            let key = edge(a, b);
            occupied.insert(key);
            if region.edges.contains(&key) {
                if face.len() != 3 {
                    return Err("翻转共边需要两侧都是三角面".into());
                }
                let c = *face
                    .iter()
                    .find(|&&i| i != a && i != b)
                    .ok_or("待翻转的三角面退化")?;
                adjacent
                    .entry(key)
                    .or_default()
                    .push((work.faces.len(), [a, b, c]));
            }
        }
        if !region.faces.contains(id) {
            work.faces.push(face);
            continue;
        }
        for triangle @ [a, b, c] in triangulate(&face, &work.points)? {
            let mid = work.push_point(center(&work.points, triangle))?;
            if let Some(displayed) = displayed.as_mut() {
                displayed.push(center(displayed, triangle));
            }
            centers.push(triangle);
            for [u, v] in [[a, b], [b, c], [c, a]] {
                adjacent
                    .entry(edge(u, v))
                    .or_default()
                    .push((work.faces.len(), [u, v, mid]));
                work.faces.push(vec![u, v, mid]);
            }
        }
    }
    if !automatic && region.edges.len() != adjacent.len() {
        return Err("选中边已经不在原三角表中".into());
    }
    let mut changed = HashSet::new();
    for (key, pair) in adjacent {
        // 接缝仅阻止换向。沿缝的细分三角仍须全部生成，不能在表面留下孔洞。
        if region.seams.contains(&key) { continue; }
        let &[(left, [a, b, c]), (right, [v, u, d])] = pair.as_slice() else {
            if automatic {
                continue;
            }
            return Err("请选择两个三角面之间的共边，不能跨越边界、材质或 UV 接缝".into());
        };
        let quad = [a, b, c, d];
        if a != u
            || b != v
            || occupied.contains(&edge(c, d))
            || !flippable(&work.points, quad)
            || displayed
                .as_ref()
                .is_some_and(|points| !flippable(points, quad))
        {
            if automatic {
                continue;
            }
            return Err("两面须构成共面凸四边形，且新对角线不能已存在".into());
        }
        if !changed.insert(left) || !changed.insert(right) {
            return Err("多条待翻转边不能共用同一个三角面".into());
        }
        // 两个原三角的外边顺序不变，仅将 a-b 替换为 c-d。
        work.faces[left] = vec![c, d, b];
        work.faces[right] = vec![d, c, a];
        occupied.insert(edge(c, d));
    }
    Ok(centers)
}

pub(super) fn record(
    record: &ScenePlacementRecord,
    mut work: MeshWork,
    action: ShapeEdit,
    kind: MeshElementKind,
    selected: &MeshSelection,
) -> Result<ScenePlacementRecord, String> {
    if let Some(reason) = action.unavailable(kind, selected.len()) {
        return Err(reason.into());
    }
    let mut region = Region::default();
    if action == ShapeEdit::Retopologize {
        chosen(selected, work.faces.len())?;
        region.faces = selected.clone();
    } else {
        for i in chosen(selected, work.edges.len())? {
            let [a, b] = work.edges[i];
            region.edges.insert(edge(a, b));
        }
    }
    rebuild(&mut work, region, None)?;
    work.finish_local(record)
}

pub(super) fn native(
    primitives: &[(Vec<Vec3>, Vec<u32>)],
    mesh: &WorldMesh,
    world: Mat4,
    action: ShapeEdit,
    kind: MeshElementKind,
    selected: &MeshSelection,
    offsets: Option<&[Option<Vec<Vec3>>]>,
) -> Result<glb::NativeSubdivision, String> {
    if let Some(reason) = action.unavailable(kind, selected.len()) {
        return Err(reason.into());
    }
    let source = mesh.source_faces().ok_or("重拓扑缺少原生面映射")?;
    let mut regions = (0..primitives.len())
        .map(|_| Region::default())
        .collect::<Vec<_>>();
    // 标记接缝尚未展开时属性角仍共用，自动换边和手动翻边都需保护这条边。
    for &(part, corner) in mesh.seam_corners() {
        let indices = &primitives[part].1;
        let next = corner / 3 * 3 + (corner + 1) % 3;
        regions[part].seams.insert(edge(indices[corner] as usize, indices[next] as usize));
    }
    for id in chosen(selected, mesh.count(kind))? {
        if action == ShapeEdit::Retopologize {
            for face in mesh.face_sources(id).ok_or("重拓扑面已失效")? {
                regions[face.primitive].faces.insert(face.triangle);
            }
        } else {
            let adjacent = mesh.edge_faces(id).collect::<Vec<_>>();
            let &[face, _] = adjacent.as_slice() else {
                return Err("所选共边必须恰好连接两个面".into());
            };
            if adjacent.iter().any(|&id| mesh.faces()[id].indices().len()!=3) {
                return Err("翻转共边需要两侧都是三角面".into());
            }
            let origin = mesh.face_sources(face).unwrap()[0];
            let corners = mesh.faces()[face].indices();
            let [a, b] = mesh.edges()[id].map(|v| {
                let local = corners
                    .iter()
                    .position(|&i| i as usize == v)
                    .expect("相邻三角面包含共边");
                origin.corners[local]
            });
            if regions[origin.primitive].seams.contains(&edge(a, b)) {
                return Err("不能翻转已标记的 UV 接缝".into());
            }
            regions[origin.primitive].edges.insert(edge(a, b));
        }
    }
    let mut output = glb::original_topology(primitives);
    mesh.write_face_groups(&mut output)?;
    let mut revised = offsets.map(<[Option<Vec<Vec3>>]>::to_vec);
    let mut expected = source.len();
    for (p, region) in regions.into_iter().enumerate() {
        if region.faces.is_empty() && region.edges.is_empty() {
            continue;
        }
        let part = &mut output[p];
        // 按真实属性角而非焊接后的工作点建邻接，UV 缝和材质分界自然是不能换向的边界。
        let mut work = MeshWork {
            points: part.positions.iter().map(|v| v.as_dvec3()).collect(),
            faces: part
                .indices
                .chunks_exact(3)
                .map(|f| f.iter().map(|&v| v as usize).collect())
                .collect(),
            edges: Vec::new(),
            quantized: false,
        };
        let mut morph = revised.as_mut().and_then(|all| all[p].as_mut());
        let displayed = morph.as_ref().map(|values| {
            work.points
                .iter()
                .zip(values.iter())
                .map(|(&point, delta)| point + delta.as_dvec3())
                .collect()
        });
        let mut next = 0;
        let remap = (0..work.faces.len()).map(|t| {
            if region.faces.contains(t) { next += 3; None } else { next += 1; Some(next-1) }
        }).collect::<Vec<_>>();
        part.remap_faces(&remap);
        let centers = rebuild(&mut work, region, displayed)?;
        expected += centers.len() * 2;
        for tri @ [a, b, c] in centers {
            let index = part.positions.len();
            u32::try_from(index).map_err(|_| "重拓扑结果超出 GLB 索引范围")?;
            part.positions.push(work.points[index].as_vec3());
            part.vertices.push(VertexSource::Interpolated(
                tri.map(|i| (i, 1.0 / 3.0)).to_vec(),
            ));
            if let Some(values) = morph.as_deref_mut() {
                values.push(
                    ((values[a].as_dvec3() + values[b].as_dvec3() + values[c].as_dvec3()) / 3.0)
                        .as_vec3(),
                );
            }
        }
        part.indices = work.faces.into_iter().flatten().map(|i| i as u32).collect();
    }
    let mesh = glb::output_mesh(&output, revised.as_deref(), world)?;
    if mesh.source_faces().map_or(0, |faces| faces.len()) != expected {
        return Err("重拓扑产生了退化面，请先清理网格".into());
    }
    Ok(glb::NativeSubdivision {
        primitives: Arc::new(output),
        mesh: Arc::new(mesh),
        selected: MeshSelection::default(),
    })
}

#[cfg(test)]
mod tests {
    use super::super::super::geometry::{native_world_mesh, native_world_mesh_morphed};
    use super::*;

    fn square() -> (Vec<Vec3>, Vec<u32>) {
        (
            vec![Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::X + Vec3::Y],
            vec![0, 1, 2, 2, 1, 3],
        )
    }

    #[test]
    fn marked_diagonal_is_protected_before_unwrap() {
        let parts = [square()];
        let editing = feathrise_editor_animation_model::data::MeshEditingData {
            seams: vec![(0, 1), (0, 3)], ..Default::default()
        };
        let mesh = crate::authoring::mesh_edit::mesh_geometry::native_edit_mesh(
            &parts, None, Mat4::IDENTITY, Arc::new(editing)).unwrap();
        let edge = mesh.edges().iter().position(|e| *e == [1, 2]).unwrap();
        assert_eq!(mesh.edge_corners(edge).collect::<Vec<_>>(), mesh.seam_corners());
        assert!(!mesh.can_join_edge(0, 1));
        assert!(!mesh.can_join_edge(1, 0));
        assert!(native(&parts, &mesh, Mat4::IDENTITY, ShapeEdit::RotateEdge, MeshElementKind::Edge,
            &MeshSelection::single(edge), None).is_err());
        let result = native(&parts, &mesh, Mat4::IDENTITY, ShapeEdit::Retopologize,
            MeshElementKind::Face, &MeshSelection::all(2), None).unwrap();
        assert_eq!(result.primitives[0].indices.len(), 6 * 3);
        assert!(result.mesh.edges().contains(&[1, 2]));
    }

    #[test]
    fn manual_flip_changes_only_the_diagonal_and_rejects_folds_and_split_uv_corners() {
        let part = square();
        let mut folded = part.clone();
        folded.0[3].z = 0.1;
        let seam = (
            vec![
                Vec3::ZERO,
                Vec3::X,
                Vec3::Y,
                Vec3::Y,
                Vec3::X,
                Vec3::X + Vec3::Y,
            ],
            vec![0, 1, 2, 3, 4, 5],
        );
        let flip = |p: (Vec<Vec3>, Vec<u32>)| {
            let m = native_world_mesh(std::slice::from_ref(&p), Mat4::IDENTITY).unwrap();
            let diagonal = m.edges().iter().position(|e| *e == [1, 2]).unwrap();
            native(
                &[p],
                &m,
                Mat4::IDENTITY,
                ShapeEdit::RotateEdge,
                MeshElementKind::Edge,
                &MeshSelection::single(diagonal),
                None,
            )
        };
        let result = flip(part.clone()).unwrap();
        assert_eq!(result.primitives[0].positions, part.0);
        assert!(result.mesh.edges().contains(&[0, 3]));
        assert!(!result.mesh.edges().contains(&[1, 2]));
        assert!(flip(folded).is_err());
        assert!(flip(seam).is_err());
    }

    #[test]
    fn retopology_interpolates_source_corners_and_respects_visible_morph_creases() {
        let part = square();
        for fold in [true, false] {
            let offsets = [Some(vec![
                Vec3::Z,
                Vec3::Z,
                Vec3::Z,
                Vec3::Z * if fold { 2.0 } else { 1.0 },
            ])];
            let parts = std::slice::from_ref(&part);
            let m = native_world_mesh_morphed(parts, Some(&offsets), Mat4::IDENTITY).unwrap();
            let result = native(
                parts,
                &m,
                Mat4::IDENTITY,
                ShapeEdit::Retopologize,
                MeshElementKind::Face,
                &MeshSelection::all(2),
                Some(&offsets),
            )
            .unwrap();
            let after = &result.primitives[0];
            assert_eq!(after.positions.len(), 6);
            assert_eq!(after.indices.len(), 18);
            assert_eq!(after.positions[4], (Vec3::X + Vec3::Y) / 3.0);
            assert_eq!(result.mesh.vertices[4], after.positions[4] + Vec3::Z);
            assert_eq!(result.mesh.edges().contains(&[1, 2]), fold);
            assert_eq!(result.mesh.edges().contains(&[4, 5]), !fold);
            assert!(matches!(&after.vertices[4], VertexSource::Interpolated(w) if w.len() == 3));
        }
    }
}
