//! 按世界米制搜索相邻顶点，跨网格桶的距离链也归入同一焊接组。

use super::{AtomicBool, DVec3, HashMap, check_cancel, key};

pub(super) fn nearby(ids: &[usize], points: &[DVec3], distance: f32, world_vector: impl Fn(DVec3) -> DVec3, cancel: &AtomicBool)
    -> Result<Vec<Vec<usize>>, String> {
    if !distance.is_finite() || distance < 0.0 { return Err("合并距离必须是非负有限值".into()); }
    let radius = f64::from(distance);
    let mut parent: Vec<_> = (0..ids.len()).collect();
    let mut exact = HashMap::new();
    let mut cells: HashMap<[i64; 3], Vec<usize>> = HashMap::new();
    for (i, &id) in ids.iter().enumerate() {
        check_cancel(cancel)?;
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
                    // 单个桶可能覆盖全部点。每对比较前都能响应取消，无须等下一个桶。
                    for &j in others {
                        check_cancel(cancel)?;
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
    for (i, &id) in ids.iter().enumerate() {
        check_cancel(cancel)?;
        groups[root(&mut parent, i)].push(id);
    }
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
