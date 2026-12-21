//! 检查结果和工作网格共用身份，换代后旧报告自动失效。
use super::{MeshEditState, MeshIssue, mesh_geometry::WorldMesh, quality};
use std::sync::{Arc, Weak};

pub struct Inspection {
    pub owner: Weak<WorldMesh>,
    pub report: quality::Report,
}

impl MeshEditState {
    pub fn inspection(&self) -> Option<&quality::Report> {
        let result = self.inspection.as_ref()?;
        Weak::ptr_eq(&result.owner, &Arc::downgrade(self.world_mesh.as_ref()?)).then_some(&result.report)
    }

    pub fn inspecting(&self) -> bool { self.inspection().is_some() }

    pub fn issue_count(&self, issue: MeshIssue) -> usize {
        self.inspection().map_or(0, |report| report.count(issue))
    }

    /// 按钮与当前指针预览使用相同的实际参数，单位转换只发生在显示和微调时。
    pub fn adjustment(&self) -> Option<(bool, f32, bool)> {
        let movement = self.movement.as_ref()?;
        if movement.gesture.confirm_pending { return None; }
        let (slide, value) = movement.gesture.adjustment()?;
        Some((slide, value, movement.gesture.parameter.is_some()))
    }
}
