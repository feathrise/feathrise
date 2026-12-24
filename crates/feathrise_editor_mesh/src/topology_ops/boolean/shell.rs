//! 以实际写入的 f32 空间点检查闭壳。材质和 UV 可以拆角，几何边仍须一正一反、顶点只有一个扇区。
use super::{check_cancel, AtomicBool, HashMap, Vec3};
use feathrise_editor_mesh_model::geometry::point_key;

pub(super) fn validate<'a>(
    parts: impl Iterator<Item = (&'a [Vec3], &'a [u32])>, cancel: &AtomicBool,
) -> Result<(), String> {
    let mut ids = HashMap::new();
    let mut edges = HashMap::new();
    let mut starts = Vec::new();
    let mut origin = None;
    let mut volume = 0.;
    for (positions, indices) in parts {
        if !indices.len().is_multiple_of(3) {
            return Err("图元不是三角形列表".into());
        }
        for face in indices.chunks_exact(3) {
            check_cancel(cancel)?;
            let mut corners = [0; 3];
            let mut triangle = [Vec3::ZERO; 3];
            for (i, &index) in face.iter().enumerate() {
                let &p = positions.get(index as usize).ok_or("索引超出网格顶点范围")?;
                if !p.is_finite() { return Err("网格坐标无效".into()); }
                triangle[i] = p;
                corners[i] = *ids.entry(point_key(p)).or_insert_with(|| {
                    starts.push(0);
                    starts.len() - 1
                });
            }
            let [a,b,c] = triangle.map(|p| p.as_dvec3());
            let normal = (b - a).cross(c - a);
            if normal.length_squared() == 0.0 {
                return Err("存在退化三角形，请先清理网格".into());
            }
            volume += (a - *origin.get_or_insert(a)).dot(normal);
            let [a,b,c] = corners;
            for [p,q,r] in [[a,b,c], [b,c,a], [c,a,b]] {
                starts[p] = q;
                if edges.insert((p, q), r).is_some() {
                    return Err("存在非流形边、重复面或绕序不一致的面".into());
                }
            }
        }
    }
    for (p, start) in starts.into_iter().enumerate() {
        let mut next = start;
        loop {
            check_cancel(cancel)?;
            next = edges.remove(&(p, next)).ok_or("存在开放边，请先封闭网格")?;
            if next == start { break; }
        }
    }
    if !edges.is_empty() {
        return Err("存在仅在一点相接的非流形网格，请调整接触位置".into());
    }
    if volume <= 0. {
        return Err("网格无有效体积或法线向内，请先重算法线".into());
    }
    Ok(())
}
