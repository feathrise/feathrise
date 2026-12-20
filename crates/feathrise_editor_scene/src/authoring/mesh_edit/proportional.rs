//! 手势冻结比例编辑参数，权重由公共工作网格的连通边计算。
use super::{geometry::WorldMesh, selection::MeshSelection, types::{MeshEditAction, Proportional}};
use feathrise_editor_mesh_model::brush::BrushOperations;
use std::sync::atomic::AtomicBool;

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
    pub(super) fn influence(&self, operations: &BrushOperations, mesh: &WorldMesh, selected: &MeshSelection, cancel: &AtomicBool)
        -> Result<(MeshSelection, Vec<f32>), String> {
        if !self.enabled || selected.len() == mesh.vertices.len() { return Ok((selected.clone(), Vec::new())); }
        (operations.influence)(mesh, selected, self.radius, self.linear, cancel)
    }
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
        let operations = feathrise_editor_mesh::OPERATIONS.brush;
        assert!(settings.influence(operations, &mesh, &selected, &AtomicBool::new(true)).is_err());
        let (mask, weights) = settings.influence(operations, &mesh, &selected, &Default::default()).unwrap();
        assert_eq!(mask.len(), 3);
        assert_eq!(weights, [1.0, 0.5, 0.75, 0.0, 0.0, 0.0]);
        settings.adjust(MeshEditAction::ToggleLinearFalloff);
        assert_eq!(settings.influence(operations, &mesh, &selected, &Default::default()).unwrap().1[2], 0.84375);
        settings.adjust(MeshEditAction::ProportionalRadius(false));
        assert_eq!(settings.influence(operations, &mesh, &selected, &Default::default()).unwrap().1[1], 0.0);
        assert_eq!(selected.len(), 1);
    }
}
