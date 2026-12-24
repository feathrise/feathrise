//! 双精度包围盒索引。三角求交、内部判别和缝边补点使用同一遍历，避免每个面扫描整片模型。
use super::{check_cancel, AtomicBool, DVec3};

#[derive(Clone, Copy)]
pub(super) struct Bounds {
    min: DVec3,
    max: DVec3,
}

impl Bounds {
    pub fn point(p: DVec3) -> Self {
        Self { min: p, max: p }
    }

    pub fn with(self, p: DVec3) -> Self {
        Self { min: self.min.min(p), max: self.max.max(p) }
    }

    pub fn ray(p: DVec3) -> Self {
        Self { min: p, max: DVec3::new(f64::INFINITY, p.y, p.z) }
    }
}

struct Node {
    bounds: Bounds,
    // 子树按先序紧邻存放；包围盒不相交时，直接跳到整棵子树之后。
    end: usize,
    item: Option<usize>,
}

pub(super) struct Index(Vec<Node>);

impl Index {
    pub fn new(count: usize, bounds: impl Fn(usize) -> Bounds, cancel: &AtomicBool) -> Result<Self, String> {
        let mut tree = Self(Vec::new());
        let mut items = Vec::with_capacity(count);
        for i in 0..count {
            check_cancel(cancel)?;
            items.push((i, bounds(i)));
        }
        if !items.is_empty() {
            tree.build(&mut items, cancel)?;
        }
        Ok(tree)
    }

    fn build(&mut self, items: &mut [(usize, Bounds)], cancel: &AtomicBool) -> Result<(), String> {
        let mut bounds = items[0].1;
        for &(_, b) in items.iter() {
            check_cancel(cancel)?;
            bounds = bounds.with(b.min).with(b.max);
        }
        let start = self.0.len();
        self.0.push(Node { bounds, end: 0, item: (items.len() == 1).then_some(items[0].0) });
        if items.len() > 1 {
            let axis = (bounds.max - bounds.min).max_position();
            let mid = items.len() / 2;
            let center = |b: Bounds| b.min[axis] + b.max[axis];
            items.select_nth_unstable_by(mid, |a, b| center(a.1).total_cmp(&center(b.1)).then(a.0.cmp(&b.0)));
            let (left, right) = items.split_at_mut(mid);
            self.build(left, cancel)?;
            self.build(right, cancel)?;
        }
        self.0[start].end = self.0.len();
        Ok(())
    }

    pub fn query(&self, bounds: Bounds, tolerance: f64) -> impl Iterator<Item = usize> + '_ {
        let min = bounds.min - DVec3::splat(tolerance);
        let max = bounds.max + DVec3::splat(tolerance);
        let mut i = 0;
        std::iter::from_fn(move || {
            while let Some(node) = self.0.get(i) {
                if node.bounds.min.cmpgt(max).any() || node.bounds.max.cmplt(min).any() {
                    i = node.end;
                } else {
                    i += 1;
                    if let Some(item) = node.item {
                        return Some(item);
                    }
                }
            }
            None
        })
    }
}
