//! 空闲时的工具派发。数值、UV 与绘制先占用指针，再允许拓扑起手或选取手柄。
use super::*;

pub(super) fn actions(mut frame: Interaction, pointer: &feathrise_editor_ui::CanvasPointer,
    uv_pointer: &Pointer, intent: Intent, topology_shortcut: Option<MeshEditAction>, escape: bool) {
    let Interaction { camera, cursor, pointer_over_viewport, modified, press_cursor, release_was_captured, .. } = frame;
    let (state, status, keyboard) = (&mut *frame.state, &mut *frame.status, &mut *frame.keyboard);
    let mouse = &*pointer.buttons;
    let mut request = frame.request;
    if state.uv_input(uv_pointer, pointer, keyboard, &mut request, modified, status) { return; }
    if escape {
        if state.sculpt.active.take().is_some() {
            keyboard.clear_just_pressed(KeyCode::Escape);
            state.release_capture = true;
            *status = "已退出雕刻，保留当前选区".into();
            return;
        }
        state.selected = MeshSelection::default();
        state.release_capture = true;
        keyboard.clear_just_pressed(KeyCode::Escape);
        *status = "已清除元素选择；Tab 返回对象模式".into();
        return;
    }
    if let Some(MeshEditAction::Precision(action)) = request {
        super::precision::handle(frame, action, mouse);
        return;
    }
    if let Some(MeshEditAction::Object(action)) = request {
        // 物体级命令和表面编辑共用输入保护；文档所有者负责跨网格的第二个身份。
        *frame.action = DocumentAction::Object(action);
        state.release_capture = true;
        return;
    }
    if let Some(action @ (MeshEditAction::Surface(_) | MeshEditAction::Modifier(_))) = request {
        *status = match action {
            MeshEditAction::Modifier(edit) => crate::modifiers::prepare(state, frame.ops.topology, edit).map(|edit| {
                *frame.action = DocumentAction::Surface(edit, SurfaceCommit::Modifier);
                "正在更新修改器，Esc 取消"
            }),
            MeshEditAction::Surface(edit) => crate::surface::action(state, frame.ops.surface, edit, None, frame.action),
            _ => unreachable!(),
        }.map(String::from).unwrap_or_else(|reason| reason);
        state.release_capture = true;
        return;
    }
    if let Some(action @ (MeshEditAction::Inspect | MeshEditAction::SelectIssue(_) | MeshEditAction::SelectLoop { .. })) = request {
        state.release_capture = true;
        state.sculpt.active = None;
        *status = match action {
            MeshEditAction::Inspect => state.inspect(frame.ops, frame.mesh).into(),
            MeshEditAction::SelectIssue(issue) => state.locate_issue(issue).unwrap_or_else(|e| e),
            MeshEditAction::SelectLoop { ring } => state.select_loop(frame.ops.brush, frame.mesh, ring).into(),
            _ => unreachable!(),
        };
        return;
    }
    if let Some(MeshEditAction::Sculpt(action)) = request {
        state.surface.paint.close();
        state.surface.nodes.open = false;
        state.surface.open = false;
        state.hover = None;
        state.handle_hover = None;
        state.release_capture = true;
        *status = state.sculpt.adjust(action);
        return;
    }
    if matches!(request, Some(MeshEditAction::Tool(_) | MeshEditAction::Kind(_) | MeshEditAction::Shape(_)
        | MeshEditAction::BoxSelect | MeshEditAction::Subdivide | MeshEditAction::JoinTriangles | MeshEditAction::Extrude
        | MeshEditAction::Inset | MeshEditAction::Bevel | MeshEditAction::Knife | MeshEditAction::LoopCut | MeshEditAction::Slide))
        || !modified && keyboard.any_just_pressed([KeyCode::KeyB, KeyCode::Digit1, KeyCode::Digit2, KeyCode::Digit3]) {
        state.sculpt.active = None;
    }
    if state.paint_open() && (state.surface.paint.drawing()
        || pointer_over_viewport && press_cursor.is_some() && !release_was_captured)
    {
        match crate::paint::pointer(state, frame.ops.surface, mouse, press_cursor,
            cursor.filter(|_| pointer_over_viewport), camera, frame.action) {
            Ok(Some(message)) => *status = message.into(),
            Err(error) => *status = error,
            _ => {}
        }
        return;
    }
    if request == Some(MeshEditAction::BoxSelect)
        || (!modified && keyboard.just_pressed(KeyCode::KeyB))
    {
        state.begin_box(camera);
        *status = state.update_box(frame.ops.input, camera, pointer, keyboard, request,
            press_cursor, cursor.filter(|_| pointer_over_viewport))
            .unwrap_or_else(|| "框选：左键拖动，Shift添加，Ctrl减选，Esc取消".into());
        return;
    }
    if let Some(action) = request.filter(|action| matches!(action, MeshEditAction::ToggleProportional
        | MeshEditAction::ProportionalRadius(_) | MeshEditAction::ToggleLinearFalloff))
        .or_else(|| (!modified && keyboard.just_pressed(KeyCode::KeyO)).then_some(MeshEditAction::ToggleProportional))
    {
        keyboard.clear_just_pressed(KeyCode::KeyO);
        state.release_capture = true;
        *status = state.proportional.adjust(action);
        return;
    }
    if request == Some(MeshEditAction::ToggleSymmetry) {
        state.symmetry_x = !state.symmetry_x;
        state.release_capture = true;
        *status = if state.symmetry_x { "已开启局部 X 对称，变换、挤出和雕刻同步对侧".into() }
            else { "已关闭局部 X 对称".into() };
        return;
    }
    if let Some(MeshEditAction::SnapTarget(kind)) = request {
        state.snap_target = (state.snap_target != Some(kind)).then_some(kind);
        state.release_capture = true;
        *status = match state.snap_target {
            Some(MeshElementKind::Vertex) => "移动时优先吸附顶点",
            Some(MeshElementKind::Edge) => "移动时优先吸附边",
            Some(MeshElementKind::Face) => "移动时优先吸附面",
            None => "已关闭几何吸附",
        }.into();
        return;
    }
    frame.request = request;
    let control = keyboard.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]);
    // 按下和松开可能落在同一帧。首帧确定工具和目标，下一帧复用正常的预览与确认流程。
    let quick_release = (press_cursor.is_some() && pointer_over_viewport && mouse.just_released(MouseButton::Left))
        .then_some(MoveConfirmation { cursor, control });
    let stroke = if state.sculpt.active.is_some() && request.is_none() && !keyboard.just_pressed(KeyCode::KeyA) {
        if !pointer_over_viewport || press_cursor.is_none()
            || release_was_captured || mouse.any_pressed([MouseButton::Right, MouseButton::Middle]) { return; }
        state.sculpt_pending = None;
        Some(state.sculpt.freeze(control, keyboard.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight])))
    } else { None };
    let topology = match request {
        _ if let Some(tip) = stroke.and_then(|brush| brush.active) => Some(MeshEditAction::Sculpt(SculptAction::Tip(tip))),
        Some(MeshEditAction::Shape(_) | MeshEditAction::Slide | MeshEditAction::Extrude | MeshEditAction::Inset
            | MeshEditAction::Bevel | MeshEditAction::LoopCut | MeshEditAction::Knife | MeshEditAction::Subdivide
            | MeshEditAction::JoinTriangles) => request,
        _ => topology_shortcut,
    };
    if let Some(action) = topology {
        start_topology(frame, action, stroke, quick_release);
    } else {
        super::picking::pick(frame, mouse, intent, quick_release, control);
    }
}

fn start_topology(mut frame: Interaction, action: MeshEditAction, stroke: Option<SculptBrush>, quick_release: Option<MoveConfirmation>) {
    let Interaction { state, status, keyboard, mesh, camera, cursor, pointer_over_viewport, press_cursor,
        ref mut world, snapping, ops, .. } = frame;
    if state.evaluated() {
        *status = "要修改网格，请先编辑基础或应用修改器".into();
        return;
    }
    for key in [
        KeyCode::KeyE,
        KeyCode::Delete,
        KeyCode::KeyM,
        KeyCode::KeyF,
        KeyCode::KeyI,
        KeyCode::KeyK,
        KeyCode::KeyB,
        KeyCode::KeyR,
    ] {
        keyboard.clear_just_pressed(key);
    }
    if matches!(action, MeshEditAction::Inset | MeshEditAction::Bevel | MeshEditAction::Knife | MeshEditAction::LoopCut) {
        let selected = state.selected.clone();
        if !state.ensure_selection(&mesh, &selected) {
            state.pending_selection.as_mut().expect("已派发选区计算").action = Some(action);
            *status = "正在计算选区与支点，Esc 取消".into();
            return;
        }
    }
    // 空气墙只在确认时回到边界文档，工具和各入口共用冻结的源角及世界矩阵。
    let before = state.target.as_ref().expect("活动网格来源").draft();
    let operation = match action {
        MeshEditAction::Sculpt(_) => TopologyOperation::Sculpt(stroke.expect("已冻结画笔")),
        MeshEditAction::Extrude
            if state.kind == MeshElementKind::Face && state.selected_count() > 0 =>
        {
            // 首面只确定手势在屏幕上的正方向。各相连区域的实际法线由后台任务按面积计算。
            let face = state.selected.iter().next().expect("选区非空");
            let source = &before.source;
            match (ops.topology.extrusion_normal)(&source.primitives, &mesh, source.world, face,
                source.morph_offsets.as_deref().map(Vec::as_slice)) {
                Ok(normal) => TopologyOperation::Extrude { normal },
                Err(error) => {
                    *status = error;
                    return;
                }
            }
        }
        MeshEditAction::Extrude => {
            *status = "请在面模式选择要挤出的区域".into();
            return;
        }
        MeshEditAction::Inset => TopologyOperation::Inset,
        MeshEditAction::Shape(edit) => {
            if let Some(reason) = edit.unavailable(state.kind, state.selected_count()) {
                *status = reason.into();
                return;
            }
            TopologyOperation::Shape(edit)
        }
        MeshEditAction::Bevel => TopologyOperation::Bevel,
        MeshEditAction::LoopCut => TopologyOperation::LoopCut,
        MeshEditAction::Slide if state.kind == MeshElementKind::Edge && !state.selected.is_empty() => TopologyOperation::Slide,
        MeshEditAction::Slide => { *status = "请先选择要滑移的边环".into(); return; }
        MeshEditAction::Knife => TopologyOperation::Knife,
        MeshEditAction::Subdivide => TopologyOperation::Subdivide(SubdivisionOptions::default()),
        MeshEditAction::JoinTriangles if state.kind == MeshElementKind::Face && state.selected_count() >= 2 =>
            TopologyOperation::JoinTriangles(QuadPreview::default()),
        MeshEditAction::JoinTriangles => {
            *status = "请在面模式选择至少两个相邻三角面".into();
            return;
        }
        _ => unreachable!(),
    };
    let (mask, pivot) = if matches!(operation, TopologyOperation::Inset | TopologyOperation::Bevel
        | TopologyOperation::LoopCut | TopologyOperation::Knife) {
        let geometry = state.pivot.as_ref().expect("拓扑手势已取得选区");
        (geometry.vertices.clone(), geometry.origin)
    } else {
        (MeshSelection::default(), None) // 挤出只用首面定义手势，区域划分和对称配对留在后台。
    };
    let origin = if matches!(operation, TopologyOperation::Extrude { .. } | TopologyOperation::Shape(ShapeEdit::MergeByDistance)) {
        state.selected.iter().next().map(|index| mesh.center(state.kind, index))
    } else { pivot }.unwrap_or_else(|| before.source.world.transform_point3(Vec3::ZERO));
    let mut movement = ElementMove {
        preview: before.clone(),
        before,
        gesture: Gesture {
            selected_vertices: mask,
            selected_elements: state.selected.clone(),
            snap_target: None,
            exact: None,
            symmetry_x: state.symmetry_x,
            proportional: state.proportional,
            origin,
            start_cursor: if stroke.is_some() { press_cursor } else { cursor.filter(|_| pointer_over_viewport) },
            camera,
            constraint: MoveConstraint::View,
            handle: None,
            tool: MeshEditTool::Select,
            topology: Some(operation),
            parameter: None,
            dragging: stroke.is_some(),
            valid: false,
            snapping,
            last_input: None,
            confirm_pending: false,
            confirmation: stroke.and(quick_release),
        },
        visual_mesh: None,
        visual_origin: None,
        result_selection: None,
        surface_ticket: 0,
        waiting_source: None,
    };
    if matches!(operation, TopologyOperation::Subdivide(_) | TopologyOperation::JoinTriangles(_)) {
        *status = super::motion::refresh_topology(ops.topology, &mut movement, operation, &mesh, state, world);
        if !movement.gesture.valid && state.jobs.waiting().is_none() {
            state.release_capture = true;
            return;
        }
    } else if stroke.is_some() {
        *status = "雕刻中，松开确认整笔，Esc 取消".into();
    } else if matches!(operation, TopologyOperation::Slide) {
        *status = "左右移动调整滑移比例，Ctrl 按 10% 吸附，Enter 确认，Esc 取消".into();
    } else if let TopologyOperation::Shape(edit) = operation {
        *status = if edit == ShapeEdit::MergeByDistance {
            "移入视口并左右移动调节合并距离，Enter 确认，Esc 取消".into()
        } else { format!("{}预览，Enter 确认，Esc 取消", edit.label()) };
    } else {
        *status = format!(
            "{}预览：移动鼠标调整，左键/Enter确认，Esc取消",
            operation.label()
        );
    }
    state.movement = Some(movement);
    state.release_capture = true;
}
