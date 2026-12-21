//! 活动网格每帧只消费一次输入。选区准备和后台结果先于手势，手势先于工具和普通拾取。
use super::*;

pub(crate) fn apply_intent(state: &mut MeshEditState, intent: Intent, mesh: &Arc<WorldMesh>) {
    state.change_selection(mesh, intent.requested_kind.unwrap_or(state.kind), intent.select_all);
    if let Some(tool) = intent.tool_change.filter(|tool| state.supports_tool(*tool)) { state.tool = tool; }
}

pub(crate) fn dispatch(mut frame: Interaction, pointer: &feathrise_editor_ui::CanvasPointer,
    uv_pointer: &Pointer,
    mut intent: Intent, mut ready: Ready) {
    let Interaction { ref mut request, camera, cursor, pointer_over_viewport,
        press_cursor, release_was_captured, .. } = frame;
    let (state, status, keyboard) = (&mut *frame.state, &mut *frame.status, &mut *frame.keyboard);
    let mouse = &*pointer.buttons;
    let escape = keyboard.just_pressed(KeyCode::Escape)
        || (state.moving() && mouse.just_pressed(MouseButton::Right))
        || *request == Some(MeshEditAction::Cancel);
    let topology_shortcut = intent.topology_shortcut;
    let viewport_cursor = cursor.filter(|_| pointer_over_viewport);
    if state.jobs.waiting() == Some(JobKind::SelectionGeometry) || matches!(ready, Some((JobKind::SelectionGeometry, _))) {
        // 普通点选替换旧请求。Shift 依赖前一笔的结果，后续变换必须等所有点击都已应用。
        let mut new_pick = press_cursor.filter(|_| !release_was_captured
            && state.pending_selection.as_ref().is_none_or(|pending| pending.transform.is_none()));
        let tool = state.tool;
        if let Some(cursor) = new_pick && !state.uv_expanded()
            && keyboard.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight])
            && state.pending_selection.as_mut().is_some_and(|pending| pending.extend_pick(camera, tool, cursor)) {
            new_pick = None;
        }
        let cancel = escape || mouse.any_just_pressed([MouseButton::Middle, MouseButton::Right]);
        if cancel || intent.changes(state.kind) || new_pick.is_some() {
            state.cancel_selection();
            ready = None;
            if cancel {
                keyboard.clear_just_pressed(KeyCode::Escape);
                state.release_capture = true;
                *status = "已取消选区计算，保留原选择".into();
                return;
            }
        } else {
            // 展开的 UV 画布也会发起全选。等待时按 G 仍然切到 UV 移动，不启动三维变换。
            let uv = state.uv_expanded();
            let Some(pending) = state.pending_selection.as_mut() else { state.jobs.cancel(); return; };
            if !pending.matches_view(camera, state.tool) {
                state.cancel_selection();
                *status = "视口或工具已变化，已取消等待中的拾取".into();
                return;
            }
            if uv && intent.requested_transform == Some(ViewportMode::Move) {
                *request = Some(MeshEditAction::Surface(MeshSurfaceAction::Uv(UvAction::Mode(UvMode::Move))));
                keyboard.clear_just_pressed(KeyCode::KeyG);
            }
            if let Some(mode) = intent.requested_transform.filter(|_| !uv) {
                pending.transform = Some(SelectionTransform::new(mode, camera, viewport_cursor));
                pending.action = None;
            }
            if let Some(start) = &mut pending.transform {
                if start.camera != camera {
                    state.cancel_selection();
                    *status = "视口已变化，已取消等待中的变换".into();
                    return;
                }
                let confirm = (frame.ops.input.confirm)(*request, keyboard, mouse, false, pointer_over_viewport && !release_was_captured);
                (frame.ops.input.capture)(keyboard, &mut start.constraint, &mut start.confirmation, viewport_cursor, confirm);
            } else if let Some(next) = request.or(topology_shortcut.filter(|_| !uv)) {
                pending.action = Some(next);
            }
            let Some((_, result)) = ready.take() else { return; };
            match state.finish_selection(frame.ops.input.pick, &frame.mesh, result, frame.starting_while_waiting) {
                Ok(None) => return,
                Ok(Some(done)) => {
                    *request = done.action;
                    intent.resumed_transform = done.transform;
                    intent.requested_transform = intent.resumed_transform.map(|start| start.mode);
                    *status = if uv && state.surface.view.mode == UvMode::Edge {
                        format!("已选 {} 条 UV 边", state.surface.view.edges.len())
                    } else { format!("已选 {} {}", state.selected_count(), state.kind.label()) };
                }
                Err(error) => { *status = error; return; }
            }
        }
    }
    if state.jobs.waiting() == Some(JobKind::Analyze) || matches!(ready, Some((JobKind::Analyze, _))) {
        if let Some((_, result)) = ready {
            *status = result.and_then(|r| state.accept_analysis(r)).unwrap_or_else(|e| e);
        }
        return;
    }
    if matches!(state.jobs.waiting(), Some(JobKind::Texture | JobKind::SurfaceDraft))
        || matches!(ready, Some((JobKind::Texture | JobKind::SurfaceDraft, _))) {
        if let Some((_, result)) = ready {
            frame.world.restore(state);

            match result {
                Ok(Prepared::MaterialNodes(source, draft)) => {
                    if !state.nodes_open() || state.surface_source().is_none_or(|s| !Arc::ptr_eq(s, &source)) {
                        *status = "材质节点来源已变化".into();
                        return;
                    }
                    state.surface.nodes = draft;
                    *status = "已更新节点草稿，烘焙后应用到选面".into();
                }
                Ok(Prepared::PaintSample(source, color)) => {
                    *status = crate::paint::accept_sample(state, &source, color).unwrap_or_else(|error| error);
                }
                Ok(Prepared::Texture(bytes)) => {
                    *status = crate::surface::action(state, frame.ops.surface, MeshSurfaceAction::Texture, Some(bytes), frame.action)
                        .map(String::from).unwrap_or_else(|error| error);
                }
                Ok(_) => *status = "贴图任务已失效".into(),
                Err(error) => *status = error,
            }
        }
        return;
    }
    if state.boxing() {
        if let Some(message) = state.update_box(frame.ops.input, camera, pointer, keyboard, *request,
            press_cursor, cursor.filter(|_| pointer_over_viewport)) {
            *status = message;
        }
        return;
    }
    if state.movement.is_some() {
        super::motion::motion(frame, pointer, intent, ready, escape);
    } else {
        super::actions::actions(frame, pointer, uv_pointer, intent, topology_shortcut, escape);
    }
}
