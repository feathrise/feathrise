//! 工作台显示当前笔刷尺寸和颜色。
#[cfg(test)]
pub(super) mod tests;
#[cfg(test)]
use feathrise_editor_mesh_model::surface::Stroke;
#[cfg(test)]
use crate::viewport::placement_move::MoveCamera;
use super::{MeshEditState, PaintAction};

impl MeshEditState {
    pub(super) fn paint_radius(&self) -> Option<f32> {
        let panel = &self.surface.paint;
        self.paint_open().then_some(match panel.mode {
            PaintAction::Brush | PaintAction::Erase => panel.radius,
            _ => 2.,
        })
    }

    pub(crate) fn paint_status(&self) -> String {
        let panel = &self.surface.paint;
        let [r, g, b] = panel.color;
        format!(
            "#{r:02X}{g:02X}{b:02X}  ·  直径 {:.0} px  ·  基础色 UV0\n左键绘制，Esc 取消，贴图随 GLB 保存",
            panel.radius * 2.
        )
    }
}
