//! 按世界米制搜索相邻顶点，跨网格桶的距离链也归入同一焊接组。

use super::{DVec3, HashMap, HashSet, MeshWork, key};

pub(super) fn nearby(ids: &[usize], points: &[DVec3], distance: f32, world_vector: impl Fn(DVec3) -> DVec3)
    -> Result<Vec<Vec<usize>>, String> {
    if !distance.is_finite() || distance < 0.0 { return Err("合并距离必须是非负有限值".into()); }
    let radius = f64::from(distance);
    let mut parent: Vec<_> = (0..ids.len()).collect();
    let mut exact = HashMap::new();
    let mut cells: HashMap<[i64; 3], Vec<usize>> = HashMap::new();
    for (i, &id) in ids.iter().enumerate() {
        let point = points[id];
        if let Some(other) = exact.insert(key(point), i) {
            parent[i] = other;
            continue;
        }
        if radius == 0.0 { continue; }
        let cell = (world_vector(point - points[ids[0]]) / radius).floor().to_array().map(|n| n as i64);
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    let neighbor = [cell[0].saturating_add(dx), cell[1].saturating_add(dy), cell[2].saturating_add(dz)];
                    let Some(others) = cells.get(&neighbor) else { continue; };
                    for &j in others {
                        if world_vector(point - points[ids[j]]).length_squared() <= radius * radius {
                            let (a, b) = (root(&mut parent, i), root(&mut parent, j));
                            parent[a.max(b)] = a.min(b);
                        }
                    }
                }
            }
        }
        cells.entry(cell).or_default().push(i);
    }
    let mut groups = vec![Vec::new(); ids.len()];
    for (i, &id) in ids.iter().enumerate() { groups[root(&mut parent, i)].push(id); }
    groups.retain(|group| group.len() > 1);
    if groups.is_empty() { return Err(format!("{distance:.6} 米范围内没有可合并的顶点，向右移动增大距离")); }
    Ok(groups)
}

fn root(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

pub(super) fn collapse(work: &mut MeshWork, groups: Vec<Vec<usize>>) -> Result<(), String> {
    let mut remap: Vec<_> = (0..work.points.len()).collect();
    for group in groups {
        let first = group[0];
        let center = group.iter().map(|&v| work.points[v]).sum::<DVec3>() / group.len() as f64;
        work.points[first] = center;
        for v in group { remap[v] = first; }
    }
    // 只有收缩成点或线的面应被移除。非相邻角合并后会产生自接触，多边面不能表达这种结果。
    for face in &mut work.faces {
        for v in face.iter_mut() { *v = remap[*v]; }
        face.dedup();
        if face.len() > 1 && face.first() == face.last() { face.pop(); }
        if face.iter().collect::<HashSet<_>>().len() != face.len() {
            return Err("合并会使面自接触，请先切分或减少选择".into());
        }
    }
    work.faces.retain(|face| face.len() >= 3);
    Ok(())
}
