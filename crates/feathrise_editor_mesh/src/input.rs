//! 解析一次键鼠输入，冻结落点并选择下一步预览。这里只处理手势，不持有宿主的系统参数。
use bevy::prelude::*;
use feathrise_editor_animation_model::gizmo::{MeshEditTool, MoveConstraint, rotation_delta};
use feathrise_editor_core::viewport::ViewportMode;
use feathrise_editor_mesh_model::{
    IMMEDIATE_VERTICES, MAX_SUBDIVISION_CUTS, MeshElementKind, ShapeEdit, SubdivisionCorner,
    brush::SculptTip, gesture::{Gesture, InputOperations, Intent, MoveConfirmation, Step, StepInput}, tools::*,
};

mod picking;
pub(super) use picking::pick_target;

pub(super) const INPUT: InputOperations = InputOperations {
    pick: picking::pick, update_box: picking::update_box, in_box: picking::in_box,
    read, confirm: confirm_input, capture: capture_deferred_input, update_axis, advance, background,
};

fn read(request: Option<MeshEditAction>, keyboard: &ButtonInput<KeyCode>, modified: bool) -> Intent {
    let requested_kind = match request {
        Some(MeshEditAction::Kind(kind)) => Some(kind),
        _ if !modified && keyboard.just_pressed(KeyCode::Digit1) => Some(MeshElementKind::Vertex),
        _ if !modified && keyboard.just_pressed(KeyCode::Digit2) => Some(MeshElementKind::Edge),
        _ if !modified && keyboard.just_pressed(KeyCode::Digit3) => Some(MeshElementKind::Face),
        _ => None,
    };
    let select_all = request == Some(MeshEditAction::SelectAll) || !modified && keyboard.just_pressed(KeyCode::KeyA);
    let tool_change = match request { Some(MeshEditAction::Tool(tool)) => Some(tool), _ => None };
    let requested_transform = [
        (MeshEditAction::Rotate, KeyCode::KeyR, ViewportMode::Rotate),
        (MeshEditAction::Move, KeyCode::KeyG, ViewportMode::Move),
        (MeshEditAction::Scale, KeyCode::KeyS, ViewportMode::Scale),
    ].into_iter().find_map(|(action, key, mode)|
        (request == Some(action) || !modified && keyboard.just_pressed(key)).then_some(mode));
    let control = keyboard.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]);
    let topology_shortcut = [
        (!modified, KeyCode::KeyE, MeshEditAction::Extrude),
        (!modified, KeyCode::Delete, MeshEditAction::Shape(ShapeEdit::Delete)),
        (!modified, KeyCode::KeyM, MeshEditAction::Shape(ShapeEdit::Merge)),
        (!modified, KeyCode::KeyF, MeshEditAction::Shape(ShapeEdit::Fill)),
        (!modified, KeyCode::KeyI, MeshEditAction::Inset),
        (!modified, KeyCode::KeyK, MeshEditAction::Knife),
        (control, KeyCode::KeyB, MeshEditAction::Bevel),
        (control, KeyCode::KeyR, MeshEditAction::LoopCut),
    ].into_iter().find_map(|(enabled, key, action)| (enabled && keyboard.just_pressed(key)).then_some(action));
    Intent { topology_shortcut, requested_kind, select_all, tool_change, requested_transform, resumed_transform: None }
}

fn update_axis(keys: &mut ButtonInput<KeyCode>, constraint: &mut MoveConstraint, enabled: bool) {
    for (key, axis) in [(KeyCode::KeyX, MoveConstraint::X),
        (KeyCode::KeyY, MoveConstraint::Y), (KeyCode::KeyZ, MoveConstraint::Z)] {
        if enabled && keys.just_pressed(key) {
            *constraint = if *constraint == axis { MoveConstraint::View } else { axis };
        }
        keys.clear_just_pressed(key);
    }
}

/// 手柄在左键抬起时确认，键盘发起的变换在下一次左键按下时确认。
fn confirm_input(request: Option<MeshEditAction>, keys: &ButtonInput<KeyCode>, mouse: &ButtonInput<MouseButton>,
    dragging: bool, over_viewport: bool) -> bool {
    request == Some(MeshEditAction::Confirm) || keys.just_pressed(KeyCode::Enter)
        || over_viewport && if dragging { mouse.just_released(MouseButton::Left) }
            else { mouse.just_pressed(MouseButton::Left) }
}

/// 等待来源或选区时，轴约束和首次确认都属于已经启动的变换。
fn capture_deferred_input(keys: &mut ButtonInput<KeyCode>, constraint: &mut MoveConstraint,
    confirmation: &mut Option<MoveConfirmation>, cursor: Option<Vec2>, confirm: bool) {
    update_axis(keys, constraint, confirmation.is_none());
    if confirmation.is_none() && (confirm || keys.just_pressed(KeyCode::Enter)) {
        *confirmation = Some(MoveConfirmation {
            cursor, control: keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]),
        });
    }
    keys.clear_just_pressed(KeyCode::Enter);
}

fn adjust_parameter(movement: &mut Gesture, request: Option<MeshEditAction>) {
    if movement.confirm_pending { return; }
    match request {
        Some(MeshEditAction::AdjustParameter(step)) => {
            let Some((slide, value)) = movement.adjustment() else { return; };
            // 指针可在网格外操作工具栏。按按钮时锁定数值，避免移向「确认」又改变距离。
            let unit = if slide { 100. } else { 10000. };
            let ticks = (value * unit).round() + f32::from(step);
            movement.parameter = Some(if slide { ticks.clamp(-99., 99.) } else { ticks.max(0.) } / unit);
        }
        Some(MeshEditAction::PointerParameter) if movement.parameter.take().is_some() => movement.start_cursor = None,
        _ => return,
    }
    movement.last_input = None;
    movement.valid = false;
}

/// 同一笔连续雕刻只排队最后一个坐标。参数面板变化独立于指针是否位于画布。
fn advance(movement: &mut Gesture, input: StepInput, pending: &mut Option<Vec2>) -> Step {
    let StepInput { request, deferred_confirmation, cursor, pointer_over_viewport, control, busy } = input;
    // 精确参数在按下「应用变换」时冻结。首次派发后等待同一笔回执，鼠标移回画布不会覆盖数值。
    if movement.exact.is_some() {
        if movement.last_input.is_some() { return Step::Idle; }
        movement.last_input = Some((Vec2::ZERO, false, movement.constraint));
        return Step::Preview { cursor: Vec2::ZERO, control: false, accumulate: false };
    }
    let sculpting = matches!(movement.topology, Some(TopologyOperation::Sculpt(_)));
    let fixed_shape = matches!(movement.topology, Some(TopologyOperation::Shape(edit)) if edit != ShapeEdit::MergeByDistance);
    // 无拖动参数的拓扑命令只计算一次。即使指针仍在工具栏上，也可直接预览并用 Enter 确认。
    adjust_parameter(movement, request);
    let mut pointer_input = if fixed_shape || movement.parameter.is_some() {
        Some((Vec2::ZERO, false))
    } else if let Some(confirmation) = deferred_confirmation {
        confirmation.cursor.map(|cursor| (cursor, confirmation.control))
    } else if pointer_over_viewport {
        cursor.map(|cursor| (cursor, control))
    } else { None };
    if sculpting {
        // 一笔内串行采用增量，以队尾最新指针覆盖中间采样。松开时冻结终点，等最后一段完成才提交。
        if !movement.confirm_pending && let Some((point, _)) = pointer_input {
            *pending = Some(point);
        }
        pointer_input = if !busy {
            pending.take().map(|point| (point, false))
        } else { None };
    }
    if let Some(TopologyOperation::Subdivide(options)) = movement.topology && !movement.confirm_pending {
        let mut next = options;
        match request {
            Some(MeshEditAction::SubdivisionCutsDelta(delta)) => {
                next.cuts = options
                    .cuts
                    .saturating_add_signed(delta)
                    .clamp(1, MAX_SUBDIVISION_CUTS);
            }
            Some(MeshEditAction::SubdivisionCorner(corner)) => next.corner = corner,
            Some(MeshEditAction::ToggleSubdivisionNgons) => {
                next.create_ngons = !options.create_ngons;
            }
            _ => {}
        }
        if !next.create_ngons && next.corner == SubdivisionCorner::StraightCut {
            next.corner = SubdivisionCorner::InnerVertex;
        }
        if next != options {
            return Step::Refresh(TopologyOperation::Subdivide(next));
        }
    } else if let Some(TopologyOperation::JoinTriangles(preview)) = movement.topology {
        if !movement.confirm_pending && let Some(MeshEditAction::JoinAngle(degrees)) = request
            && degrees <= 180 && degrees != preview.degrees
        {
            let operation = TopologyOperation::JoinTriangles(QuadPreview { degrees, counts: None });
            return Step::Refresh(operation);
        }
    } else if (!movement.confirm_pending || sculpting) && let Some((cursor, control)) = pointer_input {
        let start = *movement.start_cursor.get_or_insert(cursor);
        if !movement.dragging && movement.topology.is_none() && movement.tool == MeshEditTool::Rotate
            && rotation_delta(*movement.camera, start, start, movement.origin, movement.constraint).is_err()
        {
            // R 可从轴心启动，等待首个能确定旋转方向的指针。
            movement.start_cursor = rotation_delta(*movement.camera, cursor, cursor, movement.origin, movement.constraint)
                .ok().map(|_| cursor);
            movement.last_input = None;
        }
        let input = (cursor, control, movement.constraint);
        if movement.last_input != Some(input) {
            let accumulate = sculpting && !matches!(movement.topology,
                Some(TopologyOperation::Sculpt(SculptBrush { active: Some(SculptTip::Grab), .. })));
            if accumulate && let Some((previous, _, _)) = movement.last_input {
                movement.start_cursor = Some(previous);
            }
            movement.last_input = movement.start_cursor.map(|_| input);
            return Step::Preview { cursor, control, accumulate };
        }
    }
    Step::Idle
}

/// 使用原有的即时网格预算。大网格、镜像、比例衰减及依赖表面投影的操作进入同一任务槽。
fn background(movement: &Gesture, projected: bool, small_source: bool, vertex_count: usize) -> bool {
    let immediate_move = movement.topology.is_none() && movement.tool == MeshEditTool::Move && small_source;
    (projected && !immediate_move)
        || matches!(movement.topology, Some(TopologyOperation::Sculpt(_) | TopologyOperation::Slide | TopologyOperation::Shape(_)))
        || movement.symmetry_x
        || movement.proportional.enabled
        || matches!(movement.topology, Some(TopologyOperation::Extrude { .. })) && movement.selected_elements.len() > 1
        || vertex_count > IMMEDIATE_VERTICES
        || movement.topology.is_some() && vertex_count > IMMEDIATE_VERTICES / 2
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OPERATIONS;

    #[test]
    fn release_freezes_the_axis_cursor_and_snap_until_the_selection_is_ready() {
        let ops = OPERATIONS.input;
        let mut mouse = ButtonInput::default();
        let mut keys = ButtonInput::default();
        keys.press(KeyCode::KeyY);
        keys.press(KeyCode::ControlLeft);
        mouse.press(MouseButton::Left);
        mouse.clear();
        mouse.release(MouseButton::Left);
        let confirm = |drag, over| (ops.confirm)(None, &keys, &mouse, drag, over);
        assert!(!confirm(false, true) && !confirm(true, false));
        let released = confirm(true, true);
        assert!(released);
        let mut axis = MoveConstraint::View;
        let mut frozen = None;
        (ops.capture)(&mut keys, &mut axis, &mut frozen, Some(Vec2::X), released);
        keys.release(KeyCode::ControlLeft);
        keys.press(KeyCode::KeyZ);
        keys.press(KeyCode::Enter);
        (ops.capture)(&mut keys, &mut axis, &mut frozen, Some(Vec2::Y), false);
        assert_eq!(axis, MoveConstraint::Y);
        assert!(frozen.is_some_and(|f| f.cursor == Some(Vec2::X) && f.control));
        assert!(!keys.any_just_pressed([KeyCode::KeyY, KeyCode::KeyZ, KeyCode::Enter]));
    }

    #[test]
    fn topology_shortcuts_do_not_also_start_a_transform() {
        let mut keys = ButtonInput::default();
        keys.press(KeyCode::KeyR);
        let read = OPERATIONS.input.read;
        assert_eq!(read(None, &keys, false).requested_transform, Some(ViewportMode::Rotate));
        keys.press(KeyCode::ControlLeft);
        let intent = read(None, &keys, true);
        assert_eq!(intent.topology_shortcut, Some(MeshEditAction::LoopCut));
        assert!(intent.requested_transform.is_none());
    }
}
