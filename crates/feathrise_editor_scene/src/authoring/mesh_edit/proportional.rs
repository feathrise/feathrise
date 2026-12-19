//! 比例编辑沿可编辑网格边传播。用世界边长计算最短路径，避免手臂带动靠近但不相连的衣摆。
use super::{geometry::WorldMesh, jobs::check_cancel, selection::MeshSelection, types::{MeshEditAction, Proportional}};
use std::{cmp::Reverse, collections::BinaryHeap, sync::atomic::AtomicBool};

impl Proportional {
    pub(super) fn adjust(&mut self, action: MeshEditAction) -> String {
        match action {
            MeshEditAction::ToggleProportional => self.enabled = !self.enabled,
            MeshEditAction::ToggleLinearFalloff => self.linear = !self.linear,
            MeshEditAction::ProportionalRadius(increase) => {
                let next = self.radius * if increase { 2.0 } else { 0.5 };
                if !next.is_finite() || next == 0.0 { return "半径已达可表示的精度范围".into(); }
                self.radius = next;
            }
            _ => unreachable!("只有比例编辑控件可以调整衰减"),
        }
        if !self.enabled { return "已关闭比例编辑".into(); }
        let falloff = if self.linear { "线性" } else { "平滑" };
        format!("比例编辑 · 沿相连边衰减 · 半径 {} 米 · {falloff}", self.radius)
    }

    /// 只在原手势的后台候选中调用，结果不改变用户的选择。空权重表表示只有选区受全量变换。
    pub(super) fn influence(&self, mesh: &WorldMesh, selected: &MeshSelection, cancel: &AtomicBool)
        -> Result<(MeshSelection, Vec<f32>), String> {
        if !self.enabled || selected.len() == mesh.vertices.len() { return Ok((selected.clone(), Vec::new())); }
        let radius = f64::from(self.radius);
        if !radius.is_finite() || radius <= 0.0 { return Err("比例编辑半径必须大于零".into()); }
        let mut adjacent = vec![Vec::new(); mesh.vertices.len()];
        for &[a, b] in mesh.edges() {
            check_cancel(cancel)?;
            let length = mesh.vertices[a].as_dvec3().distance(mesh.vertices[b].as_dvec3());
            if length < radius {
                adjacent[a].push((b, length));
                adjacent[b].push((a, length));
            }
        }
        let mut distance = vec![radius; mesh.vertices.len()];
        let mut queue = BinaryHeap::new();
        for vertex in selected.iter() {
            check_cancel(cancel)?;
            *distance.get_mut(vertex).ok_or("比例编辑选区已失效")? = 0.0;
            queue.push(Reverse((0, vertex)));
        }
        // 非负有限数的位序等于数值顺序。多源最短路只向半径内传播，共享点只变换一次。
        while let Some(Reverse((bits, v))) = queue.pop() {
            check_cancel(cancel)?;
            let d = f64::from_bits(bits);
            if d > distance[v] { continue; }
            for &(neighbor, length) in &adjacent[v] {
                let next = d + length;
                if next < distance[neighbor] {
                    distance[neighbor] = next;
                    queue.push(Reverse((next.to_bits(), neighbor)));
                }
            }
        }
        let mut mask = selected.clone();
        let mut weights = Vec::with_capacity(distance.len());
        for (index, d) in distance.into_iter().enumerate() {
            check_cancel(cancel)?;
            let t = 1.0 - d / radius;
            let weight = if self.linear { t } else { t * t * (3.0 - 2.0 * t) } as f32;
            if weight > 0.0 { mask.insert(index); }
            weights.push(weight);
        }
        Ok((mask, weights))
    }
}

pub(super) fn factor(weights: &[f32], index: usize) -> f32 {
    if weights.is_empty() { 1.0 } else { weights[index] }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::math::{Mat4, Vec3};

    #[test]
    fn radius_follows_connected_world_edges_and_uses_the_closest_source() {
        let mesh = super::super::geometry::native_world_mesh(&[
            (vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![0,1,2]),
            (vec![Vec3::Z * 0.01, Vec3::Z, Vec3::Z + Vec3::X], vec![0,1,2]),
        ], Mat4::from_scale(Vec3::new(2.0, 1.0, 1.0))).unwrap();
        let mut settings = Proportional { enabled: true, radius: 4.0, linear: true };
        let selected = MeshSelection::single(0);
        assert!(settings.influence(&mesh, &selected, &AtomicBool::new(true)).is_err());
        let (mask, weights) = settings.influence(&mesh, &selected, &Default::default()).unwrap();
        assert_eq!(mask.len(), 3);
        assert_eq!(weights, [1.0, 0.5, 0.75, 0.0, 0.0, 0.0]);
        settings.adjust(MeshEditAction::ToggleLinearFalloff);
        assert_eq!(settings.influence(&mesh, &selected, &Default::default()).unwrap().1[2], 0.84375);
        settings.adjust(MeshEditAction::ProportionalRadius(false));
        assert_eq!(settings.influence(&mesh, &selected, &Default::default()).unwrap().1[1], 0.0);
        assert_eq!(selected.len(), 1);
    }
}
