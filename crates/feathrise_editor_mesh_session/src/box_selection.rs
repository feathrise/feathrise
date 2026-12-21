//! 框选只改变当前选区。冻结起点和加减选模式，取消、视图变化或画布外释放均保留原选区。
use super::{
    resources::MeshEditState,
    selection_geometry::{SelectionGeometry, SelectionInput},
    types::{BoxSelection, MeshEditAction},
};
use feathrise_editor_animation_model::gizmo::handles::MoveCamera;
use super::SelectElements;
use bevy::prelude::*;
use feathrise_editor_ui::CanvasPointer;
use feathrise_editor_mesh_model::gesture::{BoxInput, BoxStep, InputOperations};
use std::sync::Arc;

impl BoxSelectionTools for MeshEditState {
    fn begin_box(&mut self, camera: MoveCamera) {
        self.box_selection = Some(BoxSelection {
            camera, before: self.selected.clone(), start: None, current: None, add: false, subtract: false,
        });
        self.release_capture = true;
    }

    fn update_box(
        &mut self,
        input: &'static InputOperations,
        camera: MoveCamera,
        pointer: &CanvasPointer,
        keys: &mut ButtonInput<KeyCode>,
        request: Option<MeshEditAction>,
        press: Option<Vec2>,
        cursor: Option<Vec2>,
    ) -> Option<String> {
        let mut selection = self.box_selection.take()?;
        let step = (input.update_box)(&mut selection, BoxInput {
            camera, mouse: &pointer.buttons, primary_active: pointer.primary_active(), keys, request, press, cursor,
        });
        let (start, end) = match step {
            BoxStep::Pending => {
                self.box_selection = Some(selection);
                return None;
            }
            BoxStep::Cancel(message) => {
                self.selected = selection.before;
                self.release_capture = true;
                return Some(message.into());
            }
            BoxStep::Apply { start, end } => (start, end),
        };
        self.release_capture = true;
        let source = Arc::clone(self.world_mesh.as_ref().expect("框选开始前已准备网格"));
        let kind = self.kind;
        // 拾取与支点分别按射线候选和实际边界角预算，阈值只影响调度。
        let local = source.immediate_pick(kind) && source.local_selection(kind, 0..source.count(kind));
        let ready = self.resolve_selection(selection.before.clone(), SelectionInput::Box(camera), local, move |cancel| {
            let hits = (input.in_box)(&source, kind, *camera, start, end, cancel)?;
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

pub trait BoxSelectionTools {
    fn begin_box(&mut self, camera: MoveCamera);
    fn update_box(
        &mut self,
        input: &'static InputOperations,
        camera: MoveCamera,
        pointer: &CanvasPointer,
        keys: &mut ButtonInput<KeyCode>,
        request: Option<MeshEditAction>,
        press: Option<Vec2>,
        cursor: Option<Vec2>,
    ) -> Option<String>;
}
