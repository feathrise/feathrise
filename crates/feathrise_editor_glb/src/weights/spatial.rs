//! 静置姿势下的网格空间索引。选择、可见性与镜像命中均在后台复用同一份索引。

use crate::files::active;
use bevy::prelude::*;
use feathrise_editor_core::view_projection::ViewProjection;
use feathrise_editor_glb_model::weights::MirrorPlane;
use std::{cell::Cell, ops::Range, sync::atomic::AtomicBool};

// 后台构建和遍历共用取消票据，旧结果不会占住单飞任务直到整张网格处理完。
const CANCEL_BATCH: usize = 4096;
const VISIT_BATCH: usize = 256;

#[derive(Clone, Copy)]
struct Bounds {
    min: Vec3,
    max: Vec3,
}

impl Bounds {
    fn point(point: Vec3) -> Self {
        Self {
            min: point,
            max: point,
        }
    }

    fn extend(self, other: Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }

    fn center(self) -> Vec3 {
        self.min.midpoint(self.max)
    }

    fn ray(self, ray: Ray3d, limit: f32) -> bool {
        let mut enter = 0.0_f32;
        let mut exit = limit;
        for axis in 0..3 {
            let origin = ray.origin[axis];
            let direction = ray.direction[axis];
            if direction.abs() < 1e-9 {
                if origin < self.min[axis] || origin > self.max[axis] {
                    return false;
                }
            } else {
                let a = (self.min[axis] - origin) / direction;
                let b = (self.max[axis] - origin) / direction;
                enter = enter.max(a.min(b));
                exit = exit.min(a.max(b));
                if enter > exit {
                    return false;
                }
            }
        }
        true
    }

    fn projected(self, view: ViewProjection, low: Vec2, high: Vec2) -> bool {
        let mut minimum = Vec2::splat(f32::INFINITY);
        let mut maximum = -minimum;
        for x in [self.min.x, self.max.x] {
            for y in [self.min.y, self.max.y] {
                for z in [self.min.z, self.max.z] {
                    // 跨近裁剪面时继续向下测试，避免把可见的一部分误剪掉。
                    let Some(point) = view.project(Vec3::new(x, y, z)) else {
                        return true;
                    };
                    minimum = minimum.min(point);
                    maximum = maximum.max(point);
                }
            }
        }
        minimum.cmple(high).all() && maximum.cmpge(low).all()
    }
}

struct Branch {
    bounds: Bounds,
    children: Option<[usize; 2]>,
    entries: Range<usize>,
}

struct Bvh {
    order: Vec<u32>,
    branches: Vec<Branch>,
}

impl Bvh {
    fn new(count: usize, bounds: impl Fn(u32) -> Bounds, cancel: &AtomicBool) -> Result<Self, String> {
        active(cancel)?;
        if count.checked_sub(1).is_some_and(|last| u32::try_from(last).is_err()) {
            return Err("空间索引无法表示此顶点或三角形下标".into());
        }
        let mut order = Vec::new();
        order.try_reserve_exact(count).map_err(|_| "无法分配空间索引")?;
        for index in 0..count {
            if index % CANCEL_BATCH == 0 { active(cancel)?; }
            order.push(index as u32);
        }
        let mut tree = Self {
            order,
            branches: Vec::new(),
        };
        if count > 0 {
            tree.split(0..count, &bounds, cancel)?;
        }
        active(cancel)?;
        Ok(tree)
    }

    fn split(&mut self, entries: Range<usize>, bounds: &impl Fn(u32) -> Bounds, cancel: &AtomicBool) -> Result<usize, String> {
        let node = self.branches.len();
        let mut merged = None;
        for chunk in self.order[entries.clone()].chunks(CANCEL_BATCH) {
            active(cancel)?;
            for &entry in chunk {
                let current = bounds(entry);
                merged = Some(merged.map_or(current, |old: Bounds| old.extend(current)));
            }
        }
        let merged = merged.expect("分支至少含一个元素");
        self.branches.push(Branch {
            bounds: merged,
            children: None,
            entries: entries.clone(),
        });
        if entries.len() > 12 {
            let span = merged.max - merged.min;
            let axis = if span.x >= span.y && span.x >= span.z {
                0
            } else if span.y >= span.z {
                1
            } else {
                2
            };
            let middle = entries.len() / 2;
            // 标准库单次划分内部不能检查取消；前后检查并通过专项实测其最长等待。
            active(cancel)?;
            self.order[entries.clone()].select_nth_unstable_by(middle, |&a, &b| {
                bounds(a).center()[axis]
                    .total_cmp(&bounds(b).center()[axis])
                    .then(a.cmp(&b))
            });
            active(cancel)?;
            let split = entries.start + middle;
            let left = self.split(entries.start..split, bounds, cancel)?;
            let right = self.split(split..entries.end, bounds, cancel)?;
            self.branches[node].children = Some([left, right]);
        }
        Ok(node)
    }

    fn visit(
        &self,
        visible: &impl Fn(Bounds) -> bool,
        hit: &mut impl FnMut(u32) -> Result<(), String>,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        active(cancel)?;
        self.visit_node(0, visible, hit, cancel, &mut 0)?;
        active(cancel)
    }

    fn visit_node(
        &self,
        index: usize,
        visible: &impl Fn(Bounds) -> bool,
        hit: &mut impl FnMut(u32) -> Result<(), String>,
        cancel: &AtomicBool,
        visited: &mut usize,
    ) -> Result<(), String> {
        *visited += 1;
        if *visited % VISIT_BATCH == 0 { active(cancel)?; }
        let Some(branch) = self.branches.get(index) else {
            return Ok(());
        };
        if !visible(branch.bounds) {
            return Ok(());
        }
        if let Some([left, right]) = branch.children {
            self.visit_node(left, visible, hit, cancel, visited)?;
            self.visit_node(right, visible, hit, cancel, visited)?;
        } else {
            for &entry in &self.order[branch.entries.clone()] {
                hit(entry)?;
            }
        }
        Ok(())
    }
}

pub(super) struct Points {
    pub positions: Vec<Vec3>,
    neighbors: Vec<Vec<u32>>,
    tree: Bvh,
}

impl Points {
    /// 动作姿态只做拾取，邻接关系仍由静置图元复用。
    pub fn for_selection(positions: Vec<Vec3>, cancel: &AtomicBool) -> Result<Self, String> {
        let tree = Bvh::new(positions.len(), |i| Bounds::point(positions[i as usize]), cancel)?;
        Ok(Self {
            positions,
            neighbors: Vec::new(),
            tree,
        })
    }

    pub fn new(positions: Vec<Vec3>, indices: &[u32], cancel: &AtomicBool) -> Result<Self, String> {
        let tree = Bvh::new(positions.len(), |i| Bounds::point(positions[i as usize]), cancel)?;
        let mut neighbors = Vec::new();
        neighbors.try_reserve_exact(positions.len()).map_err(|_| "无法分配顶点邻接表")?;
        for chunk in positions.chunks(CANCEL_BATCH) {
            active(cancel)?;
            neighbors.resize_with(neighbors.len() + chunk.len(), Vec::new);
        }
        for (face_index, face) in indices.chunks_exact(3).enumerate() {
            if face_index % CANCEL_BATCH == 0 { active(cancel)?; }
            for corner in 0..3 {
                let entries = &mut neighbors[face[corner] as usize];
                entries.extend([face[(corner + 1) % 3], face[(corner + 2) % 3]]);
            }
        }
        for (index, adjacent) in neighbors.iter_mut().enumerate() {
            if index % CANCEL_BATCH == 0 { active(cancel)?; }
            // 单个高连接度顶点的排序同样由专项测量，排序前后检查取消。
            adjacent.sort_unstable();
            active(cancel)?;
            let mut used = 0;
            for read in 0..adjacent.len() {
                if read % CANCEL_BATCH == 0 { active(cancel)?; }
                let other = adjacent[read];
                if other as usize != index && (used == 0 || adjacent[used - 1] != other) {
                    adjacent[used] = other;
                    used += 1;
                }
            }
            adjacent.truncate(used);
        }
        active(cancel)?;
        Ok(Self {
            positions,
            neighbors,
            tree,
        })
    }

    pub fn neighbors(&self, index: u32) -> &[u32] {
        &self.neighbors[index as usize]
    }

    pub fn projected(
        &self,
        view: ViewProjection,
        min: Vec2,
        max: Vec2,
        cancel: &AtomicBool,
        mut hit: impl FnMut(u32, Vec2, Vec3) -> Result<(), String>,
    ) -> Result<(), String> {
        self.tree.visit(
            &|bounds| bounds.projected(view, min, max),
            &mut |index| {
                let position = self.positions[index as usize];
                if let Some(point) = view.project(position)
                    && point.cmpge(min).all()
                    && point.cmple(max).all()
                {
                    hit(index, point, position)?;
                }
                Ok(())
            },
            cancel,
        )
    }

    fn nearest(&self, wanted: Vec3, limit: f32, cancel: &AtomicBool) -> Result<Option<u32>, String> {
        let distance = Cell::new(limit * limit);
        let mut selected = None;
        self.tree.visit(
            &|bounds| {
                wanted.distance_squared(wanted.clamp(bounds.min, bounds.max)) <= distance.get()
            },
            &mut |index| {
                let length = wanted.distance_squared(self.positions[index as usize]);
                if length < distance.get()
                    || length == distance.get() && selected.is_some_and(|old| index < old)
                {
                    distance.set(length);
                    selected = Some(index);
                }
                Ok(())
            },
            cancel,
        )?;
        Ok(selected)
    }

    pub fn reflected(
        &self,
        index: u32,
        plane: MirrorPlane,
        tolerance: f32,
        cancel: &AtomicBool,
        mut hit: impl FnMut(u32),
    ) -> Result<(), String> {
        active(cancel)?;
        let point = self.positions[index as usize];
        let seam = tolerance * 0.001;
        if (point - plane.center).dot(plane.axis).abs() <= seam {
            return Ok(());
        }
        let Some(other) = self
            .nearest(plane.reflect(point), tolerance, cancel)?
            .filter(|&other| other != index)
        else {
            return Ok(());
        };
        let anchor = self.positions[other as usize];
        let seam_distance = seam * seam;
        let Some(back) = self.nearest(plane.reflect(anchor), tolerance, cancel)? else {
            return Ok(());
        };
        if point.distance_squared(self.positions[back as usize]) > seam_distance {
            return Ok(());
        }
        // 只采用相互最近的另一侧点组。位置重合的 UV 接缝顶点一起采用，避免蒙皮撕缝。
        self.tree.visit(
            &|bounds| {
                anchor.distance_squared(anchor.clamp(bounds.min, bounds.max)) <= seam_distance
            },
            &mut |other| {
                if other != index
                    && anchor.distance_squared(self.positions[other as usize]) <= seam_distance
                {
                    hit(other);
                }
                Ok(())
            },
            cancel,
        )
    }
}

pub(super) struct Occlusion {
    triangles: Vec<[Vec3; 3]>,
    tree: Bvh,
}

impl Occlusion {
    pub fn new(triangles: Vec<[Vec3; 3]>, cancel: &AtomicBool) -> Result<Self, String> {
        let tree = Bvh::new(triangles.len(), |index| {
            let [a, b, c] = triangles[index as usize];
            Bounds {
                min: a.min(b).min(c),
                max: a.max(b).max(c),
            }
        }, cancel)?;
        Ok(Self { triangles, tree })
    }

    /// 用同一棵三角形树搜索最近表面。返回原面的编号和三个插值系数。
    pub fn nearest_surface(&self, point: Vec3, cancel: &AtomicBool) -> Result<(usize, Vec3), String> {
        let distance = Cell::new(f32::INFINITY);
        let mut best = None;
        self.tree.visit(
            &|bounds| point.distance_squared(point.clamp(bounds.min, bounds.max)) <= distance.get(),
            &mut |index| {
                let [a, b, c] = self.triangles[index as usize];
                let normal = (b - a).cross(c - a);
                let area = normal.length_squared();
                let mut consider = |at: Vec3, blend: Vec3| {
                    let d = at.distance_squared(point);
                    if d < distance.get() || d == distance.get() && best.is_some_and(|(i, _)| (index as usize) < i) {
                        distance.set(d);
                        best = Some((index as usize, blend));
                    }
                };
                if area > 0.0 {
                    let v = normal.dot((point - a).cross(c - a)) / area;
                    let w = normal.dot((b - a).cross(point - a)) / area;
                    if v >= 0.0 && w >= 0.0 && v + w <= 1.0 {
                        consider(a + (b - a) * v + (c - a) * w, Vec3::new(1.0 - v - w, v, w));
                        return Ok(());
                    }
                }
                // 投影在面外或三角形退化时，最近点一定在边上。
                for (p, q, x, y) in [(a,b,Vec3::X,Vec3::Y), (b,c,Vec3::Y,Vec3::Z), (c,a,Vec3::Z,Vec3::X)] {
                    let edge = q - p;
                    let t = if edge == Vec3::ZERO { 0.0 } else {
                        ((point - p).dot(edge) / edge.length_squared()).clamp(0.0, 1.0)
                    };
                    consider(p.lerp(q, t), x.lerp(y, t));
                }
                Ok(())
            },
            cancel,
        )?;
        best.ok_or_else(|| "来源图元没有可采样的三角面".into())
    }

    pub fn visible(&self, ray: Ray3d, point: Vec3, tolerance: f32) -> bool {
        self.visible_cancellable(ray, point, tolerance, &AtomicBool::new(false))
            .expect("未取消的遮挡查询不会失败")
    }

    pub fn visible_cancellable(&self, ray: Ray3d, point: Vec3, tolerance: f32, cancel: &AtomicBool) -> Result<bool, String> {
        active(cancel)?;
        let limit = (point - ray.origin).dot(*ray.direction) - tolerance;
        if limit <= 0.0 {
            return Ok(true);
        }
        let occluded = Cell::new(false);
        self.tree.visit(
            &|bounds| !occluded.get() && bounds.ray(ray, limit),
            &mut |index| {
                if hit_triangle(ray, self.triangles[index as usize])
                    .is_some_and(|depth| depth < limit)
                {
                    occluded.set(true);
                }
                Ok(())
            },
            cancel,
        )?;
        Ok(!occluded.get())
    }
}

fn hit_triangle(ray: Ray3d, [a, b, c]: [Vec3; 3]) -> Option<f32> {
    let edge_ab = b - a;
    let edge_ac = c - a;
    let cross = ray.direction.cross(edge_ac);
    let determinant = edge_ab.dot(cross);
    if determinant.abs() <= 1e-10 {
        return None;
    }
    let reciprocal = determinant.recip();
    let local = ray.origin - a;
    let u = local.dot(cross) * reciprocal;
    let v_cross = local.cross(edge_ab);
    let v = ray.direction.dot(v_cross) * reciprocal;
    let depth = edge_ac.dot(v_cross) * reciprocal;
    (u >= -1e-5 && v >= -1e-5 && u + v <= 1.0 + 1e-5 && depth >= 0.0).then_some(depth)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    #[test]
    fn nearest_triangle_blocks_hidden_vertices_but_not_its_own_vertices() {
        let cancel = AtomicBool::new(false);
        let index = Occlusion::new(vec![[
            Vec3::new(-1.0, -1.0, 1.0),
            Vec3::new(1.0, -1.0, 1.0),
            Vec3::new(0.0, 1.0, 1.0),
        ]], &cancel).unwrap();
        let ray = Ray3d::new(Vec3::ZERO, Dir3::Z);
        assert!(index.visible(ray, Vec3::Z, 0.001));
        assert!(!index.visible(ray, Vec3::Z * 2.0, 0.001));
        let clear_ray = Ray3d::new(Vec3::X * 3.0, Dir3::Z);
        assert!(index.visible(clear_ray, Vec3::X * 3.0 + Vec3::Z * 2.0, 0.001));
        cancel.store(true, Ordering::Release);
        assert!(index.visible_cancellable(ray, Vec3::Z * 2.0, 0.001, &cancel).is_err());
    }

    #[test]
    fn mirror_pairs_coincident_seams_and_rejects_unmatched_points() {
        let positions = vec![
            Vec3::new(-1.0, 0.0, 0.0),
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(-1.0, 0.005, 0.0),
        ];
        let cancel = AtomicBool::new(false);
        let points = Points::new(positions, &[], &cancel).unwrap();
        let plane = MirrorPlane {
            center: Vec3::ZERO,
            axis: Vec3::X,
        };
        let mut mirrored = Vec::new();
        points.reflected(0, plane, 0.01, &cancel, |index| mirrored.push(index)).unwrap();
        assert_eq!(mirrored, [1, 2]);
        mirrored.clear();
        points.reflected(3, plane, 0.01, &cancel, |index| mirrored.push(index)).unwrap();
        assert!(mirrored.is_empty());
    }

    #[test]
    fn spatial_index_construction_and_query_honor_inflight_cancellation() {
        let cancel = AtomicBool::new(false);
        let calls = Cell::new(0);
        let size = CANCEL_BATCH * 4;
        let result = Bvh::new(size, |index| {
            let next = calls.get() + 1;
            calls.set(next);
            if next == 30 { cancel.store(true, Ordering::Release); }
            Bounds::point(Vec3::new(index as f32, 0.0, 0.0))
        }, &cancel);
        assert!(result.is_err());
        assert_eq!(calls.get(), CANCEL_BATCH, "构建期间取消应在下一批检查点生效");

        cancel.store(false, Ordering::Release);
        let tree = Bvh::new(size, |index| Bounds::point(Vec3::new(index as f32, 0.0, 0.0)), &cancel).unwrap();
        let mut hits = Vec::new();
        tree.visit(&|_| true, &mut |index| { hits.push(index); Ok(()) }, &cancel).unwrap();
        hits.sort_unstable();
        assert_eq!(hits, (0..size as u32).collect::<Vec<_>>(), "未取消时必须保留全部原始顶点");

        hits.clear();
        let result = tree.visit(&|_| true, &mut |index| {
            hits.push(index);
            if hits.len() == 30 { cancel.store(true, Ordering::Release); }
            Ok(())
        }, &cancel);
        assert!(result.is_err());
        assert!(hits.len() < size, "查询期间取消不能继续遍历整张网格");
    }

    #[test]
    fn spatial_neighbors_preserve_sorted_unique_original_indices() {
        let cancel = AtomicBool::new(false);
        let points = Points::new(vec![Vec3::ZERO; 5], &[0, 2, 1, 0, 1, 3, 0, 0, 2, 4, 3, 1], &cancel).unwrap();
        assert_eq!(points.neighbors(0), &[1, 2, 3]);
        assert_eq!(points.neighbors(1), &[0, 2, 3, 4]);
        assert_eq!(points.neighbors(4), &[1, 3]);
        cancel.store(true, Ordering::Release);
        assert!(Points::new(vec![Vec3::ZERO], &[], &cancel).is_err());
        assert!(Occlusion::new(Vec::new(), &cancel).is_err());
    }

    // 单独运行以测量当前硬件：可指定本轮隔离夹具 GLB，默认采用同规模合成数据。
    #[test]
    #[ignore = "需要单独测量约 39.6 万顶点的取消延迟"]
    fn spatial_large_selection_cancel_latency() {
        use std::time::Instant;

        let positions: Vec<Vec3> = if let Some(path) = std::env::var_os("FEATHRISE_WEIGHT_SPATIAL_GLTF") {
            let bytes = std::fs::read(path).expect("读取隔离夹具 GLB");
            let gltf = gltf::Gltf::from_slice(&bytes).expect("解析夹具 GLB");
            let primitive = gltf.meshes().flat_map(|mesh| mesh.primitives())
                .max_by_key(|primitive| primitive.get(&gltf::Semantic::Positions).map_or(0, |a| a.count()))
                .expect("夹具包含图元");
            primitive.reader(|_| gltf.blob.as_deref()).read_positions().expect("读取顶点")
                .map(Vec3::from_array).collect()
        } else {
            (0..396_294).map(|index| Vec3::new((index % 631) as f32, (index / 631) as f32, 0.0)).collect()
        };
        assert_eq!(positions.len(), 396_294, "该专项应使用预期规模的隔离夹具");
        let cancel = AtomicBool::new(false);
        let calls = Cell::new(0);
        let start = Cell::new(None);
        let result = Bvh::new(positions.len(), |index| {
            let next = calls.get() + 1;
            calls.set(next);
            // 根节点包围盒扫描完成后，下一次取值发生在标准库划分内部。
            if next == positions.len() + 1 {
                start.set(Some(Instant::now()));
                cancel.store(true, Ordering::Release);
            }
            Bounds::point(positions[index as usize])
        }, &cancel);
        let selection_delay = start.get().expect("应在根节点划分期间发出取消").elapsed();
        assert!(result.is_err());

        // 人工构造高连接度顶点，测量一次完整邻接排序，作为取消等待的保守上界。
        let mut adjacency = Vec::with_capacity((positions.len() - 2) * 2);
        for index in 0..positions.len() - 2 {
            let vertex = |value| ((value * 48_271) % (positions.len() - 1) + 1) as u32;
            adjacency.extend([vertex(index), vertex(index + 1)]);
        }
        let begin = Instant::now();
        adjacency.sort_unstable();
        let adjacency_upper_bound = begin.elapsed();
        println!("空间索引取消测量：顶点={}，根划分取消后={selection_delay:?}，高连接度单次邻接排序={adjacency_upper_bound:?}", positions.len());
    }
}
