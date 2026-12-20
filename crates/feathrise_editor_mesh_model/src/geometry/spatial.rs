//! 冻结世界点、边和面的包围盒，缩小每次点击、悬停和框选的准确判断范围。

use feathrise_editor_animation_model::gizmo::GizmoCamera;
use bevy::{math::DVec3, prelude::*};
use super::{AtomicBool, check_cancel};

#[derive(Clone, Copy)]
pub(super) struct Bounds {
    min: Vec3,
    max: Vec3,
}

impl Bounds {
    pub(super) fn point(point: Vec3) -> Self {
        Self { min: point, max: point }
    }

    pub(super) fn include(self, point: Vec3) -> Self {
        Self { min: self.min.min(point), max: self.max.max(point) }
    }

    fn ray_near(self, origin: DVec3, direction: DVec3, mut far: f64) -> Option<f64> {
        let mut near: f64 = 0.0;
        for axis in 0..3 {
            // 顶点和包围盒来自相同的世界坐标，容忍投影往返产生的浮点舍入。
            let pad = f64::from(self.min[axis].abs().max(self.max[axis].abs()).max(1.0))
                * f64::from(f32::EPSILON) * 2.0;
            let min = f64::from(self.min[axis]) - pad;
            let max = f64::from(self.max[axis]) + pad;
            if direction[axis] == 0.0 {
                if origin[axis] < min || origin[axis] > max { return None; }
                continue;
            }
            let a = (min - origin[axis]) / direction[axis];
            let b = (max - origin[axis]) / direction[axis];
            near = near.max(a.min(b));
            far = far.min(a.max(b));
            if near > far { return None; }
        }
        Some(near)
    }

    fn intersects(self, camera: GizmoCamera, min: Vec2, max: Vec2) -> bool {
        let mut outside = u8::MAX;
        for x in [self.min.x, self.max.x] {
            for y in [self.min.y, self.max.y] {
                for z in [self.min.z, self.max.z] {
                    let p = camera.clip(Vec3::new(x, y, z));
                    if !p.is_finite() {
                        return true;
                    }
                    // 齐次裁剪保留跨近面的包围盒；只有所有角落同落在同一平面外才剔除。
                    let border = p.abs().max_element().max(1.0) * f32::EPSILON * 8.0;
                    let sides = [
                        p.x - 2.0 * min.x * p.w, 2.0 * max.x * p.w - p.x,
                        p.y + 2.0 * max.y * p.w, -2.0 * min.y * p.w - p.y,
                        p.z, p.w - p.z, p.w,
                    ];
                    let mask = sides.into_iter().enumerate().fold(0, |mask, (index, side)| {
                        mask | (u8::from(side < -border) << index)
                    });
                    outside &= mask;
                    if outside == 0 {
                        return true;
                    }
                }
            }
        }
        false
    }
}

struct Element {
    bounds: Bounds,
    index: usize,
}

struct Node {
    bounds: Bounds,
    kind: NodeKind,
}

enum NodeKind {
    Leaf(std::ops::Range<usize>),
    Branch([usize; 2]),
}

pub(super) struct ScreenIndex {
    order: Vec<usize>,
    nodes: Vec<Node>,
}

impl ScreenIndex {
    pub(super) fn new(count: usize, cancel: &AtomicBool, bounds: impl Fn(usize) -> Bounds) -> Result<Option<Self>, String> {
        // 少量几何直接遍历成本更低。细分会放大几何量，换代后无需继续构建旧索引。
        check_cancel(cancel)?;
        if count <= 64 { return Ok(None); }
        let mut elements = Vec::with_capacity(count);
        for index in 0..count {
            check_cancel(cancel)?;
            elements.push(Element { bounds: bounds(index), index });
        }
        let mut nodes = Vec::new();
        Self::build(&mut nodes, &mut elements, 0, cancel)?;
        Ok(Some(Self { order: elements.into_iter().map(|item| item.index).collect(), nodes }))
    }

    fn build(nodes: &mut Vec<Node>, items: &mut [Element], start: usize, cancel: &AtomicBool) -> Result<usize, String> {
        check_cancel(cancel)?;
        let bounds = items.iter().fold(items[0].bounds, |bounds, item| {
            bounds.include(item.bounds.min).include(item.bounds.max)
        });
        let root = nodes.len();
        nodes.push(Node { bounds, kind: NodeKind::Leaf(start..start + items.len()) });
        if items.len() > 12 {
            let span = bounds.max - bounds.min;
            let axis = if span.x >= span.y && span.x >= span.z { 0 } else if span.y >= span.z { 1 } else { 2 };
            let middle = items.len() / 2;
            items.select_nth_unstable_by(middle, |a, b| {
                let center = |item: &Element| item.bounds.min[axis] * 0.5 + item.bounds.max[axis] * 0.5;
                center(a).total_cmp(&center(b)).then_with(|| a.index.cmp(&b.index))
            });
            let (a, b) = items.split_at_mut(middle);
            let left = Self::build(nodes, a, start, cancel)?;
            let right = Self::build(nodes, b, start + middle, cancel)?;
            nodes[root].kind = NodeKind::Branch([left, right]);
        }
        Ok(root)
    }

    pub(super) fn visit(&self, camera: GizmoCamera, min: Vec2, max: Vec2, mut found: impl FnMut(usize) -> bool) {
        self.find(0, &|b| b.intersects(camera, min, max), &mut |i| !found(i));
    }

    /// 同一冻结包围盒同时服务屏幕候选和三角遮挡，不为 GLB 再维护一棵索引。
    pub(super) fn visit_ray(&self, origin: DVec3, direction: DVec3, far: f64,
        cancel: Option<&AtomicBool>, found: &mut impl FnMut(usize) -> bool) {
        // 即便后代包围盒全部落空，没有叶子回调，取消也能阻止继续深入。
        let near = |index: usize| {
            if cancel.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Relaxed)) { return None; }
            self.nodes[index].bounds.ray_near(origin, direction, far)
        };
        if near(0).is_some() { self.ray_branch(0, &near, found); }
    }

    /// 先访问沿射线较近的子树。遮挡只需一个真实交点，面拾取仍遍历全部候选确定最近面和同深度顺序。
    fn ray_branch(&self, index: usize, near: &impl Fn(usize) -> Option<f64>,
        found: &mut impl FnMut(usize) -> bool) -> bool {
        match &self.nodes[index].kind {
            NodeKind::Leaf(range) => self.order[range.clone()].iter().copied().any(found),
            NodeKind::Branch([a, b]) => match (near(*a), near(*b)) {
                (Some(left), Some(right)) => {
                    let (first, next) = if left <= right { (*a, *b) } else { (*b, *a) };
                    self.ray_branch(first, near, found) || self.ray_branch(next, near, found)
                }
                (Some(_), None) => self.ray_branch(*a, near, found),
                (None, Some(_)) => self.ray_branch(*b, near, found),
                (None, None) => false,
            },
        }
    }

    /// UV 包围盒只使用 XY。只需找到任一正面积重叠即可标记当前面，重合岛不枚举全部面配对。
    pub(super) fn first_xy(&self, bounds: Bounds, mut test: impl FnMut(usize) -> bool) -> Option<usize> {
        self.find(0, &|b| b.min.x < bounds.max.x && b.min.y < bounds.max.y
            && b.max.x > bounds.min.x && b.max.y > bounds.min.y, &mut test)
    }

    fn find(&self, index: usize, intersects: &impl Fn(Bounds) -> bool, test: &mut impl FnMut(usize) -> bool)
        -> Option<usize>
    {
        let node = &self.nodes[index];
        if !intersects(node.bounds) { return None; }
        match &node.kind {
            NodeKind::Leaf(range) => self.order[range.clone()].iter().copied().find(|&i| test(i)),
            NodeKind::Branch([a, b]) => self.find(*a, intersects, test)
                .or_else(|| self.find(*b, intersects, test)),
        }
    }
}
