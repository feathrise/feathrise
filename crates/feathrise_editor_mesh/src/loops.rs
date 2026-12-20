//! 边环沿规则顶点直行，并行边环穿过四边面的对边。两者只读编辑边界，不走三角化对角线。

use super::sculpt::preserves_orientation;
use bevy::prelude::Vec3;
use feathrise_editor_mesh_model::{brush::Displacement, check_cancel, geometry::WorldMesh, selection::MeshSelection};
use std::sync::atomic::AtomicBool;

/// 当前操作的点到边索引。连续存放所有邻边，避免在大型模型的每个点上单独分配。
struct Links<'a> {
    mesh: &'a WorldMesh,
    offsets: Vec<usize>,
    edges: Vec<usize>,
}

/// 每个面的两条侧边分别通往哪个点，顺序始终对应工作边的两个端点。
#[derive(Clone, Copy)]
struct Wing {
    quad: bool,
    rails: [usize; 2],
}

enum Step {
    Through(usize),
    End,
    Pole,
}

impl<'a> Links<'a> {
    fn new(mesh: &'a WorldMesh, seeds: &MeshSelection, cancel: &AtomicBool) -> Result<Self, String> {
        check_cancel(cancel)?;
        if seeds.is_empty() || !seeds.fits(mesh.edges().len()) {
            return Err("请在当前网格上选择一条或多条边".into());
        }
        let mut offsets = vec![0; mesh.vertices.len() + 1];
        for &[a, b] in mesh.edges() {
            check_cancel(cancel)?;
            offsets[a] += 1;
            offsets[b] += 1;
        }
        // 前缀和先指向各段末尾，倒填后恰好是起点，最后一个哨兵不动。
        for i in 1..offsets.len() {
            offsets[i] += offsets[i - 1];
        }
        let mut edges = vec![0; mesh.edges().len() * 2];
        for (edge, ends) in mesh.edges().iter().enumerate() {
            check_cancel(cancel)?;
            for &v in ends {
                offsets[v] -= 1;
                edges[offsets[v]] = edge;
            }
        }
        Ok(Self { mesh, offsets, edges })
    }

    fn incident(&self, v: usize) -> &[usize] {
        &self.edges[self.offsets[v]..self.offsets[v + 1]]
    }

    /// 左右由面绕序确定。两个面同向使用同一条边时，不能凭图元顺序猜测哪侧是正向。
    fn wings(&self, edge: usize) -> Result<[Option<Wing>; 2], String> {
        let [a, b] = self.mesh.edges()[edge];
        let mut wings = [None; 2];
        for face in self.mesh.edge_faces(edge) {
            let ring = self.mesh.faces()[face].indices();
            let n = ring.len();
            let i = ring.iter().position(|&v| v as usize == a).ok_or("边与面不匹配")?;
            let at = |step: usize| ring[(i + step) % n] as usize;
            let (side, rails) = if at(1) == b {
                (0, [at(n - 1), at(2)])
            } else if at(n - 1) == b {
                (1, [at(1), at(n - 2)])
            } else {
                return Err("边不在相邻面的边界上".into());
            };
            if wings[side].replace(Wing { quad: n == 4, rails }).is_some() {
                return Err("路径遇到非流形边或相邻面绕序不一致，请先整理拓扑".into());
            }
        }
        if wings.iter().all(Option::is_none) {
            return Err("路径遇到没有相邻面的边".into());
        }
        Ok(wings)
    }

    /// 开口边界独立追踪，允许三角面和多边面。两条引导边可分别扩展成桥接需要的两圈。
    fn boundary(&self, edge: usize, v: usize) -> Result<usize, String> {
        let mut next = None;
        for &other in self.incident(v) {
            if other == edge { continue; }
            if self.wings(other)?.iter().any(Option::is_none) && next.replace(other).is_some() {
                return Err("开放边界在同一点分叉，请先整理拓扑".into());
            }
        }
        next.ok_or_else(|| "开放边界不连续".into())
    }

    /// 规则内部顶点只有一条边不与入边同面；到达板片边缘时允许两条边界作为滑轨。
    fn step(&self, edge: usize, v: usize, rails: [usize; 2]) -> Result<Step, String> {
        let adjacent = self.incident(v);
        if !matches!(adjacent.len(), 3 | 4) || rails[0] == rails[1] {
            return Ok(Step::Pole);
        }
        let mut next = None;
        let mut boundary = 0;
        for &other in adjacent {
            if other == edge { continue; }
            let wings = self.wings(other)?;
            if wings.iter().flatten().any(|wing| !wing.quad) { return Ok(Step::Pole); }
            let end = self.mesh.edges()[other];
            if rails.iter().any(|r| end.contains(r)) {
                boundary += usize::from(wings.iter().any(Option::is_none));
            } else if wings.iter().any(Option::is_none) || next.replace(other).is_some() {
                return Ok(Step::Pole);
            }
        }
        Ok(match (adjacent.len(), boundary, next) {
            (4, 0, Some(e)) => Step::Through(e),
            (3, 2, None) => Step::End,
            _ => Step::Pole,
        })
    }
}

pub(super) fn select(
    mesh: &WorldMesh, seeds: &MeshSelection, ring: bool, cancel: &AtomicBool,
) -> Result<MeshSelection, String> {
    let links = Links::new(mesh, seeds, cancel)?;
    let mut result = MeshSelection::default();
    let mut stack = seeds.iter().collect::<Vec<_>>();
    while let Some(edge) = stack.pop() {
        check_cancel(cancel)?;
        if result.contains(edge) { continue; }
        result.insert(edge);
        let wings = links.wings(edge)?;
        if ring {
            for wing in wings.into_iter().flatten().filter(|w| w.quad) {
                let [a, b] = wing.rails;
                let opposite = links.incident(a).iter().find(|&&e| mesh.edges()[e].contains(&b));
                stack.push(*opposite.ok_or("四边面缺少对边")?);
            }
        } else {
            for (i, &v) in mesh.edges()[edge].iter().enumerate() {
                if let [Some(left), Some(right)] = wings {
                    if left.quad && right.quad
                        && let Step::Through(next) = links.step(edge, v, [left.rails[i], right.rails[i]])?
                    {
                        stack.push(next);
                    }
                } else {
                    stack.push(links.boundary(edge, v)?);
                }
            }
        }
    }
    Ok(result)
}

/// 每段连通边链从编号最小的选边确定正侧，传播有向边时同步翻转两端滑轨。
/// 对每个顶点按自身侧边长度插值，非均匀网格和变换后的模型无需共用固定距离。
pub(super) fn slide(
    mesh: &WorldMesh, selected: &MeshSelection, factor: f32, cancel: &AtomicBool,
) -> Result<Displacement, String> {
    if !factor.is_finite() || factor.abs() >= 1.0 {
        return Err("边环滑移不能到达或越过相邻顶点".into());
    }
    let links = Links::new(mesh, selected, cancel)?;
    let mut visited = MeshSelection::default();
    let mut reversed = MeshSelection::default();
    let mut affected = MeshSelection::default();
    let mut faces = MeshSelection::default();
    let mut delta = vec![Vec3::ZERO; mesh.vertices.len()];
    let mut stack = Vec::new();
    for seed in selected.iter() {
        if visited.contains(seed) { continue; }
        stack.push((seed, false));
        while let Some((edge, flip)) = stack.pop() {
            check_cancel(cancel)?;
            if visited.contains(edge) {
                if reversed.contains(edge) != flip { return Err("边环方向不连续".into()); }
                continue;
            }
            visited.insert(edge);
            if flip { reversed.insert(edge); }
            let [Some(left), Some(right)] = links.wings(edge)? else {
                return Err("滑移需要两侧都有四边面的内部边".into());
            };
            if !left.quad || !right.quad { return Err("滑移需要连续的四边面".into()); }
            for (i, &v) in mesh.edges()[edge].iter().enumerate() {
                let rails = [left.rails[i], right.rails[i]];
                let next = match links.step(edge, v, rails)? {
                    Step::Through(e) => Some(e),
                    Step::End => None,
                    Step::Pole => return Err("滑移路径经过极点或不规则面，请缩小选区".into()),
                };
                for &other in links.incident(v) {
                    if other == edge || !selected.contains(other) { continue; }
                    if Some(other) != next { return Err("滑移选区不能拐弯、分叉或交叉".into()); }
                    // 两条工作边若用同一端接续，必须反转下一条，不能按顶点号重选左右。
                    stack.push((other, flip ^ (mesh.edges()[other][i] == v)));
                }
                if affected.contains(v) { continue; }
                let target = rails[usize::from(flip ^ factor.is_sign_negative())];
                let direction = mesh.vertices[target].as_dvec3() - mesh.vertices[v].as_dvec3();
                delta[v] = (direction * f64::from(factor.abs())).as_vec3();
                if !(mesh.vertices[v] + delta[v]).is_finite() {
                    return Err("滑移产生了无效坐标".into());
                }
                affected.insert(v);
                for &incident in links.incident(v) {
                    for f in mesh.edge_faces(incident) { faces.insert(f); }
                }
            }
        }
    }
    if factor == 0.0 { return Ok((MeshSelection::default(), Vec::new())); }
    // 局部滑移也会影响链端外侧的面。按原始对角线逐三角检查，不能只检查选边两翼。
    for face in faces.iter() {
        check_cancel(cancel)?;
        for tri in mesh.face_triangles(face).ok_or("滑移路径缺少原始三角")? {
            let before = tri.map(|v| mesh.vertices[v]);
            let after = tri.map(|v| mesh.vertices[v] + delta[v]);
            if !preserves_orientation(before, after) {
                return Err("滑移使三角面翻转或退化，请减小位移".into());
            }
        }
    }
    Ok((affected, delta))
}

#[cfg(test)]
mod tests {
    use feathrise_editor_mesh_model::geometry::{native_world_mesh, world_mesh};
    use super::*;
    use bevy::prelude::Mat4;
    use feathrise_scene_content::{EditableMeshGeometry, MeshFace, ScenePlacementAssetTarget, ScenePlacementRecord};

    static ACTIVE: AtomicBool = AtomicBool::new(false);

    fn edges(mesh: &WorldMesh, pairs: &[[usize; 2]]) -> MeshSelection {
        pairs.iter().map(|[a, b]| {
            mesh.edges().iter().position(|e| e.contains(a) && e.contains(b)).unwrap()
        }).collect()
    }

    /// 两端开口，中间一圈为规则顶点。各条纵向滑轨长度不同，闭合处的顶点号反向。
    fn tube() -> WorldMesh {
        let mut points = Vec::new();
        for layer in 0..3 {
            for (i, [x, y]) in [[0., 0.], [2., 0.], [2., 2.], [0., 2.]].into_iter().enumerate() {
                let z = if layer == 2 { 2. + i as f32 } else { layer as f32 };
                points.push(Vec3::new(x, y, z));
            }
        }
        let mut indices = Vec::new();
        let mut pairs = Vec::new();
        for a in 0..8 {
            let b = a / 4 * 4 + (a + 1) % 4;
            let [a, b, c, d] = [a, b, b + 4, a + 4];
            pairs.push((2 * a, 2 * a + 1, [a, b, c, d]));
            indices.extend([a, b, c, a, c, d].map(|v| v as u32));
        }
        native_world_mesh(&[(points, indices)], Mat4::from_scale(Vec3::new(-2., 3., 4.)))
            .unwrap().join_native_faces(&pairs, &Default::default()).unwrap()
    }

    #[test]
    fn loops_rings_and_two_bridge_boundaries_use_only_polygon_edges() {
        let mesh = tube();
        let middle = edges(&mesh, &[[4, 5]]);
        assert_eq!(select(&mesh, &middle, false, &ACTIVE).unwrap(),
            edges(&mesh, &[[4,5], [5,6], [6,7], [7,4]]));
        assert_eq!(select(&mesh, &middle, true, &ACTIVE).unwrap(),
            edges(&mesh, &[[0,1], [4,5], [8,9]]));
        assert_eq!(select(&mesh, &edges(&mesh, &[[0,4]]), true, &ACTIVE).unwrap(),
            edges(&mesh, &[[0,4], [1,5], [2,6], [3,7]]));
        let openings = edges(&mesh, &[[0,1], [8,9]]);
        let both = select(&mesh, &openings, false, &ACTIVE).unwrap();
        assert_eq!(both, edges(&mesh, &[[0,1],[1,2],[2,3],[3,0],[8,9],[9,10],[10,11],[11,8]]));
        assert!(slide(&mesh, &both, 0.2, &ACTIVE).is_err());
    }

    #[test]
    fn both_slide_directions_keep_each_world_space_rail_across_the_wrap() {
        let mesh = tube();
        let middle = select(&mesh, &edges(&mesh, &[[4,7]]), false, &ACTIVE).unwrap();
        for (factor, layer) in [(0.5, 8), (-0.25, 0)] {
            let (affected, delta) = slide(&mesh, &middle, factor, &ACTIVE).unwrap();
            assert_eq!(affected, (4..8).collect::<MeshSelection>());
            for i in 0..4 {
                assert_eq!(delta[i + 4], (mesh.vertices[i + layer] - mesh.vertices[i + 4]) * factor.abs());
                assert_eq!((delta[i], delta[i + 8]), (Vec3::ZERO, Vec3::ZERO));
            }
        }
        let (affected, delta) = slide(&mesh, &middle, 0., &ACTIVE).unwrap();
        assert!(affected.is_empty() && delta.is_empty());
    }

    #[test]
    fn scene_chain_ends_at_the_border_and_ignores_poles() {
        let mut record: ScenePlacementRecord = serde_json::from_value(serde_json::json!({
            "id": "loop", "translation": [5., 4., 5.], "yaw_degrees": 37., "scale": [1.1, 1.2, 1.3]
        })).unwrap();
        record.asset_target = ScenePlacementAssetTarget::DEFAULT_CUBOID;
        let cube = world_mesh(&record).unwrap();
        let seed = MeshSelection::single(0);
        assert_eq!(select(&cube, &seed, false, &ACTIVE).unwrap(), seed);
        assert_eq!(select(&cube, &seed, true, &ACTIVE).unwrap().len(), 4);
        assert!(slide(&cube, &seed, 0.5, &ACTIVE).is_err());

        let points = (0..9).map(|i| [i % 3 * 2000, i / 3 * 2000, 0]).collect();
        let quads = [0, 1, 3, 4].map(|a| MeshFace::new(&[a, a + 1, a + 4, a + 3]).unwrap());
        record.asset_target = ScenePlacementAssetTarget::EditableMesh {
            geometry: EditableMeshGeometry::from_open_surface(points, quads.to_vec()).unwrap(),
            color_srgb: [160; 3], roughness_milli: 700, collision: true,
        };
        let mesh = world_mesh(&record).unwrap();
        let chain = select(&mesh, &edges(&mesh, &[[3,4]]), false, &ACTIVE).unwrap();
        assert_eq!(chain, edges(&mesh, &[[3,4],[4,5]]));
        let (affected, delta) = slide(&mesh, &chain, 0.5, &ACTIVE).unwrap();
        assert_eq!(affected, (3..6).collect::<MeshSelection>());
        for v in affected.iter() {
            assert!((delta[v].length() - 0.6).abs() < 1e-5);
        }
        let corner = edges(&mesh, &[[3,4],[4,7]]);
        assert!(slide(&mesh, &corner, 0.5, &ACTIVE).is_err());
    }

    #[test]
    fn invalid_selection_cancellation_and_fold_never_publish_partial_results() {
        let mut mesh = tube();
        let edge = edges(&mesh, &[[4,5]]);
        for factor in [f32::NAN, f32::INFINITY, -1., 1.] {
            assert!(slide(&mesh, &edge, factor, &ACTIVE).is_err());
        }
        let cancel = AtomicBool::new(true);
        assert!(select(&mesh, &edge, true, &cancel).is_err());
        assert!(slide(&mesh, &edge, 0.2, &cancel).is_err());
        assert!(select(&mesh, &MeshSelection::single(mesh.edges().len()), false, &ACTIVE).is_err());

        // 目标滑轨越过相邻的竖边，接近终点时原始三角 [4,5,9] 翻面。
        mesh.vertices[8] = Vec3::new(-8., 0., 24.);
        assert!(slide(&mesh, &edge, 0.75, &ACTIVE).unwrap_err().contains("翻转"));
    }

    #[test]
    fn nonmanifold_and_inconsistent_winding_are_rejected() {
        let points = vec![Vec3::ZERO, Vec3::X, Vec3::Y, -Vec3::Y, Vec3::Z];
        for indices in [vec![0,1,2, 1,0,3, 0,1,4], vec![0,1,2, 0,1,3]] {
            let mesh = native_world_mesh(&[(points.clone(), indices)], Mat4::IDENTITY).unwrap();
            let seed = edges(&mesh, &[[0,1]]);
            for ring in [false, true] {
                assert!(select(&mesh, &seed, ring, &ACTIVE).is_err());
            }
            assert!(slide(&mesh, &seed, 0.1, &ACTIVE).is_err());
        }
    }
}
