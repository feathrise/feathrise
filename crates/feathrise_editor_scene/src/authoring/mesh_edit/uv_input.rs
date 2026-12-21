//! UV 画布文字与当前文档的验收入口。
use super::{MeshEditState, UvMode};
use feathrise_editor_ui::localization::EditorLocale;
pub(super) use feathrise_editor_scene_model::mesh_session::uv_input::Pointer;

impl MeshEditState {
    #[cfg(feature = "validation")]
    pub(crate) fn validation_uv(&self) -> Option<(UvMode, usize, usize, usize)> {
        let view = &self.surface.view;
        (view.ready() && !view.picking()).then_some((view.mode, view.island_count(), view.edges.len(),
            self.surface_mesh()?.seam_corners().len()))
    }

    pub(crate) fn uv_summary(&self, locale: EditorLocale) -> String {
        let view = &self.surface.view;
        if let Some(error) = view.error() { return error.to_owned(); }
        if !view.ready() || view.picking() { return locale.editor_label("正在更新 UV 视图…").into(); }
        let islands = ("islands", view.island_count().to_string());
        if view.mode == UvMode::Edge {
            locale.format("mesh.uv.edges", &[islands, ("edges", view.edges.len().to_string())])
        } else {
            locale.format("mesh.uv.summary", &[islands, ("faces", self.selected_count().to_string())])
        }
    }

    pub(crate) fn uv_hint(&self, locale: EditorLocale) -> String {
        let text = match self.surface.view.mode {
            UvMode::Edge => "单击或框选边，Shift 多选。标缝后按缝展开选面。",
            UvMode::Move => "拖动选面 UV，松开确认，Esc 取消。",
            _ => "单击或框选，Shift 多选。接缝操作应用到选面边界。",
        };
        format!("{} {}", locale.editor_label(text), locale.editor_label("中键平移，滚轮缩放。"))
    }

}
