//! 活动网格每帧只消费一次输入。选区准备和后台结果先于手势，手势先于工具和普通拾取。
use super::*;
use crate::viewport::placement_move::MoveCamera;

pub(super) type Ready = Option<(JobKind, Result<Prepared, String>)>;

pub(super) struct Interaction<'a, 'w, 's> {
    pub state: &'a mut MeshEditState,
    pub world: &'a mut EditWorld<'w, 's>,
    pub editor: &'a mut SceneEditorState,
    pub session: &'a mut EditorAuthoringSession,
    pub keyboard: &'a mut ButtonInput<KeyCode>,
    pub mesh: Arc<WorldMesh>,
    pub camera: MoveCamera,
    pub cursor: Option<Vec2>,
    pub press_cursor: Option<Vec2>,
    pub pointer_over_viewport: bool,
    pub release_was_captured: bool,
    pub snapping: feathrise_editor_core::EditorSnapSettings,
    pub modified: bool,
    pub request: Option<MeshEditAction>,
    pub starting_while_waiting: bool,
    pub pointer_while_waiting: bool,
    #[cfg(feature = "validation")]
    pub validation_pick_press: bool,
    #[cfg(feature = "validation")]
    pub validation_move_key: bool,
}

/// 用户切换模式时可以取消旧选区。不同等待阶段使用同一判断，重复点选当前模式保留选区。
#[derive(Default, Clone, Copy)]
pub(super) struct Intent {
    pub requested_kind: Option<MeshElementKind>,
    pub tool_change: Option<ViewportMode>,
    pub select_all: bool,
    pub requested_transform: Option<ViewportMode>,
    pub resumed_transform: Option<SelectionTransform>,
}

impl Intent {
    pub(super) fn read(request: Option<MeshEditAction>, keyboard: &ButtonInput<KeyCode>, modified: bool) -> Self {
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
        Self { requested_kind, select_all, tool_change, requested_transform, resumed_transform: None }
    }

    pub(super) fn changes(&self, state: &MeshEditState) -> bool {
        self.requested_kind.is_some_and(|kind| kind != state.kind) || self.select_all || self.tool_change.is_some()
    }

    pub(super) fn apply(&self, state: &mut MeshEditState, mesh: &Arc<WorldMesh>) {
        state.change_selection(mesh, self.requested_kind.unwrap_or(state.kind), self.select_all);
        if let Some(tool) = self.tool_change.filter(|tool| state.supports_tool(*tool)) { state.tool = tool; }
    }
}

pub(super) fn accept_entry(state: &mut MeshEditState, session: &EditorAuthoringSession,
    editor: &mut SceneEditorState, world: &mut EditWorld, instance: Option<DirectInstance>, ready: Ready) {
    match ready {
        Some((JobKind::Enter, Ok(Prepared::AuthorSource { record, source, mesh, selected })))
            if matches!(state.target, Some(EditTarget::Scene(_))) => {
            // JobKind::Enter 由会话票据筛选，函数开头已复核场景、对象及作者修订。
            let target = state.target.as_mut().and_then(EditTarget::scene_mut).expect("活动场景来源");
            target.record = record;
            target.source = Some(source);
            state.set_elements(MeshElementKind::Vertex, selected);
            state.world_mesh = Some(mesh);
            editor.status = EDIT_HINT.into();
        }
        Some((JobKind::Enter, Ok(Prepared::NativeSource { source, mesh, selected, scene, kind }))) => {
            let stale_topology = source.editing.stale;
            // 内置配方在后台展开后才有真实节点地址。从这里起，所有普通网格都用同一个实例和版本校验。
            if let Some(EditTarget::Scene(SceneTarget { binding: SceneBinding::Builtin(Some(expected)), .. })) = &state.target
                && let Some(instance) = instance.filter(|now| now == expected)
                && scene.as_ref().is_some_and(|d| d.input.builtin().is_some())
            {
                state.target = Some(EditTarget::Native(NativeTarget {
                    origin: source.origin.clone(), node: source.node, root: instance.root, entity: instance.root,
                    world: instance.world, source: None, pending_commit: None,
                }));
            }
            match state.target.as_mut() {
                Some(EditTarget::Native(target)) if scene.as_ref().is_none_or(|s| s.input.current(session))
                    && source.node == target.node && source.origin.same_version(&target.origin) && source.world == target.world => {
                    target.source = Some(source);
                    state.scene_document = scene;
                }
                _ => {
                    exit(state, world);
                    editor.status = "网格读取期间来源已变化".into();
                    return;
                }
            }
            let kind = kind.unwrap_or(state.kind);
            state.retire_mesh(world);
            state.set_elements(kind, selected);
            state.world_mesh = Some(mesh);
            editor.status = if state.stale_modifiers() { "修改器配方与几何不符，已保留当前网格，可用「保留结果」清除失效配方" }
                else if state.evaluated() { "当前显示修改器结果，点「编辑基础」继续改形" }
                else if stale_topology { "部分多边面或 UV 接缝与模型不符，已忽略失效记录" }
                else { EDIT_HINT }.into();
        }
        Some((JobKind::Enter, Err(error))) => {
            exit(state, world);
            editor.status = format!("无法进入网格编辑：{error}");
        }
        _ => {}
    }
}

impl Interaction<'_, '_, '_> {
    pub(super) fn dispatch(mut self, native: &mut NativeContext, pointer: &feathrise_editor_ui::CanvasPointer,
        uv_pointer: &super::super::uv_input::Pointer, native_frame: Option<&session::NativeFrame>,
        mut intent: Intent, mut ready: Ready) {
        let Self { ref mut request, camera, cursor, pointer_over_viewport, modified,
            press_cursor, release_was_captured, .. } = self;
        let (state, editor, keyboard) = (&mut *self.state, &mut *self.editor, &mut *self.keyboard);
        let mouse = &*pointer.buttons;
        let escape = keyboard.just_pressed(KeyCode::Escape)
            || (state.moving() && mouse.just_pressed(MouseButton::Right))
            || *request == Some(MeshEditAction::Cancel);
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
        let viewport_cursor = cursor.filter(|_| pointer_over_viewport);
        if state.jobs.waiting() == Some(JobKind::SelectionGeometry) || matches!(ready, Some((JobKind::SelectionGeometry, _))) {
            // 在等待期间换模式、换工具或重新点选，都以最后一次请求为准，旧任务结清前仍占原席位。
            let mut new_pick = press_cursor.is_some() && !release_was_captured
                && state.pending_selection.as_ref().is_none_or(|pending| pending.transform.is_none());
            if new_pick && keyboard.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight])
                && let Some(pending) = state.pending_selection.as_mut().filter(|pending| pending.pick.is_some()) {
                pending.next_shift = press_cursor;
                new_pick = false;
            }
            let cancel = escape || mouse.any_just_pressed([MouseButton::Middle, MouseButton::Right]);
            if cancel || intent.changes(state) || new_pick {
                state.cancel_selection();
                ready = None;
                if cancel {
                    keyboard.clear_just_pressed(KeyCode::Escape);
                    state.release_capture = true;
                    editor.status = "已取消选区计算，保留原选择".into();
                    return;
                }
            } else {
                // 展开的 UV 画布也会发起全选。等待时按 G 仍然切到 UV 移动，不启动三维变换。
                let uv = state.uv_expanded();
                let Some(pending) = state.pending_selection.as_mut() else { state.jobs.cancel(); return; };
                if pending.pick.is_some_and(|(view, tool)| view != camera || tool != state.tool) {
                    state.cancel_selection();
                    editor.status = "视口或工具已变化，已取消等待中的拾取".into();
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
                        editor.status = "视口已变化，已取消等待中的变换".into();
                        return;
                    }
                    let confirm = confirm_input(*request, keyboard, mouse, false, pointer_over_viewport && !release_was_captured);
                    capture_deferred_input(keyboard, &mut start.constraint, &mut start.confirmation, viewport_cursor, confirm);
                } else if let Some(next) = request.or(topology_shortcut.filter(|_| !uv)) {
                    pending.action = Some(next);
                }
                let Some((_, result)) = ready.take() else { return; };
                match state.finish_selection(&self.mesh, result, self.starting_while_waiting) {
                    Ok(done) => {
                        if let Some(cursor) = done.next_shift {
                            state.select_at(&self.mesh, camera, cursor, true);
                            let pending = state.pending_selection.as_mut().expect("已派发追加拾取");
                            pending.action = done.action;
                            pending.transform = done.transform;
                            return;
                        }
                        *request = done.action;
                        intent.resumed_transform = done.transform;
                        intent.requested_transform = intent.resumed_transform.map(|start| start.mode);
                        editor.status = if uv && state.surface.view.mode == UvMode::Edge {
                            format!("已选 {} 条 UV 边", state.surface.view.edges.len())
                        } else { format!("已选 {} {}", state.selected_count(), state.kind.label()) };
                    }
                    Err(error) => { editor.status = error; return; }
                }
            }
        }
        if state.jobs.waiting() == Some(JobKind::Analyze) || matches!(ready, Some((JobKind::Analyze, _))) {
            if let Some((_, result)) = ready {
                editor.status = result.and_then(|r| state.accept_analysis(r)).unwrap_or_else(|e| e);
            }
            return;
        }
        if state.jobs.waiting() == Some(JobKind::Texture) || matches!(ready, Some((JobKind::Texture, _))) {
            if let Some((_, result)) = ready {
                self.world.restore(state);

                editor.status = result.and_then(|prepared| {
                    if let Prepared::MaterialNodes(source, draft) = prepared {
                        if !state.nodes_open() || state.surface_source().is_none_or(|s| !Arc::ptr_eq(s, &source)) {
                            return Err("材质节点来源已变化".into());
                        }
                        state.surface.nodes = draft;
                        return Ok("已更新节点草稿，烘焙后应用到选面".into());
                    }
                    if let Prepared::PaintSample(source, color) = prepared { return state.accept_sample(&source, color); }
                    let Prepared::Texture(bytes) = prepared else { return Err("贴图任务已失效".into()); };
                    state.surface_action(MeshSurfaceAction::Texture, Some(bytes), self.session, native.documents.as_deref(), None)
                        .map(String::from)
                }).unwrap_or_else(|reason| reason);
            }
            return;
        }
        if matches!(state.jobs.waiting(), Some(JobKind::BoxSelection))
            || matches!(ready, Some((JobKind::BoxSelection, _)))
        {
            if escape {
                state.jobs.cancel();
                keyboard.clear_just_pressed(KeyCode::Escape);
                editor.status = "已取消框选，保留原选择".into();
            } else if let Some((_, Ok(Prepared::Selection { selected, camera: frozen_camera }))) = ready {
                if camera == frozen_camera {
                    state.selected = selected;
                    editor.status = format!("框选完成，已选 {} {}", state.selected_count(), state.kind.label());
                } else {
                    editor.status = "视口已变化，已保留原选择".into();
                }
            }
            return;
        }
        if state.boxing() {
            if let Some(status) = state.update_box(camera, pointer, keyboard, *request,
                press_cursor, cursor.filter(|_| pointer_over_viewport)) {
                editor.status = status;
            }
            return;
        }
        if state.movement.is_some() {
            self.motion(native, pointer, native_frame, intent, ready, escape);
        } else {
            self.actions(native, pointer, uv_pointer, intent, topology_shortcut, escape);
        }
    }
}
