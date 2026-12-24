//! 消除交线上的 T 接缝后再生成三角。几何点跨材质共享位置，属性按各自来源三角单独插值。
use super::{check_cancel, shell, AtomicBool, Bounds, DVec3, HashMap, Index,
    NativePrimitiveTopology, Triangle, VertexSource};

pub(super) struct Surface<'a> {
    epsilon: f64,
    points: Vec<DVec3>,
    cells: HashMap<[i64; 3], usize>,
    polygons: Vec<(&'a Triangle, Vec<usize>)>,
}

impl<'a> Surface<'a> {
    pub fn new(epsilon: f64) -> Self {
        Self { epsilon, points: Vec::new(), cells: HashMap::new(), polygons: Vec::new() }
    }

    fn point(&mut self, point: DVec3) -> usize {
        let [x, y, z] = (point / self.epsilon).floor().to_array().map(|v| v as i64);
        for i in x.saturating_sub(1)..=x.saturating_add(1) {
            for j in y.saturating_sub(1)..=y.saturating_add(1) {
                for k in z.saturating_sub(1)..=z.saturating_add(1) {
                    if let Some(&id) = self.cells.get(&[i,j,k])
                        && point.abs_diff_eq(self.points[id], self.epsilon) {
                        return id;
                    }
                }
            }
        }
        let id = self.points.len();
        self.points.push(point);
        self.cells.insert([x,y,z], id);
        id
    }

    pub fn push(&mut self, source: &'a Triangle, polygon: Vec<DVec3>) -> Result<(), String> {
        let mut ring: Vec<_> = polygon.into_iter().map(|p| self.point(p)).collect();
        ring.dedup();
        if ring.first() == ring.last() { ring.pop(); }
        if ring.len() < 3 {
            return Err("布尔交线产生过小的面，请检查重合位置".into());
        }
        self.polygons.push((source, ring));
        Ok(())
    }

    fn stitch(&self, ring: &[usize], tree: &Index, cancel: &AtomicBool) -> Result<Vec<usize>, String> {
        let mut result = Vec::new();
        let mut inside = Vec::new();
        for (i, &start) in ring.iter().enumerate() {
            let end = ring[(i+1)%ring.len()];
            let (a, b) = (self.points[start], self.points[end]);
            result.push(start);
            let delta = b - a;
            for id in tree.query(Bounds::point(a).with(b), self.epsilon) {
                check_cancel(cancel)?;
                if id == start || id == end { continue; }
                let p = self.points[id];
                let t = (p-a).dot(delta) / delta.length_squared();
                if t > 0. && t < 1. && a.lerp(b, t).abs_diff_eq(p, self.epsilon) {
                    inside.push((id, t));
                }
            }
            inside.sort_unstable_by(|a, b| a.1.total_cmp(&b.1));
            result.extend(inside.drain(..).map(|(id,_)| id));
        }
        Ok(result)
    }

    pub fn finish(self, count: usize, cancel: &AtomicBool) -> Result<Vec<NativePrimitiveTopology>, String> {
        if self.polygons.is_empty() { return Err("布尔结果为空，已保留原网格".into()); }
        let tree = Index::new(self.points.len(), |i| Bounds::point(self.points[i]), cancel)?;
        let mut out = vec![NativePrimitiveTopology {
            faces: Vec::new(), vertices: Vec::new(), positions: Vec::new(), indices: Vec::new(),
        }; count];
        let mut cache = HashMap::new();
        for (tri, polygon) in &self.polygons {
            check_cancel(cancel)?;
            let part = &mut out[tri.primitive];
            let ring = self.stitch(polygon, &tree, cancel)?;
            let mut corners = Vec::with_capacity(ring.len());
            for &id in &ring {
                let p = self.points[id];
                let source = vertex(tri, p, self.epsilon)?;
                // 只有来源角集合也一致时才复用，保证同一点两侧的 UV 缝与硬法线。
                let key = (tri.primitive, id, support(&source));
                let corner = match cache.get(&key) {
                    Some(&existing) => existing,
                    None => {
                        let new = push(part, p, source)?;
                        cache.insert(key, new);
                        new
                    }
                };
                corners.push(corner);
            }
            if corners.len() == 3 {
                part.indices.extend(corners);
                continue;
            }
            // 凸片的边上可能插入多个共线交点。第一角不宜作扇心时再新增内点，避免多次尝试大面。
            let p = self.points[ring[0]];
            if ring[1..].windows(2).all(|pair| {
                let a = self.points[pair[0]];
                let b = self.points[pair[1]];
                (a-p).cross(b-p).length() > self.epsilon * a.distance(b)
            }) {
                for pair in corners[1..].windows(2) {
                    part.indices.extend([corners[0], pair[0], pair[1]]);
                }
            } else {
                let p = polygon.iter().map(|&i| self.points[i]).sum::<DVec3>() / polygon.len() as f64;
                let center = push(part, p, vertex(tri, p, self.epsilon)?)?;
                for i in 0..corners.len() {
                    part.indices.extend([center, corners[i], corners[(i+1)%corners.len()]]);
                }
            }
        }
        shell::validate(out.iter().map(|part| (part.positions.as_slice(), part.indices.as_slice())), cancel)
            .map_err(|e| format!("布尔结果未形成有效闭壳：{e}"))?;
        Ok(out)
    }
}

fn push(part: &mut NativePrimitiveTopology, p: DVec3, source: VertexSource) -> Result<u32, String> {
    let index = u32::try_from(part.positions.len()).map_err(|_| "布尔顶点索引超出 GLB 范围")?;
    part.positions.push(p.as_vec3());
    part.vertices.push(source);
    Ok(index)
}

fn vertex(tri: &Triangle, point: DVec3, epsilon: f64) -> Result<VertexSource, String> {
    let weights = tri.weights(point, epsilon)?;
    let mut sources: Vec<_> = tri.corners.into_iter().zip(weights)
        .filter(|(_,w)| *w > 1e-12).collect();
    if sources.len() == 1 && !tri.reverse { return Ok(VertexSource::Original(sources[0].0)); }
    sources.sort_unstable_by_key(|v| v.0);
    let sum = sources.iter().map(|v| v.1).sum::<f64>();
    for (_, w) in &mut sources { *w /= sum; }
    Ok(if tri.reverse { VertexSource::Reversed(sources) } else { VertexSource::Interpolated(sources) })
}

fn support(source: &VertexSource) -> [usize; 3] {
    let mut ids = [usize::MAX; 3];
    match source {
        VertexSource::Original(i) => ids[0] = *i,
        VertexSource::Interpolated(weights) | VertexSource::Reversed(weights) => {
            for (id, (i, _)) in ids.iter_mut().zip(weights) { *id = *i; }
        }
        _ => unreachable!("布尔角只从所属三角形插值"),
    }
    ids
}
