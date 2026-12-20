//! 画布点选、手柄命中与变换起手。等待来源时冻结点击，完成核验后沿用同一次选择。
use super::*;
use super::active::{Interaction, Intent};

impl Interaction<'_, '_, '_> {
    pub(super) fn pick(self, mouse: &ButtonInput<MouseButton>, intent: Intent, quick_release: Option<MoveConfirmation>, control: bool) {
        let Self { state, editor, keyboard, mesh, camera, cursor, pointer_over_viewport, press_cursor, release_was_captured,
            snapping, request, starting_while_waiting, pointer_while_waiting,
            #[cfg(feature = "validation")] validation_move_key,
            #[cfg(feature = "validation")] validation_pick_press, .. } = self;
        let Intent { requested_kind, tool_change, select_all, requested_transform, resumed_transform, .. } = intent;
        let viewport_cursor = cursor.filter(|_| pointer_over_viewport);
        if intent.changes(state.kind) { state.apply_intent(intent, &mesh); }
        if tool_change.is_some() {
            state.release_capture = true; // 工具按钮的释放不能拾取背后的网格元素。
            return;
        }
        if let Some(kind) = requested_kind {
            let shortcuts = if state.supports_tool(ViewportMode::Scale) {
                "G 移动 · R 旋转 · S 缩放"
            } else {
                "G 移动"
            };
            editor.status = format!("编辑模式 · {}选择 · Shift 多选 · {shortcuts}", kind.label());
        }
        for key in [KeyCode::Digit1, KeyCode::Digit2, KeyCode::Digit3] {
            keyboard.clear_just_pressed(key);
        }
        if select_all { keyboard.clear_just_pressed(KeyCode::KeyA); }
        let remember_transform = |state: &mut MeshEditState, mode: Option<ViewportMode>, keys: &mut ButtonInput<KeyCode>| {
            if let Some(mode) = mode {
                let mut start = SelectionTransform::new(mode, camera, viewport_cursor);
                (self.ops.input.capture)(keys, &mut start.constraint, &mut start.confirmation, viewport_cursor, false);
                state.pending_selection.as_mut().expect("已派发选区计算").transform = Some(start);
            }
        };
        if state.jobs.waiting() == Some(JobKind::SelectionGeometry) {
            remember_transform(state, requested_transform, keyboard);
            editor.status = "正在计算选区与支点，Esc 取消".into();
            return;
        }
        let shift = keyboard.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
        let hit_cursor = if resumed_transform.is_some() { None }
            else if mouse.just_pressed(MouseButton::Left) { press_cursor } else { cursor };
        if pointer_over_viewport
            && !shift
            && state.tool.transforms_placement()
            && !mouse.any_pressed([MouseButton::Right, MouseButton::Middle])
            && let Some(origin) = state.selection_origin(&mesh)
        {
            state.handle_hover = hit_cursor.and_then(|cursor| {
                pick_placement_handle(state.transform_handles(), camera, origin, Mat3::IDENTITY,
                    cursor, false, false, true)
            });
        }
        let drag_handle = state.handle_hover
            .filter(|_| mouse.just_pressed(MouseButton::Left) && !release_was_captured);
        if pointer_while_waiting && drag_handle.is_some() {
            state.waiting_pick = None; // 手柄使用已有变换等待事务，不能同时保留普通选择。
        }
        if drag_handle.is_none()
            && pointer_over_viewport && let Some(hit_cursor) = hit_cursor
            && !mouse.any_pressed([MouseButton::Right, MouseButton::Middle])
        {
            let click = mouse.just_pressed(MouseButton::Left) && !release_was_captured;
            let hit = state.jobs.hover(self.ops.input.pick, &mesh, state.kind, camera, hit_cursor, click);
            state.hover = hit.flatten();
            if click {
                let Some(hover) = hit else {
                    state.select_at(self.ops.input.pick, &mesh, camera, hit_cursor, shift);
                    remember_transform(state, requested_transform, keyboard);
                    editor.status = "正在拾取网格元素，Esc 取消".into();
                    return;
                };
                if pointer_while_waiting {
                    // 连续 Shift 点选累积到同一份拟选区，第一笔按下时的选区仍用于检查是否换代。
                    let mut proposed = state.waiting_pick.take().map_or_else(|| state.selected.clone(), |pick| pick.proposed);
                    proposed.pick(hover, shift);
                    state.defer_pick(&mesh, camera, proposed);
                    if requested_transform.is_none() {
                        editor.status = "正在等待网格资源校验，再应用元素选择".into();
                        return;
                    }
                } else {
                    #[cfg(feature = "validation")]
                    if validation_pick_press { state.validation_pick_press_handled = state.validation_pick_press_serial; }
                    state.pivot = None; // 点选前释放旧快照，Shift 增减不必复制上一份整组选区。
                    state.selected.pick(hover, shift);
                }
            }
        }
        #[cfg(feature = "validation")]
        if validation_pick_press {
            let detail = format!("；拾取 {:?}，变换手柄 {:?}，处理后选区 {}", state.hover, drag_handle, state.selected_count());
            state.validation_pick_press_context.push_str(&detail);
        }
        if state.evaluated() {
            if drag_handle.is_some() || requested_transform.is_some() { editor.status = "要修改网格，请先编辑基础或应用修改器".into(); }
            return;
        }
        let requested_tool = drag_handle.map(|handle| handle.mode()).or(requested_transform)
            .filter(|mode| state.supports_tool(*mode));
        keyboard.clear_just_pressed(KeyCode::KeyG);
        keyboard.clear_just_pressed(KeyCode::KeyR);
        keyboard.clear_just_pressed(KeyCode::KeyS);
        // 点击和 G/R/S 同帧时必须绑定本次命中。手柄显示、拾取和实际变换共享同一份去重顶点及其支点。
        let selected = state.waiting_pick.as_ref().map_or(&state.selected, |pick| &pick.proposed).clone();
        if (requested_tool.is_some() || state.tool.transforms_placement() && !selected.is_empty())
            && !state.ensure_selection(&mesh, &selected) {
            remember_transform(state, requested_tool, keyboard);
            editor.status = "正在计算选区与支点，Esc 取消".into();
            return;
        }
        if let Some(mode) = requested_tool {
            let tool = match mode {
                ViewportMode::Move => MeshEditTool::Move,
                ViewportMode::Rotate if state.kind != MeshElementKind::Vertex || selected.len() > 1 => MeshEditTool::Rotate,
                ViewportMode::Scale => MeshEditTool::Scale,
                _ => return,
            };
            let geometry = state.pivot.as_ref().expect("变换已取得当前选区");
            let mask = geometry.vertices.clone();
            let Some(origin) = geometry.origin else {
                editor.status = "请先选择需要变换的点、边或面".into();
                return;
            };
            let start_cursor = if drag_handle.is_some() { press_cursor }
                else { resumed_transform.map_or(viewport_cursor, |start| start.cursor) };
            let before = state.target.as_ref().expect("活动网格来源").draft();
            let selected_elements = selected;
            let waiting_source = starting_while_waiting.then(|| WaitingSourceStart {
                pick: state.waiting_pick.take().map(Arc::new),
                kind: state.kind,
                tool: if state.tool.accepts_transform(mode) { state.tool } else { mode },
                mesh: Arc::clone(&mesh),
            });
            let confirmation = if let Some(start) = resumed_transform { start.confirmation }
                else if drag_handle.is_some() { quick_release } else {
                (starting_while_waiting && (keyboard.just_pressed(KeyCode::Enter)
                    || request == Some(MeshEditAction::Confirm)))
                    .then_some(MoveConfirmation { cursor: cursor.filter(|_| pointer_over_viewport), control })
            };
            state.movement = Some(ElementMove {
                preview: before.clone(),
                before,
                gesture: Gesture {
                    selected_vertices: mask,
                    selected_elements,
                    symmetry_x: state.symmetry_x,
                    proportional: state.proportional,
                    origin,
                    start_cursor,
                    camera,
                    constraint: resumed_transform.map_or_else(|| drag_handle.map_or(MoveConstraint::View, handle_constraint),
                        |start| start.constraint),
                    handle: drag_handle,
                    tool,
                    topology: None,
                    parameter: None,
                    dragging: drag_handle.is_some(),
                    valid: true,
                    snapping,
                    last_input: None,
                    confirm_pending: false,
                    confirmation,
                },
                visual_mesh: None,
                visual_origin: None,
                result_selection: None,
                surface_ticket: 0,
                waiting_source,
            });
            #[cfg(feature = "validation")]
            if validation_move_key || resumed_transform.is_some() {
                state.validation_move_key_started = state.validation_move_key_serial;
            }
            state.release_capture = true;
            if !state.tool.accepts_transform(mode) {
                state.tool = mode;
            }
            editor.status = if starting_while_waiting {
                "正在等待网格资源校验，再开始元素变换，Esc 取消".into()
            } else {
                format!("正在{}；XYZ 约束，{}，Esc/右键取消", tool.label(),
                    if drag_handle.is_some() { "松开/Enter 确认" } else { "左键/Enter 确认" })
            };
        }
    }
}
