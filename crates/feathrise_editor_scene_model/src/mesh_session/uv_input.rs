//! 小窗和独立视口共用归一化指针坐标。手势只修改视图，移动释放才走一次表面事务。
use super::{MeshEditState, MeshUvPreview, UvMode,
    native_source::NativeSource, selection::MeshSelection};
use bevy::{ecs::system::SystemParam, input::mouse::AccumulatedMouseScroll, prelude::*,
    window::PrimaryWindow};
use bevy::picking::pointer::PointerButton;
use feathrise_editor_ui::UiInteraction;
use std::sync::Weak;

#[derive(Default)]
pub struct Canvas {
    pub expanded: bool,
    pub drag: Option<Drag>,
}

pub struct Drag {
    pub entity: Entity,
    pub source: Weak<NativeSource>,
    pub selection: MeshSelection,
    pub start: Vec2,
    pub last: Vec2,
    pub pan: bool,
    pub extend: bool,
}

#[derive(SystemParam)]
pub struct Pointer<'w, 's> {
    pub window: Query<'w, 's, &'static Window, With<PrimaryWindow>>,
    pub images: Query<'w, 's, (Entity, &'static UiGlobalTransform, &'static ComputedNode, &'static InheritedVisibility,
        Option<&'static crate::viewport::ViewportHost>, &'static UiInteraction), With<MeshUvPreview>>,
    pub wheel: Option<Res<'w, AccumulatedMouseScroll>>,
}

impl MeshEditState {
    pub fn uv_dragging(&self) -> bool { self.surface.canvas.drag.is_some() }

    /// 框选和中键平移仅改变画布，拖动已选面才可能在松手时写回 UV。
    pub fn uv_writing(&self) -> bool {
        self.surface.view.mode == UvMode::Move && !self.selected.is_empty()
            && self.surface.canvas.drag.as_ref().is_some_and(|drag| !drag.pan)
    }

    /// 同帧按下并释放也可能写入贴图。这时保存必须等本次表面操作确认。
    pub fn releasing_surface_edit(&self, pointer: &Pointer, input: &feathrise_editor_ui::CanvasPointer, pressed_here: bool) -> bool {
        input.buttons.just_released(MouseButton::Left)
            && (self.releasing_uv_move(pointer, input) || self.paint_open()
                && !self.surface.paint.selected(super::PaintAction::Sample)
                && (self.surface.paint.drawing() || pressed_here))
    }

    fn releasing_uv_move(&self, pointer: &Pointer, input: &feathrise_editor_ui::CanvasPointer) -> bool {
        if self.surface.view.mode != UvMode::Move || self.selected.is_empty() || !self.surface_open()
            || self.paint_open() || self.nodes_open() { return false; }
        if self.uv_dragging() { return self.uv_writing(); }
        // 按下和松开在同一帧时还没有拖动状态。只有原始按下命中本画布才提前保护确认。
        let owner = if self.uv_expanded() { self.viewport_host() } else { None };
        input.buttons.just_pressed(MouseButton::Left) && input.primary_active()
            && pointer.images.iter().any(|(entity, _, _, visible, host, _)|
                visible.get() && host.copied() == owner
                    && input.start_on(Some(entity), PointerButton::Primary, None).is_some())
    }

    pub fn cancel_uv_drag(&mut self) {
        self.surface.canvas.drag = None;
        self.surface.view.marquee = None;
        self.surface.view.offset = Vec2::ZERO;
    }

}
