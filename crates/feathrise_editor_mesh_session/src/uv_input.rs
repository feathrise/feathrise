//! 三维与展开 UV 画布共用一套指针门控和选择发布。
use super::{MeshEditAction, MeshEditState, MeshElementKind, MeshSurfaceAction, UvAction, UvMode, SelectElements};
use feathrise_editor_scene_model::mesh_session::uv_input::{Pointer, Drag};
use bevy::{input::mouse::MouseScrollUnit, prelude::*, picking::pointer::PointerButton};
use std::sync::Arc;
use feathrise_editor_ui::UiInteraction;

impl UvTools for MeshEditState {
    /// 只在文档、焦点、鼠标门和网格身份均由 handle_input 验证后运行。
    fn uv_input(&mut self, pointer: &Pointer, input: &feathrise_editor_ui::CanvasPointer,
        keyboard: &mut ButtonInput<KeyCode>, request: &mut Option<MeshEditAction>, modified: bool,
        status: &mut String) -> bool {
        let mouse = &input.buttons;
        if !self.surface_open() || self.paint_open() || self.nodes_open() { return false; }
        let expanded = self.uv_expanded();
        if expanded && keyboard.just_pressed(KeyCode::Escape) {
            keyboard.clear_just_pressed(KeyCode::Escape);
            self.surface.canvas.expanded = false;
            *status = "已返回三维视口，保留 UV 选区".into();
            return true;
        }
        if expanded && (*request == Some(MeshEditAction::SelectAll) || !modified && keyboard.just_pressed(KeyCode::KeyA)) {
            keyboard.clear_just_pressed(KeyCode::KeyA);
            self.surface.view.cancel_pick();
            self.cancel_uv_drag();
            let kind = if self.surface.view.mode == UvMode::Edge { MeshElementKind::Edge } else { MeshElementKind::Face };
            if let Some(mesh) = self.surface_mesh().cloned() {
                self.change_selection(&mesh, kind, true);
                if self.pending_selection.is_some() { *status = "正在计算 UV 选区，Esc 取消".into(); }
            }
            return true;
        }
        let move_key = expanded && !modified && keyboard.just_pressed(KeyCode::KeyG);
        if move_key { keyboard.clear_just_pressed(KeyCode::KeyG); }
        let move_action = MeshSurfaceAction::Uv(UvAction::Mode(UvMode::Move));
        // 快捷键和按钮都等最后一笔选区确认。若 G 与松手同帧，先保留这次松手。
        let move_on_release = move_key && mouse.just_released(MouseButton::Left) && self.uv_dragging();
        if move_key && !move_on_release { *request = Some(MeshEditAction::Surface(move_action)); }
        if let Some(action) = *request {
            self.cancel_uv_drag();
            if self.surface.view.picking() && let MeshEditAction::Surface(edit) = action
                && matches!(edit, MeshSurfaceAction::Uv(UvAction::Mode(UvMode::Move) | UvAction::Mark(_)
                    | UvAction::UnwrapSeams | UvAction::Pack) | MeshSurfaceAction::Unwrap
                    | MeshSurfaceAction::Translate(..) | MeshSurfaceAction::Rotate(_) | MeshSurfaceAction::Scale(_)
                    | MeshSurfaceAction::NewMaterial | MeshSurfaceAction::Assign | MeshSurfaceAction::Texture) {
                self.surface.view.after_pick = Some(edit);
                return true;
            }
            return expanded && !matches!(action, MeshEditAction::Surface(_));
        }
        let owner = if expanded { self.viewport_host() } else { None };
        // 控件和画布共享一次 UI 拾取。仅在画布获得按下时开始手势，移出画布后由原实例完成释放。
        let Some(point) = pointer.window.single().ok().and_then(Window::physical_cursor_position)
            else { self.cancel_uv_drag(); return expanded; };
        let Some((entity, transform, node, _, _, interaction)) = pointer.images.iter().find(|(entity, _, node, visible, host, interaction)|
            host.copied() == owner && visible.get() && node.size().min_element() > 0.
                && self.surface.canvas.drag.as_ref().map_or_else(
                    || **interaction != UiInteraction::None || mouse.any_just_pressed([MouseButton::Left, MouseButton::Middle]),
                    |d| d.entity == *entity))
            else { self.cancel_uv_drag(); return expanded; };
        let Some(position) = node.normalize_point(*transform, point).map(|p| p + Vec2::splat(0.5))
            else { self.cancel_uv_drag(); return true; };
        let pan = self.surface.canvas.drag.as_ref().map_or(mouse.just_pressed(MouseButton::Middle), |d| d.pan);
        let (button, other, kind) = if pan { (MouseButton::Middle, MouseButton::Left, PointerButton::Middle) }
            else { (MouseButton::Left, MouseButton::Middle, PointerButton::Primary) };
        let hovered = *interaction != UiInteraction::None;
        let center = Vec2::splat(0.5);
        let start = if self.surface.canvas.drag.is_none() && mouse.just_pressed(button) {
            // 原始按下点决定由三维视口还是 UV 画布接管。松手时交互态可能已经变回悬停。
            let fallback = (hovered && (pan || *interaction == UiInteraction::Pressed)).then_some(position - center);
            input.start_on(Some(entity), kind, fallback).map(|p| p + center)
        } else { None };
        if self.surface.canvas.drag.is_none() && !hovered && start.is_none() { return expanded; }
        if !self.surface.view.ready() || self.surface.view.picking() && self.surface.view.mode == UvMode::Move {
            return true;
        }
        let source = Arc::downgrade(self.surface_source().expect("surface_open"));
        let canvas = &mut self.surface.canvas;
        let view = &mut self.surface.view;
        if canvas.drag.is_none() {
            // 右侧小窗上滚轮仍归滚动栏，避免和面板同时缩放。
            if expanded && let Some(wheel) = &pointer.wheel && wheel.delta.y != 0. {
                let lines = match wheel.unit { MouseScrollUnit::Line => wheel.delta.y, MouseScrollUnit::Pixel => wheel.delta.y / 48. };
                view.zoom(position, 1.15_f32.powf(lines));
            }
            let Some(start) = start else { return true; };
            view.begin_drag();
            canvas.drag = Some(Drag { entity, source: source.clone(), selection: self.selected.clone(), start,
                last: start, pan, extend: keyboard.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]) });
        }
        let drag = canvas.drag.as_mut().unwrap();
        if !source.ptr_eq(&drag.source) || !drag.selection.same_snapshot(&self.selected)
            || mouse.any_pressed([MouseButton::Right, other]) || mouse.just_pressed(other) {
            self.cancel_uv_drag();
            return true;
        }
        let released = mouse.just_released(button);
        let position = if released {
            let Some(end) = input.release_on(Some(entity), kind, Some(position - center))
                else { self.cancel_uv_drag(); return true; };
            end + center
        } else if mouse.pressed(button) { position } else { self.cancel_uv_drag(); return true; };
        let delta = position - drag.start;
        let moved = (delta * node.size() * node.inverse_scale_factor()).length() >= 3.;
        let translate = view.mode == UvMode::Move && !self.selected.is_empty();
        if drag.pan {
            view.pan(position - drag.last);
            drag.last = position;
        } else if translate {
            view.offset = if moved { view.uv_delta(delta) } else { Vec2::ZERO };
        } else {
            view.marquee = moved.then(|| Rect::from_corners(drag.start, position));
        }
        if !released { return true; }
        self.release_capture = true;
        let drag = canvas.drag.take().unwrap();
        view.marquee = None;
        if drag.pan { return true; }
        if translate && moved && view.offset != Vec2::ZERO {
            *request = Some(MeshEditAction::Surface(MeshSurfaceAction::Uv(UvAction::CommitMove)));
            return false;
        }
        view.pick(drag.start, if moved { position } else { drag.start }, drag.extend);
        if move_on_release { view.after_pick = Some(move_action); }
        true
    }
}

pub(crate) trait UvTools {
    fn uv_input(&mut self, pointer: &Pointer, input: &feathrise_editor_ui::CanvasPointer,
        keyboard: &mut ButtonInput<KeyCode>, request: &mut Option<MeshEditAction>, modified: bool,
        status: &mut String) -> bool;
}
