//! 画笔仅记录本次笔触，松手后由来源文档接管实际写回。
use super::{MeshEditState, PaintAction, native_source::NativeSource};
use bevy::prelude::*;
use feathrise_editor_animation_model::gizmo::handles::MoveCamera;
use feathrise_editor_mesh_model::surface::SWATCHES;
use std::sync::Arc;

pub struct Gesture {
    pub source: Arc<NativeSource>,
    pub camera: MoveCamera,
    pub points: Vec<Vec2>,
}

pub struct PaintPanel {
    pub open: bool,
    pub mode: PaintAction,
    pub radius: f32,
    pub mirror: bool,
    pub color: [u8; 3],
    pub stroke: Option<Gesture>,
}

impl Default for PaintPanel {
    fn default() -> Self {
        Self {
            open: false,
            mode: PaintAction::Brush,
            radius: 10.,
            mirror: false,
            color: SWATCHES[0],
            stroke: None,
        }
    }
}

impl PaintPanel {
    pub fn drawing(&self) -> bool {
        self.stroke.is_some()
    }

    pub fn writing(&self) -> bool {
        self.drawing() && self.mode != PaintAction::Sample
    }
    pub fn cancel(&mut self) {
        self.stroke = None;
    }

    /// 只读最近一个指针段，拖动反馈开销不随整条笔迹长度增长。
    pub fn tip(&self) -> Option<(Color, Option<Vec2>)> {
        if !self.open || !matches!(self.mode, PaintAction::Brush | PaintAction::Fill) {
            return None;
        }
        let [r, g, b] = self.color;
        let previous = self
            .stroke
            .as_ref()
            .and_then(|s| s.points.iter().rev().nth(1).copied());
        Some((Color::srgb_u8(r, g, b), previous))
    }

    pub fn close(&mut self) {
        self.open = false;
        self.stroke = None;
    }

    pub fn selected(&self, action: PaintAction) -> bool {
        match action {
            PaintAction::Toggle => self.open,
            PaintAction::Mirror => self.mirror,
            _ => self.mode == action,
        }
    }
}

impl MeshEditState {
    pub fn paint_open(&self) -> bool {
        self.surface.paint.open && self.surface_open()
    }

}
