//! 角色建模共用的只读网格分析、选区定位与精确微调。解析和遍历只在有界队列中执行。
use super::{
    MeshEditState, MeshElementKind, MeshIssue,
    jobs::{JobKind, Prepared}, mesh_geometry::WorldMesh, quality,
    selection_geometry::{SelectionGeometry, SelectionInput},
};
use std::sync::{Arc, Weak};

pub(super) struct Inspection {
    owner: Weak<WorldMesh>,
    report: quality::Report,
}

impl MeshEditState {
    fn inspection(&self) -> Option<&quality::Report> {
        let result = self.inspection.as_ref()?;
        Weak::ptr_eq(&result.owner, &Arc::downgrade(self.world_mesh.as_ref()?)).then_some(&result.report)
    }

    pub(crate) fn inspecting(&self) -> bool { self.inspection().is_some() }

    pub(crate) fn issue_count(&self, issue: MeshIssue) -> usize {
        self.inspection().map_or(0, |report| report.count(issue))
    }

    pub(super) fn inspect(&mut self, ops: feathrise_editor_mesh_model::MeshOperations, mesh: Arc<WorldMesh>) -> &'static str {
        if self.inspection.take().is_some_and(|i| i.owner.ptr_eq(&Arc::downgrade(&mesh))) {
            return "已关闭网格检查";
        }
        let source = self.surface_source().cloned();
        self.jobs.submit(JobKind::Analyze, move |cancel| {
            let report = (ops.check)(&mesh, source.as_deref().map(super::native_source::NativeSource::inspection_geometry), cancel)?;
            Ok(Prepared::Checked(Inspection { owner: Arc::downgrade(&mesh), report }))
        });
        "正在检查拓扑和法线"
    }

    pub(super) fn select_loop(&mut self, ops: &'static feathrise_editor_mesh_model::brush::BrushOperations,
        mesh: Arc<WorldMesh>, ring: bool) -> &'static str {
        if self.kind != MeshElementKind::Edge || self.selected.is_empty() { return "请先选择一条或多条边"; }
        let seeds = self.selected.clone();
        self.resolve_selection(seeds.clone(), SelectionInput::Elements(MeshElementKind::Edge), false, move |cancel| {
            let selected = (ops.select)(&mesh, &seeds, ring, cancel)?;
            SelectionGeometry::build(&mesh, MeshElementKind::Edge, selected, false, cancel)
        });
        "正在沿网格扩选"
    }

    pub(super) fn accept_analysis(&mut self, result: Prepared) -> Result<String, String> {
        let mesh = self.world_mesh.as_ref().ok_or("网格已退出")?;
        match result {
            Prepared::Checked(result) if result.owner.ptr_eq(&Arc::downgrade(mesh)) => {
                self.inspection = Some(result);
                let categories = MeshIssue::ALL.into_iter().filter(|&i| self.issue_count(i) > 0).count();
                Ok(if categories == 0 { "网格检查完成，未发现拓扑或法线异常".into() }
                    else { format!("网格检查完成，共 {categories} 类结果，点击类别定位") })
            }
            _ => Err("网格已改变，请重新检查".into()),
        }
    }

    pub(super) fn locate_issue(&mut self, issue: MeshIssue) -> Result<String, String> {
        let report = self.inspection().ok_or("网格已改变，请重新检查")?;
        let (kind, selection) = report.selection(issue);
        if selection.is_empty() { return Err("当前没有可定位的元素".into()); }
        let mesh = self.world_mesh.as_ref().expect("检查报告已核对网格").clone();
        let local = mesh.local_selection(kind, selection.iter());
        let selected = selection.clone();
        let ready = self.resolve_selection(self.selected.clone(), SelectionInput::Elements(kind), local, move |cancel| {
            SelectionGeometry::build(&mesh, kind, selected, false, cancel)
        });
        Ok(if ready { format!("{} · 已选 {} {}", issue.label(), self.selected.len(), kind.label()) }
            else { format!("正在定位{}，Esc 取消", issue.label()) })
    }

    /// 按钮与当前指针预览使用相同的实际参数，单位转换只发生在显示和微调时。
    pub(crate) fn adjustment(&self) -> Option<(bool, f32, bool)> {
        let movement = self.movement.as_ref()?;
        if movement.gesture.confirm_pending { return None; }
        let (slide, value) = movement.gesture.adjustment()?;
        Some((slide, value, movement.gesture.parameter.is_some()))
    }
}
