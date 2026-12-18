//! 单级 Catmull–Clark 曲面。共用的几何权重与原图元的面角插值分离，保证 UV 缝不拉开网格。
use super::{mesh::{MeshWork, edge}, native::{self, NativeSubdivision}};
use crate::authoring::mesh_edit::{geometry::WorldMesh, selection::MeshSelection};
use bevy::math::{DVec3, Mat4, Vec3};
use feathrise_editor_animation_model::data::VertexSource;
use feathrise_scene_content::{MAX_EDITABLE_MESH_FACES, MAX_EDITABLE_MESH_VERTICES, ScenePlacementRecord};
use std::{collections::{BTreeMap, HashMap}, sync::Arc};

type Stencil = Vec<(usize, f64)>;

struct Refinement {
    weights: Vec<Stencil>, // 依次为原点、面点、边点，均指向原网格。
    quads: Vec<[usize; 4]>,
}

fn refine(work: &MeshWork) -> Result<Refinement, String> {
    let (nv, nf) = (work.points.len(), work.faces.len());
    let count = work.faces.iter().map(Vec::len).sum::<usize>();
    if work.quantized && (nv + nf + work.edges.len() > MAX_EDITABLE_MESH_VERTICES || count > MAX_EDITABLE_MESH_FACES) {
        return Err("细分曲面结果超过场景作者网格的构造预算".into());
    }
    let mut edges = HashMap::new();
    let mut neighbors = vec![Vec::new(); nv];
    let mut incident = vec![Vec::new(); nv];
    let mut boundary = vec![Vec::new(); nv];
    let mut adjacent = vec![Vec::new(); work.edges.len()];
    for (i, &[a, b]) in work.edges.iter().enumerate() {
        edges.insert(edge(a,b), i);
        neighbors[a].push(b);
        neighbors[b].push(a);
    }
    let mut weights = vec![Vec::new(); nv];
    for (id, face) in work.faces.iter().enumerate() {
        weights.push(face.iter().map(|&v| (v, 1.0 / face.len() as f64)).collect());
        for (&a, &b) in face.iter().zip(face.iter().cycle().skip(1)) {
            let i = edges[&edge(a,b)];
            let owners = &mut adjacent[i];
            if owners.len() >= 2 || owners.first().is_some_and(|&(_, start)| start == a) {
                return Err("细分曲面要求相邻面的共边反向，且每条边至多连接两个面".into());
            }
            owners.push((id, a));
            incident[a].push(id);
        }
    }
    for (&[a, b], faces) in work.edges.iter().zip(adjacent) {
        if faces.len() == 1 {
            boundary[a].push(b);
            boundary[b].push(a);
            weights.push(vec![(a, 0.5), (b, 0.5)]);
        } else {
            let mut stencil = BTreeMap::from([(a, 0.25), (b, 0.25)]);
            for (face, _) in faces {
                for &(v, w) in &weights[nv + face] { *stencil.entry(v).or_default() += w * 0.25; }
            }
            weights.push(stencil.into_iter().collect());
        }
    }
    for v in 0..nv {
        weights[v] = match boundary[v].as_slice() {
            [a, b] => vec![(v, 0.75), (*a, 0.125), (*b, 0.125)],
            [] if neighbors[v].is_empty() => vec![(v, 1.0)], // 保留原生图元已有的孤立角。
            [] if neighbors[v].len() == incident[v].len() && neighbors[v].len() >= 3 => {
                // (F + 2R + (n−3)P) / n，F 为面点均值，R 为原边中点均值。
                let n = neighbors[v].len() as f64;
                let mut stencil = BTreeMap::from([(v, (n - 2.0) / n)]);
                for &neighbor in &neighbors[v] { *stencil.entry(neighbor).or_default() += 1.0 / (n*n); }
                for &face in &incident[v] {
                    for &(i, w) in &weights[nv + face] { *stencil.entry(i).or_default() += w / (n*n); }
                }
                stencil.into_iter().collect()
            }
            _ => return Err("细分曲面需要完整的一环邻域或无分叉的开口边界".into()),
        };
    }
    let mut quads = Vec::with_capacity(count);
    for (id, face) in work.faces.iter().enumerate() {
        for (i, &v) in face.iter().enumerate() {
            let mid = |j| nv + nf + edges[&edge(v, face[j])];
            quads.push([v, mid((i+1) % face.len()), nv + id, mid((i+face.len()-1) % face.len())]);
        }
    }
    Ok(Refinement { weights, quads })
}

pub(super) fn subdivide_record(record: &ScenePlacementRecord, mut work: MeshWork) -> Result<ScenePlacementRecord, String> {
    let result = refine(&work)?;
    work.points = result.weights.iter().map(|stencil| stencil.iter()
        .map(|&(i,w)| work.points[i] * w).sum::<DVec3>()).collect();
    work.faces = result.quads.into_iter().map(|q| q.to_vec()).collect();
    work.finish_local(record)
}

/// 几何、蒙皮及形态按相邻几何点插值。UV 和方向在原三角的角表内插值，保留硬边与接缝。
pub(super) fn subdivide_native(primitives: &[(Vec<Vec3>, Vec<u32>)], mesh: &WorldMesh, world: Mat4,
    work: &MeshWork, offsets: Option<&[Option<Vec<Vec3>>]>) -> Result<NativeSubdivision, String> {
    let result = refine(work)?;
    let mapping = mesh.source_vertices().ok_or("网格缺少原生顶点映射")?;
    let mut sources = vec![None; work.points.len()];
    let mut base = 0;
    let mut ids = Vec::new();
    for (p, (points, _)) in primitives.iter().enumerate() {
        let part = &mapping[base..base + points.len()];
        for (i, &v) in part.iter().enumerate() { sources[v].get_or_insert((p, i)); }
        ids.push(part.to_vec());
        base += points.len();
    }
    let mut smooth = Vec::with_capacity(result.weights.len());
    for stencil in &result.weights {
        let mut position = DVec3::ZERO;
        let mut offset = DVec3::ZERO;
        let mut values = Vec::with_capacity(stencil.len());
        for &(v, w) in stencil {
            let (p, i) = sources[v].ok_or("细分曲面缺少原角映射")?;
            position += primitives[p].0[i].as_dvec3() * w;
            if let Some(morph) = offsets.and_then(|all| all[p].as_ref()) { offset += morph[i].as_dvec3() * w; }
            values.push((p, i, w));
        }
        smooth.push((position.as_vec3(), offset.as_vec3(), Arc::from(values)));
    }
    let mut output = native::original_topology(primitives);
    let mut revised = offsets.map(<[Option<Vec<Vec3>>]>::to_vec);
    let mut source = primitives.iter().map(|(_,indices)| vec![None;indices.len()/3]).collect::<Vec<_>>();
    let mut start = 0;
    for (id, ring) in work.faces.iter().enumerate() {
        let faces = mesh.face_sources(id).ok_or("网格缺少原生面映射")?;
        for face in faces { source[face.primitive][face.triangle] = Some((id, start, false)); }
        source[faces[0].primitive][faces[0].triangle] = Some((id, start, true));
        start += ring.len();
    }
    for (p, part) in output.iter_mut().enumerate() {
        let mut cache = HashMap::new();
        part.indices.clear();
        for (triangle, indices) in primitives[p].1.chunks_exact(3).enumerate() {
            let Some((id, start, first)) = source[p][triangle] else { part.indices.extend_from_slice(indices); continue; };
            if !first { continue; }
            let n = work.faces[id].len();
            let corners = (0..n).map(|side| mesh.face_edge_source(id,side).map(|(_,v,_)| v)
                .ok_or("细分曲面缺少边界角")).collect::<Result<Vec<_>,_>>()?;
            for i in 0..n {
                let quad = result.quads[start + i];
                let mut q = [0; 4];
                q[0] = corners[i] as u32;
                for (j, source) in [(1, vec![corners[i], corners[(i+1)%n]]), (2, corners.clone()),
                    (3, vec![corners[(i+n-1)%n], corners[i]])] {
                    let mut source = source;
                    source.sort_unstable();
                    let weight = 1.0 / source.len() as f64;
                    let attrs = VertexSource::Interpolated(source.iter().map(|&v| (v, weight)).collect());
                    let index = u32::try_from(part.positions.len()).map_err(|_| "细分顶点索引超出 GLB 范围")?;
                    q[j] = *cache.entry((quad[j], source)).or_insert_with(|| {
                        part.positions.push(Vec3::ZERO);
                        part.vertices.push(attrs);
                        ids[p].push(quad[j]);
                        index
                    });
                }
                part.push_quad(p, q);
            }
        }
        let mut deltas = Vec::new();
        for (i, &v) in ids[p].iter().enumerate() {
            let (position, offset, weights): &(Vec3, Vec3, Arc<[(usize, usize, f64)]>) = &smooth[v];
            part.positions[i] = *position;
            if revised.is_some() { deltas.push(*offset); }
            let corner = std::mem::replace(&mut part.vertices[i], VertexSource::Original(0));
            part.vertices[i] = VertexSource::Refined { weights: weights.clone(), corner: Box::new(corner) };
        }
        // 原四边面的对角线可能拆成两个相同的渲染角。改用边界角后只回收本次失去引用的角，
        // 否则每级细分都会把这些角当作新增的孤立编辑点，形态偏移也必须同步重排。
        part.compact(&primitives[p], revised.as_ref().map(|_| &mut deltas), None, |_| false);
        if let Some(revised) = revised.as_mut() { revised[p] = Some(deltas); }
    }
    let expected = result.quads.len();
    let result = native::output_mesh(&output, revised.as_deref(), world)?;
    if result.faces().len() != expected { return Err("曲面产生退化子面，请先清理网格".into()); }
    Ok(NativeSubdivision { primitives: Arc::new(output), mesh: Arc::new(result), selected: MeshSelection::default() })
}
