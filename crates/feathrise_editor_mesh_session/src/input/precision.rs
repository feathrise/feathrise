//! 精确输入只给出变换数值与原点意图。选区、比例编辑、对称、候选和确认沿用手柄路径。
use super::*;
use feathrise_editor_mesh_model::precision::{Action, Mode};

pub(super) fn handle(frame: Interaction, action: Action, mouse: &ButtonInput<MouseButton>) {
    let state = &mut *frame.state;
    state.release_capture = true;
    if !state.precision_available(action) {
        *frame.status = "请选择可编辑的元素和有效的枢轴".into();
        return;
    }
    if matches!(action, Action::Apply | Action::ReadSelection | Action::OriginSelection)
        && !state.ensure_selection(&frame.mesh, &state.selected.clone())
    {
        if let Some(pending) = state.pending_selection.as_mut() {
            pending.action = Some(MeshEditAction::Precision(action));
        }
        *frame.status = "正在计算选区与支点，Esc 取消".into();
        return;
    }
    match action {
        Action::Toggle => {
            state.precision.open = !state.precision.open;
            state.sculpt.active = None;
        }
        Action::Mode(mode) => state.precision.mode = mode,
        Action::Pivot(pivot) => state.precision.pivot = pivot,
        Action::Reset => {
            let value = if state.precision.mode == Mode::Scale { Vec3::ONE } else { Vec3::ZERO };
            let _ = state.precision.set_values(value);
        }
        Action::ReadObject => {
            if let Some(p) = state.object_origin() { state.precision.coordinates = p; }
        }
        Action::OriginCoordinates => *frame.action = DocumentAction::SetOrigin(state.precision.coordinates),
        Action::ReadSelection | Action::OriginSelection => {
            let Some(point) = state.cached_origin(&frame.mesh) else { return; };
            if action == Action::ReadSelection { state.precision.coordinates = point; }
            else { *frame.action = DocumentAction::SetOrigin(point); }
        }
        Action::Apply => {
            let requested_transform = Some(state.precision.transform_mode());
            super::picking::pick(frame, mouse, Intent { requested_transform, ..default() }, None, false);
        }
    }
}
