//! 框选只改变当前选区。冻结起点和加减选模式，取消、视图变化或画布外释放均保留原选区。
use super::{
    resources::MeshEditState,
    selection_geometry::{SelectionGeometry, SelectionInput},
    types::{BoxSelection, MeshEditAction},
};
use crate::viewport::placement_move::MoveCamera;
use bevy::prelude::*;
use feathrise_editor_ui::CanvasPointer;
use std::sync::Arc;

impl MeshEditState {
    pub(super) fn begin_box(&mut self, camera: MoveCamera) {
        self.box_selection = Some(BoxSelection {
            camera, before: self.selected.clone(), start: None, current: None, add: false, subtract: false,
        });
        self.release_capture = true;
    }

    pub(super) fn update_box(
        &mut self,
        camera: MoveCamera,
        pointer: &CanvasPointer,
        keys: &mut ButtonInput<KeyCode>,
        request: Option<MeshEditAction>,
        press: Option<Vec2>,
        cursor: Option<Vec2>,
    ) -> Option<String> {
        let mut selection = self.box_selection.take()?;
        let mouse = &pointer.buttons;
        let confirm = request == Some(MeshEditAction::Confirm) || keys.just_pressed(KeyCode::Enter);
        let cancel = request == Some(MeshEditAction::Cancel) || keys.just_pressed(KeyCode::Escape)
            || mouse.any_just_pressed([MouseButton::Middle, MouseButton::Right])
            || selection.start.is_some() && !confirm && !pointer.primary_active()
            || selection.camera != camera;
        keys.clear_just_pressed(KeyCode::KeyB);
        keys.clear_just_pressed(KeyCode::Enter);
        if cancel {
            keys.clear_just_pressed(KeyCode::Escape);
            self.selected = selection.before;
            self.release_capture = true;
            return Some("已取消框选，保留原选择".into());
        }
        if selection.start.is_none() && let Some(start) = press {
            selection.start = Some(start);
            selection.add = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
            selection.subtract = keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]);
        }
        if let Some(at) = cursor { selection.current = Some(at); }
        if !confirm && !(selection.start.is_some() && mouse.just_released(MouseButton::Left)) {
            self.box_selection = Some(selection);
            return None;
        }

        // 显式确认可用移出画布前的矩形，鼠标松手则必须命中画布。
        self.release_capture = true;
        let end = if confirm { selection.current } else { cursor };
        let Some((start, end)) = selection.start.zip(end) else {
            self.selected = selection.before;
            return Some(if confirm { "框选已结束，保留原选择" } else { "框选在视口外释放，保留原选择" }.into());
        };
        let source = Arc::clone(self.world_mesh.as_ref().expect("框选开始前已准备网格"));
        let kind = self.kind;
        // 拾取与支点分别按射线候选和实际边界角预算，阈值只影响调度。
        let local = source.immediate_pick(kind) && source.local_selection(kind, 0..source.count(kind));
        let ready = self.resolve_selection(selection.before.clone(), SelectionInput::Box(camera), local, move |cancel| {
            let hits = source.in_box(kind, *camera, start, end, cancel)?;
            let selected = if selection.subtract || selection.add {
                let mut result = selection.before;
                result.combine(&hits, selection.subtract, cancel)?;
                result
            } else { hits };
            SelectionGeometry::build(&source, kind, selected, false, cancel)
        });
        Some(if ready { format!("框选完成，已选 {} {}", self.selected_count(), self.kind.label()) }
            else { "正在计算框选，Esc 取消".into() })
    }
}
