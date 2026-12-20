//! 冻结和推进同一笔变换。计算、显示与文档确认分阶段推进，等待期间不再改写落点。
use super::*;
use super::active::{Interaction, Intent, Ready};
use crate::ui::mesh_projection::Gesture;

impl ElementMove {
    /// 网格、变更和结果选区常由同一候选独占，换代时一起移出输入帧。
    fn replace_preview(&mut self, world: &mut EditWorld, draft: MeshDraft, mesh: Option<Arc<WorldMesh>>) {
        let old = std::mem::replace(&mut self.preview, draft);
        let previous = std::mem::replace(&mut self.visual_mesh, mesh);
        if previous.is_some() || old.change.is_some() {
            world.retire((old, previous, self.result_selection.take()));
        }
    }
}

fn apply_preview(
    result: Result<Prepared, String>,
    movement: &mut ElementMove,
    state: &mut MeshEditState,
    world: &mut EditWorld,
    session: &EditorAuthoringSession,
) -> Result<(), String> {
    movement.valid = false;
    let (draft, mesh, visual, selected, origin) = match result? {
        Prepared::Topology { draft, selected, mesh, visual, join } => {
            if let (Some(TopologyOperation::JoinTriangles(preview)), Some(counts)) = (&mut movement.topology, join) {
                preview.counts = Some(counts);
                if counts.quads == 0 {
                    // 降低夹角后可能没有可合并的面；还原原画面，保留参数面板，不能提交上一角度的结果。
                    world.restore(state);
                    movement.replace_preview(world, draft, None);
                    world.retire((mesh, visual, selected));
                    movement.surface_ticket = 0;
                    return Ok(());
                }
            }
            (draft, mesh, visual, Some(selected), None)
        }
        Prepared::Motion { draft, mesh, visual, origin, selected } => (draft, mesh, visual, selected, origin),
        Prepared::NativeSource { .. } | Prepared::AuthorSource { .. }
            | Prepared::Selection { .. } | Prepared::SelectionGeometry(_) | Prepared::Texture(_) | Prepared::PaintSample(..)
            | Prepared::Hover(_) | Prepared::Markers(_) | Prepared::Checked(_) | Prepared::LoopSelection(..) | Prepared::Commit(..) | Prepared::MaterialNodes(..) => unreachable!("只有网格候选进入预览"),
    };
    if let Some(visual) = visual {
        if let Err(error) = draft.scene().and_then(|record| world.show_prepared(state, session, record, visual)) {
            world.retire((draft, mesh, selected));
            return Err(error);
        }
    }
    movement.replace_preview(world, draft, Some(mesh));
    movement.visual_origin = origin;
    // 预览高亮、计数、本地确认和 GLB 重载必须按同一元素类型解释这份编号。
    movement.result_selection = selected.map(|selection| {
        let kind = match movement.topology {
            Some(TopologyOperation::Knife | TopologyOperation::Bevel) => MeshElementKind::Face,
            _ => state.kind,
        };
        (kind, selection)
    });
    movement.surface_ticket = state.jobs.ticket();
    movement.valid = true;
    Ok(())
}

pub(super) fn refresh_topology(
    movement: &mut ElementMove,
    operation: TopologyOperation,
    mesh: &WorldMesh,
    state: &mut MeshEditState,
    world: &mut EditWorld,
    session: &EditorAuthoringSession,
) -> String {
    // 冻结源和选择随任务共享；大操作等待结果时保留上一有效画面，旧票据不可采用。
    movement.valid = false;
    movement.topology = Some(operation);
    let (before, kind, selected) = (movement.before.clone(), state.kind, movement.selected_elements.clone());

    let source_mesh = state.world_mesh.clone().expect("拓扑操作需要已准备的工作网格");
    let work = move |cancel: &AtomicBool| {
        let pairs = if let TopologyOperation::JoinTriangles(preview) = operation {
            let plan = super::super::topology_ops::join_triangles::JoinPlan::build(
                &source_mesh, &selected, preview.degrees, cancel)?;
            if plan.counts.quads == 0 {
                return Ok(Prepared::Topology { draft: before, selected, mesh: source_mesh,
                    visual: None, join: Some(plan.counts) });
            }
            Some(plan)
        } else { None };
        let join = pairs.as_ref().map(|plan| plan.counts);
        let source = before.source;
        if selected.is_empty() { return Err("请先选择需要细分的元素".into()); }
        let result = match (operation, pairs) {
            (_, Some(plan)) => plan.native(&source_mesh, &source.primitives, cancel)?,
            (TopologyOperation::Subdivide(options), _) => super::super::topology_ops::subdivide_native(
                &source.primitives, &source_mesh, source.world, kind, &selected, options,
                source.morph_offsets.as_deref().map(Vec::as_slice), cancel)?,
            _ => unreachable!("只处理参数面板操作"),
        };
        let change = source.topology_change(result.primitives)?;
        let mut draft = MeshDraft::new(source, Some(change));
        let (mesh, visual) = prepare_preview(&mut draft, result.mesh)?;
        Ok(Prepared::Topology { draft, selected: result.selected, mesh, visual, join })
    };
    let TopologyOperation::Subdivide(options) = operation else {
        // 共边配对包含排序，始终使用原有单任务槽，连续滑动只等待最新角度。
        state.jobs.submit(JobKind::Motion, work);
        return "正在匹配选中的三角面，Esc 取消".into();
    };
    // 保守估计整网的最多新增点；小网格沿用原即时预览，超过旧同步预算走后台。
    let cuts = usize::from(options.cuts);
    let estimate = mesh.vertices.len().saturating_add(mesh.edges().len().saturating_mul(cuts))
        .saturating_add(mesh.faces().len().saturating_mul(cuts).saturating_mul(cuts));
    if state.surface_source().is_some() || estimate > IMMEDIATE_VERTICES {
        state.jobs.submit(JobKind::Subdivide, work);
        return format!("正在计算细分 · {} 切，Esc 取消", options.cuts);
    }
    state.jobs.cancel();
    match apply_preview(work(&AtomicBool::new(false)), movement, state, world, session) {
        Ok(()) => subdivision_status(options),
        Err(error) => format!("细分预览无效：{error}"),
    }
}

fn prepare_preview(draft: &mut MeshDraft, mesh: Arc<WorldMesh>) -> Result<(Arc<WorldMesh>, Option<Mesh>), String> {
    if let NativeOrigin::Boundary(before) = &draft.source.origin {
        let record = super::super::mesh_geometry::boundary_record(before, draft, &mesh)?;
        let (source, mesh) = super::super::native_source::NativeSource::from_boundary(&record)?;
        draft.boundary = Some(Arc::new(source));
        return Ok((mesh, Some(make_preview_mesh(&record)?)));
    }
    Ok((mesh, None))
}

fn subdivision_status(options: SubdivisionOptions) -> String {
    format!("细分预览 · {} 切，Enter 确认，Esc 取消", options.cuts)
}

impl Interaction<'_, '_, '_> {
    pub(super) fn motion(self, native: &mut NativeContext, pointer: &feathrise_editor_ui::CanvasPointer,
        native_frame: Option<&session::NativeFrame>, intent: Intent, ready: Ready, escape: bool) {
        let Self { state, editor, session, world, keyboard, camera, mesh, cursor, pointer_over_viewport, request, .. } = self;
        let mouse = &*pointer.buttons;
        let viewport_cursor = cursor.filter(|_| pointer_over_viewport);
        if escape || keyboard.just_pressed(KeyCode::Tab) {
            cancel_move(state, world);
            if let Some(ready) = ready { world.retire(ready); }
            keyboard.clear_just_pressed(KeyCode::Escape);
            keyboard.clear_just_pressed(KeyCode::Tab);
            editor.status = "已取消元素变换，恢复原网格".into();
            return;
        }
        let mut movement = state.movement.take().expect("移动状态已检查");
        let current_camera = movement.camera == camera;
        if !current_camera || mouse.pressed(MouseButton::Middle) {
            world.restore(state);
            state.jobs.cancel();
            state.release_capture = true;
            world.retire((movement, ready));
            editor.status = "视口或导航状态变化，已取消元素变换".into();
            return;
        }
        if movement.dragging && !movement.confirm_pending && movement.confirmation.is_none()
            && (!pointer.primary_active()
                || (mouse.just_released(MouseButton::Left) && !pointer_over_viewport))
        {
            world.restore(state);
            state.jobs.cancel();
            state.release_capture = true;
            world.retire((movement, ready));
            editor.status = "手柄在视口外释放，已取消元素变换".into();
            return;
        }
        if let Some(waiting) = movement.waiting_source.take() {
            let same_target = native_frame.is_some_and(|frame| state.matches_frame(frame));
            let original = waiting.pick.as_ref().map_or(&movement.selected_elements, |pick| &pick.original);
            let selection_changed = state.kind != waiting.kind || state.tool != waiting.tool
                || !state.selected.same_snapshot(original) || !Arc::ptr_eq(&mesh, &waiting.mesh);
            if !same_target || selection_changed || intent.changes(state) {
                world.restore(state);
                state.jobs.cancel();
                // 切换是新的用户请求：取消旧意图后仍沿用公共选区转换和工具能力。
                if same_target { intent.apply(state, &mesh); }
                state.release_capture = true;
                world.retire((movement, ready));
                editor.status = "来源、选区或工具已变化，已取消等待中的元素变换".into();
                return;
            }
            if native_frame.is_some_and(|frame| frame.waiting()) {
                let confirm = confirm_input(request, keyboard, mouse, movement.dragging, pointer_over_viewport);
                capture_deferred_input(keyboard, &mut movement.constraint, &mut movement.confirmation,
                    viewport_cursor, confirm);
                movement.waiting_source = Some(waiting);
                state.movement = Some(movement);
                editor.status = "正在等待网格资源校验，再开始元素变换，Esc 取消".into();
                return;
            }
            if let Some(pick) = waiting.pick { pick.apply(state); }
        }
        let deferred_confirmation = movement.confirmation.take();
        update_axis(keyboard, &mut movement.constraint,
            deferred_confirmation.is_none() && !movement.confirm_pending && movement.topology.is_none());
        let parameter_preview = matches!(movement.topology, Some(TopologyOperation::Subdivide(_) | TopologyOperation::JoinTriangles(_)));
        let sculpting = matches!(movement.topology, Some(TopologyOperation::Sculpt(_)));
        let fixed_shape = matches!(movement.topology, Some(TopologyOperation::Shape(edit)) if edit != ShapeEdit::MergeByDistance);
        if let Some((_, result)) = ready {
            match apply_preview(result, &mut movement, state, world, session) {
                Ok(()) => {
                    if let Some(TopologyOperation::Subdivide(options)) = movement.topology {
                        editor.status = subdivision_status(options);
                    } else if let Some(TopologyOperation::JoinTriangles(preview)) = movement.topology {
                        editor.status = if movement.valid {
                            format!("三角面转四边面 · 最大面夹角 {}°，Enter 确认，Esc 取消", preview.degrees)
                        } else {
                            "没有可合并的相邻三角面，请调整夹角或按 Esc 重新选面".into()
                        };
                    }
                }
                Err(error) if fixed_shape => {
                    // 没有可调参数的操作失败后，立即允许用户补选或改选，不需要先取消空预览。
                    world.restore(state);
                    state.release_capture = true;
                    editor.status = format!("{}未执行，{error}", super::super::operation_preview::operation_label(&movement));
                    world.retire(movement);
                    return;
                }
                Err(error) => {
                    if matches!(movement.topology, Some(TopologyOperation::Slide | TopologyOperation::Shape(ShapeEdit::MergeByDistance))) {
                        // 微调失败时旧结果已不对应当前参数，退回初态再允许作者继续调节。
                        world.restore(state);
                        movement.replace_preview(world, movement.before.clone(), None);
                        movement.surface_ticket = 0;
                    }
                    editor.status = format!("{}预览无效：{error}", super::super::operation_preview::operation_label(&movement));
                }
            }
        }
        // 无拖动参数的拓扑命令只计算一次。即使指针仍在工具栏上，也可直接预览并用 Enter 确认。
        movement.adjust_parameter(request);
        let mut pointer_input = if fixed_shape || movement.parameter.is_some() {
            Some((Vec2::ZERO, false))
        } else if let Some(confirmation) = deferred_confirmation {
            confirmation.cursor.map(|cursor| (cursor, confirmation.control))
        } else if pointer_over_viewport {
            cursor.map(|cursor| (cursor, keyboard.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight])))
        } else { None };
        if sculpting {
            // 一笔内串行采用增量，以队尾最新指针覆盖中间采样。松开时冻结终点，等最后一段完成才提交。
            if !movement.confirm_pending && let Some((point, _)) = pointer_input {
                state.sculpt_pending = Some(point);
            }
            pointer_input = if state.jobs.waiting().is_none() {
                state.sculpt_pending.take().map(|point| (point, false))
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
                editor.status = refresh_topology(&mut movement, TopologyOperation::Subdivide(next), &mesh, state, world, session);
            }
        } else if let Some(TopologyOperation::JoinTriangles(preview)) = movement.topology {
            if !movement.confirm_pending && let Some(MeshEditAction::JoinAngle(degrees)) = request
                && degrees <= 180 && degrees != preview.degrees
            {
                let operation = TopologyOperation::JoinTriangles(QuadPreview { degrees, counts: None });
                editor.status = refresh_topology(&mut movement, operation, &mesh, state, world, session);
            }
        } else if (!movement.confirm_pending || sculpting) && let Some((cursor, control)) = pointer_input {
            let start = *movement.start_cursor.get_or_insert(cursor);
            if !movement.dragging && movement.topology.is_none() && movement.tool == MeshEditTool::Rotate
                && rotation_delta(camera, start, start, movement.origin, movement.constraint).is_err()
            {
                // R 可从轴心启动，等待首个能确定旋转方向的指针。
                movement.start_cursor = rotation_delta(camera, cursor, cursor, movement.origin, movement.constraint)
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
                let mut frozen = movement.clone();
                // 连续笔触只读取最近已采用的候选。抓取和其他手势始终相对最初的冻结网格。
                let source = if accumulate {
                    frozen.visual_mesh.clone().unwrap_or_else(|| mesh.clone())
                } else {
                    frozen.preview = frozen.before.clone();
                    mesh.clone()
                };
                frozen.visual_mesh = None;
                frozen.result_selection = None;
                let kind = state.kind;
                let projected = !matches!(&frozen.before.source.origin, NativeOrigin::Boundary(_));
                let sliding = matches!(frozen.topology, Some(TopologyOperation::Slide));
                let work = move |cancel: &AtomicBool| {
                    let (mut draft, prepared) = super::super::operation_preview::pointer_preview(&frozen, &source, kind, cursor, control, cancel)?;
                    let (mesh, selected) = match prepared {
                        Some((mesh, selected)) => (mesh, Some(selected)),
                        None => {
                            let mesh = Arc::new(draft.source.preview_mesh(draft.change.as_ref(), cancel)?);
                            if sculpting || sliding {
                                super::super::sculpt::validate_displacement(&source, &mesh, cancel)?;
                            }
                            (mesh, None)
                        }
                    };
                    let (mesh, visual) = prepare_preview(&mut draft, mesh)?;
                    // 直接提交的边界还需按量化后的真实坐标计算旋转、缩放结束时的支点。
                    let origin = if frozen.topology.is_none() && (frozen.tool == MeshEditTool::Move || !projected) {
                        selection_center_checked(&mesh.vertices, &frozen.selected_vertices, cancel)?
                    } else { None };
                    Ok(Prepared::Motion { draft, mesh, visual, origin, selected })
                };
                let immediate_move = movement.topology.is_none() && movement.tool == MeshEditTool::Move
                    && movement.before.source.small_motion();
                if (projected && !immediate_move) || sculpting || sliding || matches!(movement.topology, Some(TopologyOperation::Shape(_))) || movement.symmetry_x
                    || movement.proportional.enabled
                    || matches!(movement.topology, Some(TopologyOperation::Extrude { .. })) && movement.selected_elements.len() > 1
                    || mesh.vertices.len() > IMMEDIATE_VERTICES
                    || movement.topology.is_some() && mesh.vertices.len() > IMMEDIATE_VERTICES / 2
                {
                    movement.valid = false;
                    state.jobs.submit(JobKind::Motion, work);
                    editor.status = format!("正在计算{}预览", super::super::operation_preview::operation_label(&movement));
                } else {
                    // 同步落点也要换票，否则下一帧可能复用上一位置的表面回执。
                    state.jobs.cancel();
                    #[cfg(feature = "validation")]
                    let started = std::time::Instant::now();
                    if let Err(error) = apply_preview(work(&AtomicBool::new(false)), &mut movement, state, world, session) {
                        editor.status = format!("{}预览无效：{error}", super::super::operation_preview::operation_label(&movement));
                    }
                    #[cfg(feature = "validation")]
                    { state.validation_motion_time = started.elapsed(); }
                }
            }
        }
        let confirm = deferred_confirmation.is_some() || movement.confirm_pending
            || confirm_input(request, keyboard, mouse, movement.dragging, pointer_over_viewport);
        keyboard.clear_just_pressed(KeyCode::Enter);
        keyboard.clear_just_pressed(KeyCode::KeyG);
        keyboard.clear_just_pressed(KeyCode::KeyR);
        keyboard.clear_just_pressed(KeyCode::KeyS);
        keyboard.clear_just_pressed(KeyCode::KeyA);
        for key in [KeyCode::Digit1, KeyCode::Digit2, KeyCode::Digit3] {
            keyboard.clear_just_pressed(key);
        }
        if confirm {
            if native_frame.is_some_and(|frame| frame.waiting()) {
                // 已采集本次落点和约束，但来源事件尚未收口时不能提交或用旧候选冒充新结果。
                movement.confirm_pending = true;
                state.movement = Some(movement);
                editor.status = "正在等待网格资源校验，再确认元素变换".into();
                return;
            }
            if state.jobs.waiting().is_some() {
                // 无论是松手还是在参数面板按确认，都只采用本次输入对应的候选。
                movement.confirm_pending = true;
                state.movement = Some(movement);
                return;
            }
            // valid 只描述最新落点。手柄越过几何边界时，画面仍停在本次拖动最后成功的
            // preview、visual_mesh 和 surface_ticket。沿用整组结果，继续核对显示和来源再提交一次。
            let keep_preview = !movement.valid && movement.dragging && movement.topology.is_none()
                && movement.visual_mesh.is_some();
            if !movement.valid && !keep_preview {
                if movement.dragging {
                    world.restore(state);
                    state.release_capture = true;
                    if !sculpting { editor.status = "没有有效的变换位置，网格未改变".into(); }
                    world.retire(movement);
                    return;
                }
                if !parameter_preview {
                    editor.status = "当前几何无效，不能确认；请继续移动或 Esc 取消".into();
                }
                movement.confirm_pending = false; // 无效落点必须允许继续调整，不能被等待态永久锁住。
                state.movement = Some(movement);
                return;
            }
            let after = match state.gesture_for(&movement, native.display.read()) {
                Some(Gesture::Visible(document)) => Some(document),
                Some(Gesture::Unchanged) => {
                    movement.replace_preview(world, movement.before.clone(), None);
                    None
                }
                Some(Gesture::Failed(error)) => {
                    editor.status = format!("GLB 表面预览失败：{error}");
                    movement.confirm_pending = false;
                    state.movement = Some(movement);
                    return;
                }
                Some(Gesture::Pending | Gesture::Displayed) => {
                    movement.confirm_pending = true;
                    state.movement = Some(movement);
                    editor.status = "正在显示 GLB 表面预览".into();
                    return;
                }
                None => None, // 未变化或没有 GLB 文档的边界。有效模型变更在提交处必须持有文档。
            };
            let result = native.confirm_movement(state, world, session, editor, &mut movement, &mesh, after);
            world.restore(state);
            state.release_capture = true;
            match result {
                Ok(changed) => {
                    editor.status = if state.jobs.waiting() == Some(JobKind::Commit) {
                        "正在确认网格修改".into()
                    } else if changed && keep_preview {
                        "松手位置无效，保留最后一次有效变换".into()
                    } else if changed && matches!(state.target, Some(EditTarget::Native(_))) {
                        "正在提交 GLB 网格修改".into()
                    } else if changed && let Some(TopologyOperation::Shape(edit)) = movement.topology {
                        format!("已完成{}，可一次撤销", edit.label())
                    } else if changed {
                        format!(
                            "已{}所选元素；一次撤销恢复完整网格",
                            super::super::operation_preview::operation_label(&movement)
                        )
                    } else {
                        "元素位置未改变".into()
                    };
                    if !state.committing() { native.finish_confirmation(state, world, editor); }
                }
                Err(error) => editor.status = format!("未采用元素变换：{error}"),
            }
            world.retire(movement);
        } else {
            if sculpting && movement.valid {
                editor.status = "雕刻中，松开确认整笔，Esc 取消".into();
            } else if movement.valid && movement.topology.is_some() && !parameter_preview && state.jobs.waiting().is_none() {
                let mut message = super::super::operation_preview::operation_label(&movement).to_owned();
                if matches!(movement.topology, Some(TopologyOperation::Shape(ShapeEdit::MergeByDistance)))
                    && let Some((cursor, control, _)) = movement.last_input
                    && let Ok(distance) = super::super::operation_preview::merge_distance(&movement, cursor, control)
                {
                    message.push_str(&format!(" · {distance:.6} 米"));
                    if movement.parameter.is_none() { message.push_str("，左右移动调节"); }
                }
                editor.status = format!("{message} · 左键/Enter 确认，Esc 取消");
            } else if movement.valid && !parameter_preview && state.jobs.waiting().is_none() {
                editor.status = format!(
                    "正在{} · {}；XYZ 约束，{}，Esc/右键取消",
                    super::super::operation_preview::operation_label(&movement),
                    movement.constraint.label(),
                    if movement.dragging {
                        "松开/Enter 确认"
                    } else {
                        "左键/Enter 确认"
                    }
                );
            }
            state.movement = Some(movement);
        }
    }
}

#[cfg(test)]
#[test]
fn replaced_cancelled_and_confirmed_candidates_retire_off_the_input_path() {
    use crate::{authoring::{AuthoringRetirement, mesh_edit::tests}, viewport::placement_move::interaction_tests as fixture};

    for end in [KeyCode::Escape, KeyCode::Enter] {
        let (mut app, _, node) = tests::app();
        tests::enter(&mut app, node);
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::KeyG);
        fixture::step(&mut app, node, Vec2::ZERO);
        let preview = |app: &App| {
            let state = app.world().resource::<MeshEditState>();
            let mesh = state.movement.as_ref().unwrap().visual_mesh.as_ref().unwrap();
            assert!(!Arc::ptr_eq(mesh, state.world_mesh.as_ref().unwrap()));
            Arc::downgrade(mesh)
        };
        tests::step_until_ready(&mut app, node, Vec2::new(0.025, 0.));
        let first = preview(&app);
        let cursor = Vec2::new(0.04, 0.);
        tests::step_until_ready(&mut app, node, cursor);
        let last = preview(&app);
        assert!(!first.ptr_eq(&last));
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(end);
        tests::step_until_ready(&mut app, node, cursor);
        assert!(!app.world().resource::<MeshEditState>().moving());
        // 夹具不安装回收系统。移走唯一的后台队列才能释放两份预览，确认后的场景历史也不持有它们。
        assert!(first.upgrade().is_some() && last.upgrade().is_some());
        app.world_mut().remove_resource::<AuthoringRetirement>().unwrap();
        assert!(first.upgrade().is_none() && last.upgrade().is_none());
    }
}
