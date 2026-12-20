//! 三角面转四边面。场景和原生 GLB 按同一编辑面邻接关系配对，写回保留原始三角的共边作为内部对角线。

use super::native::{NativeSubdivision, original_topology};
use feathrise_editor_mesh_model::{geometry::WorldMesh, selection::MeshSelection, JoinCounts};
use bevy::prelude::*;

use std::sync::{Arc, atomic::{AtomicBool, Ordering}};

/// 两个面号始终从小到大；先遇到的面成为新四边面，另一面被跳过。
type Pair = (usize, usize, [usize; 4]);

struct JoinPlan {
    pairs: Vec<Pair>,
    selected: MeshSelection,
    pub counts: JoinCounts,
}

/// 共享边 [a,b] 在两张面上必须反向。不改变绕序，将首三角从 b 起循环移位，得到 [b,c,a] 和 [b,a,d]。
fn candidate(mesh: &WorldMesh, edge: [usize; 2], left: usize, right: usize, min_cos: f64) -> Option<(f64, Pair)> {
    let face = |i: usize| Some(<[u32; 3]>::try_from(mesh.faces()[i].indices()).ok()?.map(|v| v as usize));
    let first = face(left)?;
    let second = face(right)?;
    let i = first.iter().position(|v| !edge.contains(v))?;
    let (a, b, c) = (first[(i + 1) % 3], first[(i + 2) % 3], first[i]);
    let j = second.iter().position(|&v| v == b)?;
    let d = second[(j + 2) % 3];
    if second[(j + 1) % 3] != a || d == c || !mesh.can_join_edge(left, right) { return None; }
    let quad = [b, c, a, d];
    let p = quad.map(|v| mesh.vertices[v].as_dvec3());
    let normal = |x: usize, y: usize| (p[x] - p[0]).cross(p[y] - p[0]).try_normalize();
    let (n1, n2) = (normal(1, 2)?, normal(2, 3)?);
    let cos = n1.dot(n2).clamp(-1., 1.);
    if cos + 4. * f64::EPSILON < min_cos { return None; }
    // 同向投影的四个转角都须严格为凸角。按偏离直角的程度和两面折角排序，避免跨格抢配。
    let mut score = 1. - cos;
    for k in 0..4 {
        let incoming = (p[k] - p[(k + 3) % 4]).try_normalize()?;
        let outgoing = (p[(k + 1) % 4] - p[k]).try_normalize()?;
        if incoming.cross(outgoing).dot(n1 + n2) <= 0. { return None; }
        score += incoming.dot(outgoing).powi(2);
    }
    Some((score, (left, right, quad)))
}

/// 没有可配对的三角面时只返回计数，保留现有草稿，不额外构造整份拓扑。
pub(crate) fn join(mesh: &WorldMesh, parts: &[(Vec<Vec3>, Vec<u32>)], selected: &MeshSelection,
    degrees: u8, cancel: &AtomicBool) -> Result<(JoinCounts, Option<NativeSubdivision>), String> {
    let plan = JoinPlan::build(mesh, selected, degrees, cancel)?;
    let counts = plan.counts;
    let output = if counts.quads == 0 { None } else { Some(plan.native(mesh, parts, cancel)?) };
    Ok((counts, output))
}

impl JoinPlan {
    pub fn build(mesh: &WorldMesh, selected: &MeshSelection, degrees: u8, cancel: &AtomicBool) -> Result<Self, String> {
        let min_cos = f64::from(degrees).to_radians().cos();
        let mut candidates = Vec::new();
        for (id, &edge) in mesh.edges().iter().enumerate() {
            if cancel.load(Ordering::Relaxed) { return Err("已取消三角面转四边面".into()); }
            let mut faces = mesh.edge_faces(id);
            let (Some(a), Some(b), None) = (faces.next(), faces.next(), faces.next()) else { continue; };
            if a != b && selected.contains(a) && selected.contains(b)
                && let Some(pair) = candidate(mesh, edge, a.min(b), a.max(b), min_cos)
            { candidates.push(pair); }
        }
        candidates.sort_unstable_by(|(x, a), (y, b)| x.total_cmp(y).then_with(|| a.cmp(b)));
        let mut used = MeshSelection::default();
        let mut removed = MeshSelection::default();
        let mut pairs = Vec::new();
        for (_, (a, b, boundary)) in candidates {
            feathrise_editor_mesh_model::check_cancel(cancel)?;
            if used.contains(a) || used.contains(b) { continue; }
            used.insert(a);
            used.insert(b);
            removed.insert(b);
            pairs.push((a, b, boundary));
        }
        if cancel.load(Ordering::Relaxed) { return Err("已取消三角面转四边面".into()); }
        // 未配对三角、原有四边面和多边面保持原选择，只扣除前面已经消失的面号。
        let mut result = MeshSelection::default();
        let mut skipped = 0;
        let mut triangles = 0;
        for i in selected.iter() {
            feathrise_editor_mesh_model::check_cancel(cancel)?;
            let face = mesh.faces().get(i).ok_or("选面已变化，请重新选择")?;
            triangles += usize::from(face.indices().len() == 3);
            if removed.contains(i) { skipped += 1; } else { result.insert(i - skipped); }
        }
        let counts = JoinCounts { triangles, quads: pairs.len() };
        Ok(Self { pairs, selected: result, counts })
    }


    pub fn native(self, mesh: &WorldMesh, primitives: &[(Vec<Vec3>, Vec<u32>)], cancel: &AtomicBool) -> Result<NativeSubdivision, String> {
        // 只改编辑拓扑，不重排三角索引，不重算原生顶点属性、法线或形态。
        let mesh = Arc::new(mesh.join_native_faces(&self.pairs, cancel)?);
        let mut output = original_topology(primitives, cancel)?;
        mesh.write_face_groups(&mut output, cancel)?;
        Ok(NativeSubdivision { primitives: Arc::new(output), mesh, selected: self.selected })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use feathrise_editor_mesh_model::geometry::{native_edit_mesh, native_world_mesh};

    fn plan(mesh: &WorldMesh, degrees: u8) -> JoinPlan {
        JoinPlan::build(mesh, &MeshSelection::all(mesh.faces().len()), degrees, &AtomicBool::new(false)).unwrap()
    }

    #[test]
    fn rectangles_win_over_cross_grid_pairs_and_keep_diagonal_and_unpaired_selection() {
        let parts = [(vec![Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::X + Vec3::Y,
            2. * Vec3::X, 2. * Vec3::X + Vec3::Y], vec![0,1,2, 2,1,3, 1,4,3, 3,4,5])];
        let mesh = native_world_mesh(&parts, Mat4::IDENTITY).unwrap();
        let all = plan(&mesh, 0);
        assert_eq!(all.counts, JoinCounts { triangles: 4, quads: 2 });
        assert_eq!(all.pairs.iter().map(|p| (p.0, p.1)).collect::<Vec<_>>(), [(0, 1), (2, 3)]);
        let out = all.native(&mesh, &parts, &Default::default()).unwrap();
        assert_eq!(out.primitives[0].indices, parts[0].1);
        assert_eq!(out.primitives[0].positions, parts[0].0);
        assert_eq!(out.mesh.faces().len(), 2);
        assert_eq!(out.mesh.face_sources(0).unwrap().len(), 2);
        assert_eq!(out.mesh.edges().len(), 7);
        let indices = out.mesh.faces()[0].indices();
        assert_eq!([indices[0], indices[2]], [2,1]);
        let partial = JoinPlan::build(&mesh, &MeshSelection::all(3), 15, &AtomicBool::new(false)).unwrap();
        assert_eq!(partial.counts, JoinCounts { triangles: 3, quads: 1 });
        let partial = partial.native(&mesh, &parts, &Default::default()).unwrap();
        assert_eq!(partial.selected.iter().collect::<Vec<_>>(), [0,1]);
        let face = feathrise_editor_mesh_model::MeshElementKind::Face;
        let original = partial.selected.clone().after_reload(face, &partial.mesh, &mesh, &Default::default()).unwrap();
        assert_eq!(original, MeshSelection::all(3));
        assert_eq!(original.after_reload(face, &mesh, &partial.mesh, &Default::default()).unwrap(), partial.selected);
        let rest = plan(&partial.mesh, 15);
        assert_eq!(rest.counts, JoinCounts { triangles: 2, quads: 1 });
        let rest = rest.native(&partial.mesh, &parts, &Default::default()).unwrap();
        assert_eq!(rest.primitives[0].faces.len(), 2);
        assert_eq!(rest.selected.iter().collect::<Vec<_>>(), [0,1]);
        assert!(JoinPlan::build(&mesh, &MeshSelection::all(4), 15, &AtomicBool::new(true)).is_err());
    }

    #[test]
    fn glb_split_corner_only_joins_when_uv_normals_weights_and_morphs_agree() {
        use feathrise_editor_animation_model::data::GlbStructure;
        let original = super::super::native::morph_tests::shared_nonzero_fixture();
        let mut glb = bevy::gltf::gltf::binary::Glb::from_slice(&original).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&glb.json).unwrap();
        let (positions, indices) = GlbStructure::from_bytes(&original).unwrap().primitive_geometry(0, 0).unwrap();
        let source = indices[3] as usize;
        let duplicate = (0..positions.len()).find(|i| !indices.contains(&(*i as u32))).unwrap();
        // 夹具的六个非交错顶点流依次是位置、法线、UV、关节、权重和形态位置。复用闲置顶点模拟拆角。
        let offset = |view: usize| json["bufferViews"][view]["byteOffset"].as_u64().unwrap() as usize;
        let mut binary = glb.bin.as_ref().unwrap().to_vec();
        let mut corners = Vec::new();
        for view in 0..6 {
            let width = json["bufferViews"][view]["byteLength"].as_u64().unwrap() as usize / positions.len();
            let start = offset(view) + width * source;
            let target = offset(view) + width * duplicate;
            binary.copy_within(start..start + width, target);
            corners.push(target);
        }
        binary[offset(6) + 6..offset(6) + 8].copy_from_slice(&(duplicate as u16).to_le_bytes());
        let floats = |values: &[f32]| values.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<_>>();
        for (view, replacement) in [
            Vec::new(), floats(&[1.,0.,0.]), floats(&[0.25]), vec![1,0,0,0],
            floats(&[0.75,0.25]), floats(&[0.]),
        ].into_iter().enumerate() {
            let mut variant = binary.clone();
            let start = corners[view];
            variant[start..start + replacement.len()].copy_from_slice(&replacement);
            glb.bin = Some(variant.into());
            let document = GlbStructure::from_bytes(&glb.to_vec().unwrap()).unwrap();
            let parts = [document.primitive_geometry(0, 0).unwrap()];
            let data = document.mesh_editing_data(0, &parts, &AtomicBool::new(false)).unwrap();
            let mesh = native_edit_mesh(&parts, None, Mat4::IDENTITY, Arc::new(data)).unwrap();
            assert_eq!(plan(&mesh, 15).counts.quads, usize::from(view == 0), "属性流 {view}");
        }
    }

    #[test]
    fn folded_faces_respect_angle_and_invalid_edges_never_join() {
        let base = vec![Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::new(1., 1., 0.5)];
        let indices = vec![0,1,2, 2,1,3];
        let mesh = native_world_mesh(&[(base.clone(), indices.clone())], Mat4::IDENTITY).unwrap();
        assert_eq!(plan(&mesh, 15).counts.quads, 0);
        assert_eq!(plan(&mesh, 45).counts.quads, 1);
        let mut seam = base.clone();
        seam.push(Vec3::X);
        let mut concave = base.clone();
        concave[3] = Vec3::new(1.5,-0.25,0.);
        let mut degenerate = base.clone();
        degenerate[3] = Vec3::new(0.5,0.5,0.);
        for parts in [
            vec![(base.clone(), vec![0,1,2]), (base.clone(), vec![2,1,3])],
            vec![(seam, vec![0,1,2, 2,4,3])],
            vec![(concave, indices.clone())],
            vec![(degenerate, indices)],
            vec![(base.clone(), vec![0,1,2, 1,2,3])],
            vec![(base, vec![0,1,2, 2,1,3, 0,1,2])],
        ] {
            let mesh = native_world_mesh(&parts, Mat4::IDENTITY).unwrap();
            assert_eq!(plan(&mesh, 180).counts.quads, 0, "{parts:?}");
        }
    }
}
