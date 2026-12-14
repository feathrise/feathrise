//! 检查结果绑定当前 GLB 草稿和工作网格。定位只换面选区，不写历史，也不限制正常 UV 操作。
use super::{Arc, MeshEditState, NativeSource, Report, Weak, WorldMesh};
use crate::authoring::mesh_edit::{UvCheck, selection::MeshSelection};
use feathrise_editor_ui::localization::EditorLocale;

#[derive(Default)]
pub(in crate::authoring::mesh_edit) struct Inspection {
    pub open: bool,
    pub(super) published: Option<Published>,
}

pub(super) struct Published {
    pub source: Weak<NativeSource>,
    pub mesh: Weak<WorldMesh>,
    pub result: Result<Arc<Report>, String>,
}

impl Report {
    fn faces(&self, action: UvCheck) -> Option<&MeshSelection> {
        match action {
            UvCheck::Overlap => Some(&self.overlap),
            UvCheck::Stretch => Some(&self.stretch),
            UvCheck::Collapsed => Some(&self.collapsed),
            UvCheck::Missing => Some(&self.missing),
            UvCheck::Toggle => None,
        }
    }
}

impl MeshEditState {
    pub(crate) fn checking_uv(&self) -> bool {
        self.surface.inspection.open
            && self.surface_open()
            && !self.nodes_open()
            && !self.paint_open()
    }

    pub(super) fn uv_result(&self) -> Option<&Result<Arc<Report>, String>> {
        let published = self.surface.inspection.published.as_ref()?;
        (published.source.as_ptr() == Arc::as_ptr(self.surface_source()?)
            && published.mesh.as_ptr() == Arc::as_ptr(self.world_mesh.as_ref()?))
        .then_some(&published.result)
    }

    pub(in crate::authoring::mesh_edit) fn uv_checked(&self, action: UvCheck) -> bool {
        self.checking_uv()
            && (action == UvCheck::Toggle
                || self
                    .uv_result()
                    .and_then(|r| r.as_ref().ok())
                    .and_then(|report| report.faces(action))
                    .is_some_and(|faces| faces.same_snapshot(&self.selected)))
    }

    pub(in crate::authoring::mesh_edit) fn check_uv(
        &mut self,
        action: UvCheck,
    ) -> Result<&'static str, String> {
        if action == UvCheck::Toggle {
            self.surface.nodes.open = false;
            self.surface.paint.close();
            self.surface.inspection.open = !self.surface.inspection.open;
            return Ok(if self.surface.inspection.open {
                "UV0 检查覆盖当前网格所有面，点击分类定位到三维选区"
            } else {
                "已返回 UV 编辑，保留选面"
            });
        }
        if !self.checking_uv() {
            return Err("请先打开 UV 检查".into());
        }
        let report = self
            .uv_result()
            .ok_or("正在检查当前网格的 UV")?
            .as_ref()
            .map_err(Clone::clone)?;
        let faces = report.faces(action).ok_or("请选择要定位的 UV 问题")?;
        if faces.is_empty() {
            return Err("当前网格没有这类 UV 问题，保留原选区".into());
        }
        self.selected = faces.clone();
        self.pivot = None;
        Ok(match action {
            UvCheck::Missing => "已选中缺少 UV0 的面，请展开 UV 或为当前图元创建 UV",
            UvCheck::Collapsed => "已选中退化面，请检查三角形和 UV 面积",
            UvCheck::Overlap => "已选中有正面积重叠的面。有意共用贴图的面可以保留",
            _ => "已选中最大与最小方向放大倍率之比达到 2 倍的面",
        })
    }

    pub(crate) fn uv_caption(&self, locale: EditorLocale) -> String {
        let report = match self.uv_result() {
            None => return locale.text("mesh.uv.checking").to_owned(),
            Some(Err(error)) => return error.clone(),
            Some(Ok(report)) => report,
        };
        let peak = match report.peak {
            0. => "—".to_owned(),
            value if value >= 1000. => format!("{value:.1e}×"),
            value => format!("{value:.2}×"),
        };
        locale.format(
            "mesh.uv.report",
            &[
                ("overlap", report.overlap.len().to_string()),
                ("stretch", report.stretch.len().to_string()),
                ("flat", report.collapsed.len().to_string()),
                ("missing", report.missing.len().to_string()),
                ("peak", peak),
            ],
        )
    }

    #[cfg(feature = "validation")]
    pub(crate) fn uv_check_stats(&self) -> Option<([usize; 4], f64)> {
        if !self.checking_uv() {
            return None;
        }
        let report = self.uv_result()?.as_ref().ok()?;
        Some((
            [
                report.overlap.len(),
                report.stretch.len(),
                report.collapsed.len(),
                report.missing.len(),
            ],
            report.peak,
        ))
    }
}
