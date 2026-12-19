//! 唯一编辑状态机：元素/框选、G/R/S与拓扑预览，完整身份核对后每笔只提交一次。

use super::{
    geometry::*,
    jobs::{IMMEDIATE_VERTICES, JobKind, Prepared},
    native_source::{NativeOrigin, main_scene_source},
    preview::{EditWorld, make_preview_mesh},
    resources::MeshEditState,
    selection::{MeshSelection, SelectionTransfer},
    selection_geometry::SelectionTransform,
    topology_ops::{
        MAX_SUBDIVISION_CUTS, SubdivisionCorner, SubdivisionOptions,
    },
    types::*,
};
use crate::{
    authoring::{EditorAuthoringSession, is_builtin_mesh},
    resources::{SceneEditorState, SceneEditorViewportState},
    types::EditorTool,
    viewport::{
        context::ViewportPointer,
        modes::{ViewportMode, ViewportModeState},
        placement_move::{MoveInputContext, SourceNodeLookup, pick_placement_handle, selected_record},
    },
};
use bevy::{ecs::system::SystemParam, prelude::*};
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use crate::ui::file_manager::{BLENDER_FILE_BLOCKER, FileWriteReservations};

#[cfg(test)]
use super::native_source::direct_scene_content_hash;

#[cfg(test)]
#[path = "input_waiting_tests.rs"]
mod waiting_tests;

#[path = "commit.rs"]
mod commit;

#[cfg(test)]
#[path = "input_source_tests.rs"]
mod native_save_tests;

#[path = "session.rs"]
mod session;
pub(super) use session::{sample, SessionFrame};
use session::Projection;

#[derive(SystemParam)]
pub(crate) struct MeshEditExternalOwners<'w, 's> {
    shared: crate::ui::input_ownership::PointerOwners<'w>,
    navigation: Option<Res<'w, crate::viewport::navigation::ViewportNavigationState>>,
    preview: Option<Res<'w, crate::ui::asset_preview::AssetPreviewNavigation>>,
    colors: Query<'w, 's, (), With<crate::viewport::modes::SurfaceColorChannel>>,
    commits: Option<MessageReader<'w, 's, feathrise_editor_ui::NumericInputCommitted>>,
}

impl MeshEditExternalOwners<'_, '_> {
    // 同帧输入末位数字和回车时焦点已经清空，1/2/3 仍属于色值，不能再切换点边面。
    fn owns_color_input(&mut self, field: Option<Entity>) -> bool {
        let mut owned = field.is_some_and(|entity| self.colors.contains(entity));
        // 编辑器暂停时消息可能多帧留在同一批次，只拦截首次收到提交的那一帧。
        if let Some(commits) = &mut self.commits {
            for event in commits.read() { owned |= self.colors.contains(event.entity); }
        }
        owned
    }

    fn navigating(&self) -> bool {
        self.navigation.as_ref().is_some_and(|nav| nav.owns_mouse())
            || self.preview.as_ref().is_some_and(|preview| preview.dragging())
    }
}

/// 文件入口只提供画布、文件和节点身份；元素选择与手势仍由下方同一个状态机处理。
#[derive(SystemParam)]
pub(super) struct NativeContext<'w, 's> {
    pointer: ViewportPointer<'w, 's>,
    animation: Option<ResMut<'w, crate::ui::asset_preview::AnimationEditorState>>,
    preview: Option<Res<'w, crate::ui::asset_preview::AssetPreviewState>>,
    documents: Option<Res<'w, crate::ui::asset_preview::DocumentState>>,
    animation_host: Option<Res<'w, feathrise_editor_animation_model::host::AnimationHost>>,
    scene_projection: Option<Res<'w, crate::ui::scene_source_glb::SceneProjection>>,
    file_projection: Option<Res<'w, crate::ui::asset_preview::surface_projection::SurfaceProjection>>,
    requests: Option<ResMut<'w, Messages<crate::ui::scene_source_glb::SourceGlbRequest>>>,
    source_mesh: Option<ResMut<'w, Messages<crate::ui::asset_preview::animation::OpenSourceMesh>>>,
    files: Option<ResMut<'w, crate::ui::file_manager::FileManagerState>>,
    textures: Option<MessageReader<'w, 's, crate::ui::file_manager::PickedMeshTexture>>,
    receipts: Option<MessageReader<'w, 's, crate::ui::scene_source_glb::SourceGlbReceipt>>,
    editing: Option<ResMut<'w, crate::ui::scene_source_glb::Editing>>,
}

const WAIT_CANVAS: &str = "正在等待 GLB 画布与草稿同步";
const WAIT_ENTRY: &str = "正在准备 GLB 的基础网格，Tab 或 Esc 取消";
const WAIT_NODE: &str = "正在等待选中节点与 GLB 草稿同步";
const EDIT_HINT: &str = "编辑模式 · 1 点 / 2 边 / 3 面 · A 全选 · Tab 返回对象";

impl WaitingSourcePick {
    fn apply(&self, state: &mut MeshEditState) {
        state.selected = self.proposed.clone();
        state.pivot = None;
        #[cfg(feature = "validation")]
        {
            state.validation_pick_press_handled = self.serial;
            state.validation_pick_press_context.push_str("；来源收口后已处理等待中的选择");
        }
    }
}

fn target_is_current(
    target: &SceneTarget,
    editor: &SceneEditorState,
    session: &EditorAuthoringSession,
    selected: Option<&(usize, feathrise_scene_content::ScenePlacementRecord)>,
    wall: Option<(usize, &feathrise_scene_content::SceneBoundaryPath)>,
) -> bool {
    session.revision == target.author_revision
        && session.placement_structure_revision == target.structure_revision
        && editor.tool == EditorTool::Inspect
        && if target.boundary.is_some() {
            wall.is_some_and(|(index, current)| index == target.index && current.id == target.record.id)
        } else {
            selected.is_some_and(|(index, current)| *index == target.index && current == &target.record)
        }
        && session
            .draft
            .as_ref()
            .is_some_and(|draft| draft.scene_id == target.scene_id)
}

fn exit(state: &mut MeshEditState, world: &mut EditWorld) {
    world.restore(state);
    state.surface = default();
    state.scene_document = None;
    state.inspection = None;
    state.sculpt = default();
    state.sculpt_pending = None;
    state.symmetry_x = false; // 对称只属于当前建模会话，不传播给下一个对象或标签。
    state.proportional = default();
    state.pending_entry = None;
    state.target = None;
    state.jobs.cancel();
    state.world_mesh = None;
    state.pivot = None;
    state.pending_selection = None;
    state.movement = None;
    state.waiting_pick = None;
    state.box_selection = None;
    state.hover = None;
    state.handle_hover = None;
    state.selected = MeshSelection::default();
    state.release_capture = true; // 返回对象模式的这次鼠标释放仍属于元素编辑。
}

fn cancel_move(state: &mut MeshEditState, world: &mut EditWorld) {
    world.restore(state);
    state.jobs.cancel();
    state.movement = None;
    state.release_capture = true;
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
                    movement.preview = draft;
                    movement.visual_mesh = None;
                    movement.result_selection = None;
                    movement.surface_ticket = 0;
                    return Ok(());
                }
            }
            (draft, mesh, visual, Some(selected), None)
        }
        Prepared::Motion { draft, mesh, visual, origin, selected } => (draft, mesh, visual, selected, origin),
        Prepared::NativeSource { .. } | Prepared::AuthorSource { .. }
            | Prepared::Selection { .. } | Prepared::SelectionGeometry(_) | Prepared::Texture(_) | Prepared::PaintSample(..)
            | Prepared::Checked(_) | Prepared::LoopSelection(..) | Prepared::Commit(..) | Prepared::MaterialNodes(..) => unreachable!("只有网格候选进入预览"),
    };
    if let Some(visual) = visual {
        let record = draft.scene()?;
        world.show_prepared(state, session, record, visual)?;
    }
    movement.preview = draft;
    movement.visual_mesh = Some(mesh);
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

fn refresh_topology(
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
            let plan = super::topology_ops::join_triangles::JoinPlan::build(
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
            (_, Some(plan)) => plan.native(&source_mesh, &source.primitives)?,
            (TopologyOperation::Subdivide(options), _) => super::topology_ops::subdivide_native(
                &source.primitives, &source_mesh, source.world, kind, &selected, options,
                source.morph_offsets.as_deref().map(Vec::as_slice))?,
            _ => unreachable!("只处理参数面板操作"),
        };
        let change = source.topology_change(result.primitives)?;
        let mut draft = MeshDraft::new(source, Some(change));
        let (mesh, visual) = prepare_preview(&mut draft, result.mesh)?;
        Ok(Prepared::Topology { draft, selected: result.selected, mesh, visual, join })
    };
    let TopologyOperation::Subdivide(options) = operation else {
        // 共边配对包含排序，始终使用原有单任务槽，连续滑动只等待最新角度。
        state.jobs.submit_async_cancellable(JobKind::Motion, move |cancel| async move { work(&cancel) });
        return "正在匹配选中的三角面，Esc 取消".into();
    };
    // 保守估计整网的最多新增点；小网格沿用原即时预览，超过旧同步预算走后台。
    let cuts = usize::from(options.cuts);
    let estimate = mesh.vertices.len().saturating_add(mesh.edges().len().saturating_mul(cuts))
        .saturating_add(mesh.faces().len().saturating_mul(cuts).saturating_mul(cuts));
    if state.surface_source().is_some() || estimate > IMMEDIATE_VERTICES {
        state.jobs.submit(JobKind::Subdivide, move || work(&AtomicBool::new(false)));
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
        let record = super::mesh_geometry::boundary_record(before, draft, &mesh)?;
        let (source, mesh) = super::native_source::NativeSource::from_boundary(&record)?;
        draft.boundary = Some(Arc::new(source));
        return Ok((mesh, Some(make_preview_mesh(&record)?)));
    }
    Ok((mesh, None))
}

impl MeshEditState {

    /// 首次提交和重做都等待真实节点认领，不能拿转换前的实体或画面继续编辑。
    fn bind_main_scene(&mut self, session: &EditorAuthoringSession, index: usize,
        selection: Option<SelectionTransfer>) -> bool {
        let Some((object, source, hash)) = main_scene_source(session, index) else { return false; };
        let Some(node) = source.node.as_ref().map(|node| node.index) else { return false; };
        let edits = session.draft.as_ref().expect("已采用场景网格").source_glb_edits.clone();
        let pending_commit = selection.map(|selection| PendingCommit {
            receipt: CommitReceipt::Scene { request: None, expected: edits.clone() }, selection,
        });
        self.target = Some(EditTarget::Native(NativeTarget {
            world: source.world, node, origin: NativeOrigin::Scene { object, source, edits, hash },
            root: Entity::PLACEHOLDER, entity: Entity::PLACEHOLDER, source: None, pending_commit,
        }));
        self.scene_document = None;
        self.world_mesh = None;
        self.pivot = None;
        true
    }

    /// 跨过首次修改的撤销边界时，编辑模式和选择属于同一对象，底层来源在配方与场景节点间切换。
    pub(in crate::authoring) fn reload_scene_history(
        &mut self, session: &EditorAuthoringSession, documents: Option<&crate::ui::asset_preview::DocumentState>,
        index: usize, previous: &feathrise_scene_content::ScenePlacementRecord, current: &feathrise_scene_content::ScenePlacementRecord,
    ) {
        let Some(draft) = &session.draft else { return; };
        if self.moving() || self.committing() || self.surface.paint.drawing()
            || previous.id != current.id || draft.placements.placements.get(index) != Some(current)
            || current.terrain_patch.is_some() || current.building_preset_id.is_some()
            || !self.edits_placement(&draft.scene_id, &current.id, None) { return; }
        let revision = match self.target.as_ref() {
            Some(EditTarget::Scene(target)) if target.index == index && target.record == *previous => target.author_revision,
            Some(EditTarget::Native(target)) => {
                let NativeOrigin::Scene { object, source, .. } = &target.origin else { return; };
                if source.path != previous.asset_path || source.path != draft.placements_path()
                    || !matches!(&object.key, crate::ui::scene_context_menu::SceneObjectKey::Placement { index: i, .. } if *i == index)
                { return; }
                object.revision
            }
            _ => return,
        };
        if revision.wrapping_add(1) != session.revision { return; }
        self.cancel_uv_drag();
        self.scene_document = None;
        self.inspection = None;
        self.pivot = None;
        self.hover = None;
        self.handle_hover = None;
        self.waiting_pick = None;
        let previous = self.world_mesh.take().map(|mesh| SelectionTransfer::Reload(mesh, self.kind, std::mem::take(&mut self.selected)));
        if !is_builtin_mesh(&current.asset_target) {
            self.bind_main_scene(session, index, previous);
            return;
        }
        self.target = Some(EditTarget::Scene(SceneTarget {
            scene_id: draft.scene_id.clone(), index, record: current.clone(), boundary: None, source: None,
            author_revision: session.revision, structure_revision: session.placement_structure_revision,
        }));
        if let Err(reason) = self.load_document(session, documents, previous) {
            self.jobs.submit(JobKind::Enter, move || Err(reason));
        }
    }
}

fn subdivision_status(options: SubdivisionOptions) -> String {
    format!("细分预览 · {} 切，Enter 确认，Esc 取消", options.cuts)
}

fn native_write_blocker(writes: Option<&FileWriteReservations>, origin: &NativeOrigin) -> Option<&'static str> {
    let writes = writes?;
    if writes.is_empty() && writes.blender_paths().next().is_none() { return None; }
    writes.write_blocker(&origin.file_path())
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

#[allow(clippy::too_many_arguments)]
pub(super) fn handle_input(
    In(frame): In<SessionFrame>,
    mut inputs: ParamSet<(MoveInputContext, ResMut<MeshEditState>)>,
    mut editor: ResMut<SceneEditorState>,
    mut session: ResMut<EditorAuthoringSession>,
    mut keyboard: ResMut<ButtonInput<KeyCode>>,
    key_events: Option<Res<bevy::ecs::message::Messages<bevy::input::keyboard::KeyboardInput>>>,
    pointer: feathrise_editor_ui::CanvasPointer,
    uv_pointer: super::uv_input::Pointer,
    viewport: Option<Res<SceneEditorViewportState>>,
    mode: Res<ViewportModeState>,
    mut owners: ParamSet<(MeshEditExternalOwners, NativeContext)>,
    batch: Option<Res<crate::authoring::placement_batch::PlacementBatchState>>,
    selection: Option<Res<crate::viewport::multi_select::PlacementSelectionSet>>,
    guard: Res<crate::resources::SceneEditorNumericScrubMouseGuard>,
    mut world: EditWorld,
    writes: Option<Res<FileWriteReservations>>,
) {
    // 公共对象上下文也只读编辑模式状态；先提取常量大小的身份/门，再取得状态写权，避免读写冲突。
    let mouse = &*pointer.buttons;
    let (external_owns_mouse, menu_or_navigation) = {
        let owners = owners.p0();
        (owners.shared.other_owns_mouse(), owners.shared.tree_owns_mouse() || owners.navigating())
    };
    let asset_host = frame.asset_host;
    let native_frame = frame.native.as_ref();
    let view = {
        let native = owners.p1();
        native.pointer.document_host().and_then(|viewport| native.pointer.document_input(viewport))
    };
    let entering_mesh = keyboard.just_pressed(KeyCode::Tab) || inputs.p1().request == Some(MeshEditAction::Toggle);
    let (
        document_ready,
        field_owns_input,
        color_input,
        layout_owns_mouse,
        window_focused,
        pointer_over_ui,
        snapping,
        selected,
        wall,
        dynamic_source,
        scene_selection,
        scene_placement,
        indexing_placement,
        save_pressed,
        save_key,
        history_pressed,
    ) = {
        let context = inputs.p0();
        let placement = viewport
            .as_deref()
            .and_then(|viewport| {
                selected_record(
                    &editor,
                    &session,
                    &context.browser,
                    &context.candidates,
                    viewport,
                )
            });
        let wall = crate::authoring::boundary::confirmed_path(&editor, &session, &context.candidates)
            .filter(|(_, wall)| wall.visible && (wall.surface.is_some() || wall.points.len() >= 2)
                && viewport.as_ref().is_some_and(|view| view.framed_scene_id == editor.selected_scene_id));
        // 静态表面的命中和属性快照可能尚在恢复。蒙皮、形态网格由已核对的树选区直接交给源文档。
        let dynamic_source = (!asset_host && entering_mesh).then(|| {
            let target = crate::ui::scene_source_glb::selected_source_object(&context.browser, &editor, &session)?;
            let node = context.browser.transform_source_node()?.node_index?;
            let index = context.browser.file_index(target.source_animation_path(&session)?)?.ok()?;
            index.needs_source_model(node).then_some(target)
        }).flatten();
        let selected = placement.filter(|(_, record)| is_builtin_mesh(&record.asset_target))
            .map(|(index, record)| (index, record.clone()));
        let scene_selection = context.browser.selection.clone();
        let scene_placement = context.browser.transform_placement_id().map(str::to_owned);
        let indexing_placement = !context.browser.placement_index_ready(session.placement_structure_revision);
        use feathrise_editor_core::EditorShortcutAction::{Redo, Save, Undo};
        let defaults = feathrise_editor_core::EditorKeyBindings::default();
        let bindings = context.preferences.as_ref().map_or(&defaults, |settings| &settings.editor_keybindings);
        let pressed = |action| bindings.pressed(action, &keyboard, key_events.as_deref());
        let save_pressed = pressed(Save);
        let save_key = bindings.get(Save).map(|binding| binding.key);
        let history_pressed = pressed(Undo) || pressed(Redo);
        let ready = if asset_host { context.asset_document_ready(&editor) } else { context.scene_document_ready(&editor) };
        let color_input = owners.p0().owns_color_input(context.numeric_field());
        (
            ready && !external_owns_mouse,
            context.field_owns_input() || color_input,
            color_input,
            context.layout_owns_mouse(),
            context.window_focused(),
            context.pointer_over_ui(),
            context.snap_settings(),
            selected,
            wall,
                dynamic_source,
            scene_selection,
            scene_placement,
            indexing_placement,
            save_pressed,
            save_key,
            history_pressed,
        )
    };
    let mut state = inputs.p1();
    state.placement_root = frame.placement_root;
    if let Some(textures) = owners.p1().textures.as_mut() {
        for picked in textures.read() { state.surface.collect_texture(picked); }
    }
    // 本网格的调色框只暂停工具。场景中改用其他输入框仍结束编辑，文档和选中对象也须继续有效。
    let context_ready = document_ready && (asset_host || !field_owns_input
        || color_input && state.surface_active() && !state.moving());
    #[cfg(feature = "validation")]
    let validation_move_key = keyboard.just_pressed(KeyCode::KeyG);
    #[cfg(feature = "validation")]
    if validation_move_key {
        state.validation_move_key_serial = state.validation_move_key_serial.wrapping_add(1);
        state.validation_move_key_context = "输入系统在可用性检查前返回".into();
    }
    #[cfg(feature = "validation")]
    let validation_pick_press = state.active() && mouse.just_pressed(MouseButton::Left);
    #[cfg(feature = "validation")]
    if validation_pick_press {
        state.validation_pick_press_serial = state.validation_pick_press_serial.wrapping_add(1);
        state.validation_pick_press_context = "输入系统在可用性检查前返回".into();
    }
    if !state.active() && !state.committing() {
        state.jobs.poll();
    }
    let release_was_captured = state.release_capture;
    if !mouse.any_pressed([MouseButton::Left, MouseButton::Right, MouseButton::Middle])
        && !mouse.any_just_released([MouseButton::Left, MouseButton::Right, MouseButton::Middle])
    {
        state.release_capture = false;
    }
    let mut request = state.request.take();
    state.hover = None;
    state.handle_hover = None;
    // 已确认的事务独立于视口和手势。先接管历史或报告失败，再执行退出、关闭或切换。
    let close_key = window_focused && state.active() && keyboard.just_pressed(KeyCode::F12);
    if close_key {
        if context_ready || editor.close_requested { editor.toggle_close_request(); }
        keyboard.clear_just_pressed(KeyCode::F12);
    }
    if state.committing() {
        let tab = window_focused && keyboard.just_pressed(KeyCode::Tab)
            && !keyboard.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight, KeyCode::AltLeft,
                KeyCode::AltRight, KeyCode::SuperLeft, KeyCode::SuperRight]);
        if tab { keyboard.clear_just_pressed(KeyCode::Tab); }
        let leave = tab || request == Some(MeshEditAction::Toggle);
        if window_focused && save_pressed && context_ready {
            let accepted = if !asset_host && state.scene_document.is_some() {
                editor.save_requested = true;
                true
            } else {
                native_frame.is_some_and(|frame| matches!(&frame.origin, NativeOrigin::Asset { document, .. }
                    if state.defer_file_command(document, crate::types::EditorAction::Save)))
            };
            if accepted && let Some(key) = save_key { keyboard.clear_just_pressed(key); }
        }
        owners.p1().advance_commit(&mut state, &mut world, &mut session, &mut editor, leave);
        return;
    }
    if close_key {
        exit(&mut state, &mut world);
        return;
    }
    if window_focused && state.pending_entry.is_some() && keyboard.just_pressed(KeyCode::F12) {
        state.pending_entry = None; // 关闭键仍留给编辑器，不让稍后重开时自动进入旧目标。
        return;
    }
    let main_scene_locked = writes.as_deref().zip(session.draft.as_ref()).is_some_and(|(writes, draft)|
        writes.blocks_main_scene(draft));
    let active_blocker = state.target.as_ref().and_then(|target| match target {
        EditTarget::Native(target) => native_write_blocker(writes.as_deref(), &target.origin),
        EditTarget::Scene(target) => (main_scene_locked && target.boundary.is_none()).then_some(BLENDER_FILE_BLOCKER),
    }).or_else(|| {
        let entry = state.pending_scene_entry()?;
        writes.as_deref()?.write_blocker(&feathrise_editor_core::workspace_asset_root().join(&entry.source.path))
    });
    if let Some(reason) = active_blocker {
        // 等待资源或后台手势期间也可能取得外部租约；统一恢复对象姿态并取消旧候选。
        exit(&mut state, &mut world);
        keyboard.clear_just_pressed(KeyCode::Tab);
        editor.status = reason.into();
        return;
    }
    if window_focused && asset_host && state.movement.is_some() && save_pressed && context_ready {
        cancel_move(&mut state, &mut world);
        editor.status = "已取消未确认的元素变换，继续保存此前确认的 GLB 修改".into();
        return; // 保存键留给文件工作区，不将临时候选写入草稿。
    }
    if window_focused
        && state.movement.is_some()
        && save_pressed
        && context_ready
        && !session.saving
        && !editor.save_requested
        && batch.as_ref().is_none_or(|batch| !batch.busy())
        && !asset_host
        && state.target.as_ref().is_some_and(|target| match target {
            EditTarget::Scene(target) => target_is_current(target, &editor, &session, selected.as_ref(), wall),
            EditTarget::Native(target) => native_frame.is_some_and(|frame| frame.matches_target(target)),
        })
    {
        cancel_move(&mut state, &mut world);
        editor.save_requested = true;
        if let Some(key) = save_key {
            keyboard.clear_just_pressed(key);
        }
        editor.status = "已取消未确认的元素变换，正在保存此前确认的场景修改".into();
        return; // 复用已有保存请求，不把临时幽灵写入磁盘；释放帧的鼠标门不能吞掉已配置的保存键。
    }
    if window_focused && !asset_host && state.movement.is_some() && save_pressed
        && matches!(state.target.as_ref(), Some(EditTarget::Native(target))
            if matches!(&target.origin, NativeOrigin::Scene { .. }))
    {
        // 来源失效或保存暂不可用时也先撤掉候选；按键交回原保存系统处理。
        exit(&mut state, &mut world);
        editor.status = "已取消未确认的元素变换".into();
        return;
    }
    if !state.active() && guard.blocked() {
        return; // 数字捕获在松键帧已清空，公共门仍持有该次释放；只拦新会话，不能用自身预览的门取消自己。
    }
    // MoveCamera 的投影已包含当前画布尺寸和 DPI，手势与异步结果只需核对这一份快照。
    let camera = view.map(|view| view.camera);
    let cursor = view.and_then(|view| pointer.position(view.cursor));
    let pointer_over_viewport = view.is_some_and(|view| view.hovered) && !pointer_over_ui
        && cursor.is_some_and(|p| p.abs().max_element() <= 0.5);
    let press_cursor = if state.active() && !pointer_over_ui && mouse.just_pressed(MouseButton::Left) && pointer.primary_active() {
        view.as_ref().and_then(|frame| pointer.start(frame.hovered, frame.cursor))
    } else { None };
    let document_available = context_ready
        && !session.saving
        && !editor.save_requested
        && (asset_host || batch.as_ref().is_none_or(|batch| !batch.busy()))
        && (asset_host || selection
            .as_ref()
            .is_none_or(|selection| selection.members.len() <= 1));
    let available = document_available && camera.is_some() && (asset_host || viewport.is_some());
    #[cfg(feature = "validation")]
    if validation_move_key {
        let frame = native_frame.map(|frame| (&frame.projection, frame.busy));
        let same_target = match (&state.target, native_frame) {
            (Some(EditTarget::Native(target)), Some(frame)) if !asset_host => Some(frame.matches_target(target)),
            _ => None,
        };
        state.validation_move_key_context = format!(
            "焦点 {window_focused}，上下文 {context_ready}，交互可用 {available}，编辑 {}，选区 {}，来源帧(投影,忙) {frame:?}，目标同版 {same_target:?}",
            state.active(), state.selected_count());
    }
    #[cfg(feature = "validation")]
    if validation_pick_press {
        let frame = native_frame.map(|frame| (&frame.projection, frame.busy));
        let same_target = match (&state.target, native_frame) {
            (Some(EditTarget::Native(target)), Some(frame)) if !asset_host => Some(frame.matches_target(target)),
            _ => None,
        };
        state.validation_pick_press_context = format!(
            "焦点 {window_focused}，上下文 {context_ready}，可用 {available}，画布 {pointer_over_viewport}，界面遮挡 {pointer_over_ui}，光标 {cursor:?}，释放占用 {release_was_captured}，类型 {:?}，选区 {}，来源帧(投影,忙) {frame:?}，目标同版 {same_target:?}",
            state.kind, state.selected_count());
    }
    let scene_selection_current = |target: &NativeTarget| match &target.origin {
        NativeOrigin::Scene { object, .. } => match &object.key {
            crate::ui::scene_context_menu::SceneObjectKey::Placement { mesh: Some(_), .. } =>
                scene_selection.as_ref().zip(session.draft.as_ref()).is_some_and(|(selection, draft)|
                    object.scene_id == draft.scene_id && target.origin.keeps_selection(selection, &draft.source_glb_edits, None)),
            crate::ui::scene_context_menu::SceneObjectKey::Placement { id, mesh: None, .. } =>
                scene_placement.as_ref() == Some(id),
            _ => false,
        },
        _ => false,
    };
    // 收放右栏或拖动分隔条只暂时占用鼠标。保留空闲网格的选区，仍核对文档、目标和模式。
    let pause_for_layout = layout_owns_mouse && !state.moving() && !state.surface.paint.drawing();
    // 保存冻结的是已确认草稿，保存期间不接受新手势，也不因磁盘基线换代丢掉选区。
    if state.active() && !asset_host && (session.saving || editor.save_requested)
        && context_ready && mode.mode == ViewportMode::Select {
        if state.movement.is_some() { cancel_move(&mut state, &mut world); }
        return;
    }
    // 原对象仍选中，结构索引在转换和撤销后异步换代。只等待相同修订的同一对象，期间不接收手势。
    if indexing_placement && !asset_host && context_ready && mode.mode == ViewportMode::Select
        && let Some(EditTarget::Scene(target)) = &state.target
        && target.boundary.is_none() && target.author_revision == session.revision
        && target.structure_revision == session.placement_structure_revision
        && scene_placement.as_ref() == Some(&target.record.id)
        && session.draft.as_ref().is_some_and(|d| d.scene_id == target.scene_id
            && d.placements.placements.get(target.index) == Some(&target.record))
    { return; }
    if state.active()
        && ((!available && !pause_for_layout)
            || mode.mode != ViewportMode::Select
            || !state.target.as_ref().is_some_and(|target| match target {
                EditTarget::Scene(target) => !asset_host && target_is_current(target, &editor, &session, selected.as_ref(), wall),
                EditTarget::Native(target) => if asset_host { frame.asset_target_current } else {
                    native_frame.is_some_and(|frame| frame.node == target.node && target.origin.same_target(&frame.origin))
                        // 撤销首次表面修改后已是内置对象，同名选择不能再替代原生来源票据。
                        || native_frame.is_none() && selected.is_none() && scene_selection_current(target)
                },
            }))
    {
        exit(&mut state, &mut world);
        editor.status = "点边面编辑已结束；未确认的元素变换已取消".into();
        return;
    }
    // 只打开了配方而尚未改形时，保存其他内容也会重建主文件基线。旧文档不能承接下一笔修改。
    if matches!(state.target, Some(EditTarget::Scene(_)))
        && state.scene_document.as_ref().is_some_and(|doc| !doc.input.current(&session)) {
        let previous = state.world_mesh.take().map(|mesh| SelectionTransfer::Reload(mesh, state.kind, state.selected.clone()));
        state.scene_document = None;
        if let Err(reason) = state.load_document(&session, owners.p1().documents.as_deref(), previous) {
            exit(&mut state, &mut world);
            editor.status = reason;
        }
        return;
    }
    // 树菜单可直接操作当前网格。与相机导航一样只暂借输入，外部文件菜单和真正的目标失效仍由上面处理。
    let input_borrowed = menu_or_navigation || field_owns_input;
    if !window_focused || pause_for_layout || input_borrowed || save_pressed || history_pressed {
        state.cancel_uv_drag();
    }
    if !window_focused {
        state.surface.paint.cancel();
        if state.waiting_pick.take().is_some() {
            state.release_capture = true;
            editor.status = "窗口失焦，已取消等待中的元素选择".into();
        }
        // 系统切窗只暂停网格输入，保留编辑目标、元素模式和已确认选区。
        // 先撤销预览，再丢掉失焦时产生的释放和确认，避免回到窗口后采用旧手势。
        keyboard.clear_just_pressed(KeyCode::Tab);
        if state.movement.is_some() {
            cancel_move(&mut state, &mut world);
            editor.status = "窗口失焦，已取消未确认的元素变换".into();
        } else if state.jobs.waiting() == Some(JobKind::SelectionGeometry) {
            state.cancel_selection();
            state.release_capture = true;
            editor.status = "窗口失焦，已取消等待中的选区操作".into();
        } else if state.boxing() || state.jobs.waiting() == Some(JobKind::BoxSelection) {
            if let Some(selection) = state.box_selection.take() {
                state.selected = selection.before;
            }
            state.jobs.cancel();
            state.release_capture = true;
            editor.status = "已取消框选，保留原选择".into();
        }
        return;
    }
    if pause_for_layout || (input_borrowed && !state.moving()) { return; }
    let modified = keyboard.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight,
        KeyCode::AltLeft, KeyCode::AltRight, KeyCode::SuperLeft, KeyCode::SuperRight]);
    let toggle = request == Some(MeshEditAction::Toggle) || keyboard.just_pressed(KeyCode::Tab) && !modified;
    if let Some((entry, requested_mode)) = state.pending_entry.as_mut() {
        let current = mode.mode == *requested_mode && frame.matches_entry(entry, scene_selection.as_ref(),
            scene_placement.as_deref(), &editor, &session);
        if toggle || keyboard.just_pressed(KeyCode::Escape) {
            state.pending_entry = None;
            keyboard.clear_just_pressed(KeyCode::Tab);
            keyboard.clear_just_pressed(KeyCode::Escape);
            editor.status = "已取消进入网格编辑".into();
            return;
        }
        if !current { state.pending_entry = None; }
    }
    let resume_entry = state.pending_entry.is_some();
    let opening = !state.active() && (toggle || resume_entry);
    let native_entry = asset_host || resume_entry || (selected.is_none() && wall.is_none()
        && dynamic_source.is_none() && native_frame.is_some());
    if opening && (document_available || resume_entry) {
        keyboard.clear_just_pressed(KeyCode::Tab);
        if release_was_captured || mouse.any_pressed([MouseButton::Right, MouseButton::Middle]) { return; }
        // 新请求与等待中的请求核对同一份画面。树已就绪而相机尚未生成时也保留目标。
        if native_entry {
            if let Some(Projection::Failed(reason)) = native_frame.map(|frame| &frame.projection) {
                state.pending_entry = None;
                editor.status = format!("无法进入网格编辑：{reason}");
                return;
            }
            if !available || native_frame.is_none_or(|frame| !frame.ready() || (resume_entry && frame.busy)) {
                if !resume_entry { state.pending_entry = frame.deferred_source().map(|source| (source, mode.mode)); }
                editor.status = if state.pending_entry.is_some() { WAIT_ENTRY }
                    else { "请先在 GLB 场景树或画布中选择网格节点" }.into();
                return;
            }
        }
    }
    if !available {
        state.waiting_pick = None; // 视口或作者上下文消失后不能复活旧点击。
        return;
    }
    if state.active() && toggle {
        keyboard.clear_just_pressed(KeyCode::Tab);
        exit(&mut state, &mut world);
        editor.status = "对象模式：已保留确认的网格编辑".into();
        return;
    }
    if state.active() && !state.moving() && (save_pressed || history_pressed) { return; }
    let requested_kind = match request {
        Some(MeshEditAction::Kind(kind)) => Some(kind),
        _ if !modified && keyboard.just_pressed(KeyCode::Digit1) => Some(MeshElementKind::Vertex),
        _ if !modified && keyboard.just_pressed(KeyCode::Digit2) => Some(MeshElementKind::Edge),
        _ if !modified && keyboard.just_pressed(KeyCode::Digit3) => Some(MeshElementKind::Face),
        _ => None,
    };
    let select_all = request == Some(MeshEditAction::SelectAll) || !modified && keyboard.just_pressed(KeyCode::KeyA);
    let tool_change = match request { Some(MeshEditAction::Tool(tool)) => Some(tool), _ => None };
    let changing_selection = requested_kind.is_some_and(|kind| kind != state.kind) || select_all || tool_change.is_some();
    let change_selection = |state: &mut MeshEditState, mesh: &Arc<WorldMesh>| {
        state.change_selection(mesh, requested_kind.unwrap_or(state.kind), select_all);
        if let Some(tool) = tool_change.filter(|tool| state.supports_tool(*tool)) { state.tool = tool; }
    };
    let mut requested_transform = [
        (MeshEditAction::Rotate, KeyCode::KeyR, ViewportMode::Rotate),
        (MeshEditAction::Move, KeyCode::KeyG, ViewportMode::Move),
        (MeshEditAction::Scale, KeyCode::KeyS, ViewportMode::Scale),
    ].into_iter().find_map(|(action, key, mode)|
        (request == Some(action) || !modified && keyboard.just_pressed(key)).then_some(mode));
    if let Some(pick) = state.waiting_pick.take() {
        let current = native_frame.is_some_and(|frame| state.matches_frame(frame))
            && state.kind == pick.kind && state.tool == pick.tool && state.selected.same_snapshot(&pick.original)
            && state.world_mesh.as_ref().is_some_and(|mesh| Arc::ptr_eq(mesh, &pick.mesh))
            && camera == Some(pick.camera);
        let cancel = keyboard.just_pressed(KeyCode::Escape) || request == Some(MeshEditAction::Cancel)
            || mouse.just_pressed(MouseButton::Right) || mouse.just_pressed(MouseButton::Middle);
        if !current || cancel || changing_selection {
            state.cancel_selection();
        }
        if !current && requested_transform.is_some() {
            // 失效的点击和紧跟它的变换一起作废，不能退回上一组选区。
            editor.status = "选区或视口已变化，已取消等待中的元素变换".into();
            return;
        }
        if current && cancel {
            keyboard.clear_just_pressed(KeyCode::Escape);
            state.release_capture = true;
            editor.status = "已取消等待中的元素选择".into();
            return;
        }
        if current && changing_selection {
            change_selection(&mut state, &pick.mesh);
            state.release_capture = true;
            editor.status = "已取消等待中的元素选择并切换工具或选区".into();
            return;
        }
        if current {
            if native_frame.is_some_and(|frame| frame.ready() && !frame.busy) {
                pick.apply(&mut state);
            } else if native_frame.is_some_and(|frame| frame.waiting() && !frame.busy) {
                state.waiting_pick = Some(pick);
            }
        }
    }
    let mut starting_while_waiting = false;
    let mut pointer_while_waiting = false;
    if let (Some(EditTarget::Native(target)), Some(frame)) = (&state.target, native_frame) {
        // 先交接新版本，未完成画面核验前不接受旧网格的输入。
        if !frame.matches_target(target) && (!asset_host || frame.projection != Projection::Canvas) {
            let pending = target.pending_commit.as_ref().filter(|commit| commit.matches_frame(frame))
                .map(|commit| commit.selection.clone());
            if state.moving() { cancel_move(&mut state, &mut world); }
            state.cancel_uv_drag();
            state.scene_document = None;
            let previous = pending.or(state.world_mesh.take().map(|mesh|
                SelectionTransfer::Reload(mesh, state.kind, state.selected.clone())));
            let target = match state.target.as_mut() {
                Some(EditTarget::Native(target)) => target,
                _ => unreachable!(),
            };
            target.origin = frame.origin.clone();
            target.root = frame.root;
            target.entity = frame.entity;
            target.world = frame.world;
            target.pending_commit = None;
            target.source = None;
            match state.load_document(&session, owners.p1().documents.as_deref(), previous) {
                Ok(()) => editor.status = "正在同步 GLB 草稿和网格选择".into(),
                Err(reason) => { exit(&mut state, &mut world); editor.status = reason; }
            }
            return;
        }
    }
    if let Some(frame) = native_frame.filter(|_| state.active()) {
        // 同版来源仅等待事件冲刷时保留真实按键和指针起点；确认前不发布未核验的结果。
        let requested_pointer = request.is_none() && press_cursor.is_some() && !release_was_captured
            && !mouse.any_pressed([MouseButton::Right, MouseButton::Middle]);
        starting_while_waiting = frame.waiting() && !frame.busy
            && state.matches_frame(frame) && state.world_mesh.is_some()
            && state.movement.is_none() && !state.boxing()
            && (requested_transform.is_some() || requested_pointer
                || state.pending_selection.as_ref().is_some_and(|pending| pending.transform.is_some()))
            && !keyboard.just_pressed(KeyCode::Escape) && request != Some(MeshEditAction::Cancel)
            && !mouse.just_pressed(MouseButton::Right) && !mouse.just_pressed(MouseButton::Middle);
        pointer_while_waiting = starting_while_waiting && requested_pointer;
        let waiting_gesture = frame.waiting() && (state.movement.is_some() || starting_while_waiting);
        if !frame.ready() && !waiting_gesture {
            // 进入阶段的后台网格读取不能被就绪门取消；换代后先认领新目标，再等待显示票据。
            if state.movement.is_some() { cancel_move(&mut state, &mut world); }
            if let Some(selection) = state.box_selection.take() { state.selected = selection.before; }
            if state.jobs.waiting() == Some(JobKind::BoxSelection) { state.jobs.cancel(); }
            if matches!(frame.projection, Projection::Failed(_)) || keyboard.just_pressed(KeyCode::Escape)
                || mouse.any_just_pressed([MouseButton::Middle, MouseButton::Right]) || request == Some(MeshEditAction::Cancel) {
                state.cancel_selection();
            }
            if matches!(frame.projection, Projection::Failed(_)) {
                state.waiting_pick = None;
                state.cancel_uv_drag();
                state.surface.paint.cancel();
            }
            editor.status = frame.projection.message().into();
            return;
        }
        if frame.ready() && state.world_mesh.is_some()
            && matches!(editor.status.as_str(), WAIT_CANVAS | WAIT_NODE)
        {
            editor.status = EDIT_HINT.into();
        }
    }
    if native_frame.is_none() && (matches!(state.target, Some(EditTarget::Native(_)))
        || state.scene_document.is_some() && matches!(state.target, Some(EditTarget::Scene(_)))) {
        if state.moving() && state.jobs.waiting() != Some(JobKind::Enter) { cancel_move(&mut state, &mut world); }
        editor.status = WAIT_NODE.into();
        return;
    }
    let camera = camera.expect("已检查相机");
    if opening {
        if selected.is_none() && wall.is_none() && let Some(target) = dynamic_source {
            state.pending_entry = None;
            if target.hidden || target.locked || !target.current(&editor, &session) {
                editor.status = "GLB 目标已变化、隐藏或锁定".into();
            } else if let Some(messages) = owners.p1().source_mesh.as_mut() {
                messages.write(crate::ui::asset_preview::animation::OpenSourceMesh(target));
            }
            return;
        }
        let target = if native_entry {
            let frame = native_frame.expect("进入请求已核对目标和画面");
            state.pending_entry = None;
            if let Some(reason) = native_write_blocker(writes.as_deref(), &frame.origin) {
                editor.status = reason.into();
                return;
            }
            if frame.busy || matches!(&frame.origin, NativeOrigin::Asset { document, .. } if document.read_only) {
                editor.status = "GLB 正在处理其他操作或为只读状态，暂不能编辑网格".into();
                return;
            }
            if asset_host && let Some(animation) = owners.p1().animation.as_deref_mut() {
                animation.stop_rig_preview();
                animation.playing = false;
            }
            EditTarget::Native(NativeTarget {
                origin: frame.origin.clone(), root: frame.root, node: frame.node, entity: frame.entity,
                world: frame.world, source: None, pending_commit: None,
            })
        } else {
            let (index, record, boundary) = if let Some((index, path)) = wall {
                let record = crate::authoring::boundary::mesh_record(path, path.surface.clone());
                (index, record, Some(Arc::new(path.clone())))
            } else if let Some((index, record)) = selected {
                if main_scene_locked {
                    editor.status = BLENDER_FILE_BLOCKER.into();
                    return;
                }
                if record.terrain_patch.is_some() || record.building_preset_id.is_some() {
                    editor.status = "该对象使用独立的作者工具".into();
                    return;
                }
                (index, record, None)
            } else {
                editor.status = "请先选择支持点边面编辑的对象".into();
                return;
            };
            EditTarget::Scene(SceneTarget {
                scene_id: session.draft.as_ref().expect("选择来自当前草稿").scene_id.clone(),
                index, author_revision: session.revision, structure_revision: session.placement_structure_revision,
                record, source: None, boundary,
            })
        };
        state.begin(target, &mut owners.p1(), &session, &mut editor, &mut world);
        return;
    }
    if !state.active() {
        return;
    }
    if let Err(reason) = state.start_picked_texture(owners.p1().documents.as_deref()) { editor.status = reason; }
    if state.jobs.waiting() != Some(JobKind::SelectionGeometry) {
        state.pending_selection = None;
    }
    let mut ready = state.jobs.poll();
    if state.world_mesh.is_none() {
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
                match state.target.as_mut() {
                    Some(EditTarget::Scene(target)) if scene.as_ref().is_some_and(|d| d.input.current(&session)) => {
                        target.source = Some(source);
                        state.scene_document = scene;
                    }
                    Some(EditTarget::Native(target)) if scene.as_ref().is_none_or(|s| s.input.current(&session))
                        && source.origin.same_version(&target.origin) && source.world == target.world => {
                        target.source = Some(source);
                        state.scene_document = scene;
                    }
                    _ => {
                        exit(&mut state, &mut world);
                        editor.status = "网格读取期间来源已变化".into();
                        return;
                    }
                }
                let kind = kind.unwrap_or(state.kind);
                state.set_elements(kind, selected);
                state.world_mesh = Some(mesh);
                editor.status = if state.stale_modifiers() { "修改器配方与几何不符，已保留当前网格，可用「保留结果」清除失效配方" }
                    else if state.evaluated() { "当前显示修改器结果，点「编辑基础」继续改形" }
                    else if stale_topology { "部分多边面或 UV 接缝与模型不符，已忽略失效记录" }
                    else { EDIT_HINT }.into();
            }
            Some((JobKind::Enter, Err(error))) => {
                exit(&mut state, &mut world);
                editor.status = format!("无法进入网格编辑：{error}");
            }
            _ => {}
        }

        return;
    }
    let mesh = Arc::clone(state.world_mesh.as_ref().expect("网格已准备"));
    let escape = keyboard.just_pressed(KeyCode::Escape)
        || (state.moving() && mouse.just_pressed(MouseButton::Right))
        || request == Some(MeshEditAction::Cancel);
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
    let mut resumed_transform = None;
    if state.jobs.waiting() == Some(JobKind::SelectionGeometry) || matches!(ready, Some((JobKind::SelectionGeometry, _))) {
        // 在等待期间换模式、换工具或重新点选，都以最后一次请求为准，旧任务结清前仍占原席位。
        let new_pick = press_cursor.is_some() && !release_was_captured
            && state.pending_selection.as_ref().is_none_or(|pending| pending.transform.is_none());
        let cancel = escape || mouse.any_just_pressed([MouseButton::Middle, MouseButton::Right]);
        if cancel || changing_selection || new_pick {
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
            if uv && requested_transform == Some(ViewportMode::Move) {
                request = Some(MeshEditAction::Surface(MeshSurfaceAction::Uv(UvAction::Mode(UvMode::Move))));
                keyboard.clear_just_pressed(KeyCode::KeyG);
            }
            if let Some(mode) = requested_transform.filter(|_| !uv) {
                pending.transform = Some(SelectionTransform::new(mode, camera, viewport_cursor));
                pending.action = None;
            }
            if let Some(start) = &mut pending.transform {
                if start.camera != camera {
                    state.cancel_selection();
                    editor.status = "视口已变化，已取消等待中的变换".into();
                    return;
                }
                capture_deferred_input(&mut keyboard, &mut start.constraint, &mut start.confirmation,
                    viewport_cursor, request == Some(MeshEditAction::Confirm)
                        || mouse.just_pressed(MouseButton::Left) && pointer_over_viewport && !release_was_captured);
            } else if let Some(next) = request.or(topology_shortcut.filter(|_| !uv)) {
                pending.action = Some(next);
            }
            let Some((_, result)) = ready.take() else { return; };
            match state.finish_selection(&mesh, result) {
                Ok(done) => {
                    request = done.action;
                    resumed_transform = done.transform;
                    requested_transform = resumed_transform.map(|start| start.mode);
                    editor.status = if uv && state.surface.view.mode == UvMode::Edge {
                        format!("已选 {} 条 UV 边", state.surface.view.edges.len())
                    } else { format!("已选 {} {}", state.selected_count(), state.kind.label()) };
                }
                Err(error) => { editor.status = error; return; }
            }
        }
    }
    if state.jobs.waiting() == Some(JobKind::Analyze) || matches!(ready, Some((JobKind::Analyze, _))) {
        if escape {
            state.jobs.cancel();
            keyboard.clear_just_pressed(KeyCode::Escape);
            editor.status = "已取消网格分析，保留原选择".into();
        } else if let Some((_, result)) = ready {
            editor.status = result.and_then(|r| state.accept_analysis(r)).unwrap_or_else(|e| e);
        }
        return;
    }
    if state.jobs.waiting() == Some(JobKind::Texture) || matches!(ready, Some((JobKind::Texture, _))) {
        if escape {
            state.jobs.cancel();
            keyboard.clear_just_pressed(KeyCode::Escape);
            world.restore(&mut state);
            editor.status = "已取消网格任务".into();
        } else if let Some((_, result)) = ready {
            world.restore(&mut state);
            let mut native = owners.p1();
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
                state.surface_action(MeshSurfaceAction::Texture, Some(bytes), &session, native.documents.as_deref(),
                    native.animation.as_deref_mut(), None).map(String::from)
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
        if let Some(status) = state.update_box(camera, &pointer, &mut keyboard, request,
            press_cursor, cursor.filter(|_| pointer_over_viewport)) {
            editor.status = status;
        }
        return;
    }
    if state.movement.is_some() {
        if escape || keyboard.just_pressed(KeyCode::Tab) {
            cancel_move(&mut state, &mut world);
            keyboard.clear_just_pressed(KeyCode::Escape);
            keyboard.clear_just_pressed(KeyCode::Tab);
            editor.status = "已取消元素变换，恢复原网格".into();
            return;
        }
        let mut movement = state.movement.take().expect("移动状态已检查");
        let current_camera = movement.camera == camera;
        if !current_camera || mouse.pressed(MouseButton::Middle) {
            world.restore(&mut state);
            state.jobs.cancel();
            state.release_capture = true;
            editor.status = "视口或导航状态变化，已取消元素变换".into();
            return;
        }
        if movement.dragging && !movement.confirm_pending && movement.confirmation.is_none()
            && (!pointer.primary_active()
                || (mouse.just_released(MouseButton::Left) && !pointer_over_viewport))
        {
            world.restore(&mut state);
            state.jobs.cancel();
            state.release_capture = true;
            editor.status = "手柄在视口外释放，已取消元素变换".into();
            return;
        }
        if let Some(waiting) = movement.waiting_source.take() {
            let same_target = native_frame.is_some_and(|frame| state.matches_frame(frame));
            let original = waiting.pick.as_ref().map_or(&movement.selected_elements, |pick| &pick.original);
            let selection_changed = state.kind != waiting.kind || state.tool != waiting.tool
                || !state.selected.same_snapshot(original) || !Arc::ptr_eq(&mesh, &waiting.mesh);
            if !same_target || selection_changed || changing_selection {
                world.restore(&mut state);
                state.jobs.cancel();
                // 切换是新的用户请求：取消旧意图后仍沿用公共选区转换和工具能力。
                if same_target { change_selection(&mut state, &mesh); }
                state.release_capture = true;
                editor.status = "来源、选区或工具已变化，已取消等待中的元素变换".into();
                return;
            }
            if native_frame.is_some_and(|frame| frame.waiting()) {
                let confirm = request == Some(MeshEditAction::Confirm)
                    || pointer_over_viewport && if movement.dragging {
                        mouse.just_released(MouseButton::Left)
                    } else { mouse.just_pressed(MouseButton::Left) };
                capture_deferred_input(&mut keyboard, &mut movement.constraint, &mut movement.confirmation,
                    viewport_cursor, confirm);
                movement.waiting_source = Some(waiting);
                state.movement = Some(movement);
                editor.status = "正在等待网格资源校验，再开始元素变换，Esc 取消".into();
                return;
            }
            if let Some(pick) = waiting.pick { pick.apply(&mut state); }
        }
        let deferred_confirmation = movement.confirmation.take();
        update_axis(&mut keyboard, &mut movement.constraint,
            deferred_confirmation.is_none() && !movement.confirm_pending && movement.topology.is_none());
        let parameter_preview = matches!(movement.topology, Some(TopologyOperation::Subdivide(_) | TopologyOperation::JoinTriangles(_)));
        let sculpting = matches!(movement.topology, Some(TopologyOperation::Sculpt(_)));
        let fixed_shape = matches!(movement.topology, Some(TopologyOperation::Shape(edit)) if edit != ShapeEdit::MergeByDistance);
        if let Some((_, result)) = ready {
            match apply_preview(result, &mut movement, &mut state, &mut world, &session) {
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
                    world.restore(&mut state);
                    state.release_capture = true;
                    editor.status = format!("{}未执行，{error}", super::operation_preview::operation_label(&movement));
                    return;
                }
                Err(error) => {
                    if matches!(movement.topology, Some(TopologyOperation::Slide | TopologyOperation::Shape(ShapeEdit::MergeByDistance))) {
                        // 微调失败时旧结果已不对应当前参数，退回初态再允许作者继续调节。
                        world.restore(&mut state);
                        movement.preview = movement.before.clone();
                        movement.visual_mesh = None;
                        movement.result_selection = None;
                        movement.surface_ticket = 0;
                    }
                    editor.status = format!("{}预览无效：{error}", super::operation_preview::operation_label(&movement));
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
                editor.status = refresh_topology(&mut movement, TopologyOperation::Subdivide(next), &mesh, &mut state, &mut world, &session);
            }
        } else if let Some(TopologyOperation::JoinTriangles(preview)) = movement.topology {
            if !movement.confirm_pending && let Some(MeshEditAction::JoinAngle(degrees)) = request
                && degrees <= 180 && degrees != preview.degrees
            {
                let operation = TopologyOperation::JoinTriangles(QuadPreview { degrees, counts: None });
                editor.status = refresh_topology(&mut movement, operation, &mesh, &mut state, &mut world, &session);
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
                    let (mut draft, prepared) = super::operation_preview::pointer_preview(&frozen, &source, kind, cursor, control, cancel)?;
                    let (mesh, selected) = match prepared {
                        Some((mesh, selected)) => (mesh, Some(selected)),
                        None => {
                            let mesh = Arc::new(draft.source.preview_mesh(draft.change.as_ref())?);
                            if sculpting || sliding {
                                super::sculpt::validate_displacement(&source, &mesh)?;
                            }
                            (mesh, None)
                        }
                    };
                    let (mesh, visual) = prepare_preview(&mut draft, mesh)?;
                    let origin = (frozen.tool == MeshEditTool::Move).then(|| {
                        selection_center(&mesh.vertices, &frozen.selected_vertices)
                    }).flatten();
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
                    state.jobs.submit_async_cancellable(JobKind::Motion, move |cancel| async move { work(&cancel) });
                    editor.status = format!("正在计算{}预览", super::operation_preview::operation_label(&movement));
                } else {
                    // 同步落点也要换票，否则下一帧可能复用上一位置的表面回执。
                    state.jobs.cancel();
                    #[cfg(feature = "validation")]
                    let started = std::time::Instant::now();
                    if let Err(error) = apply_preview(work(&AtomicBool::new(false)), &mut movement, &mut state, &mut world, &session) {
                        editor.status = format!("{}预览无效：{error}", super::operation_preview::operation_label(&movement));
                    }
                    #[cfg(feature = "validation")]
                    { state.validation_motion_time = started.elapsed(); }
                }
            }
        }
        let confirm = deferred_confirmation.is_some() || movement.confirm_pending || keyboard.just_pressed(KeyCode::Enter)
            || request == Some(MeshEditAction::Confirm)
            || (pointer_over_viewport
                && if movement.dragging {
                    mouse.just_released(MouseButton::Left)
                } else {
                    mouse.just_pressed(MouseButton::Left)
                });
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
                if !parameter_preview {
                    // 先等松手位置算完。仍在计算时不能提前确认上一次预览。
                    movement.confirm_pending = true;
                }
                state.movement = Some(movement);
                return;
            }
            // valid 只描述最新落点。手柄越过几何边界时，画面仍停在本次拖动最后成功的
            // preview、visual_mesh 和 surface_ticket。沿用整组结果，继续核对显示和来源再提交一次。
            let keep_preview = !movement.valid && movement.dragging && movement.topology.is_none()
                && movement.visual_mesh.is_some();
            if !movement.valid && !keep_preview {
                if movement.dragging {
                    world.restore(&mut state);
                    state.release_capture = true;
                    if !sculpting { editor.status = "没有有效的变换位置，网格未改变".into(); }
                    return;
                }
                if !parameter_preview {
                    editor.status = "当前几何无效，不能确认；请继续移动或 Esc 取消".into();
                }
                movement.confirm_pending = false; // 无效落点必须允许继续调整，不能被等待态永久锁住。
                state.movement = Some(movement);
                return;
            }
            use feathrise_editor_animation_model::media::ModelGestureStatus;
            let native_target = match state.target.as_ref() {
                Some(EditTarget::Native(target)) => Some(target),
                _ => None,
            };
            // 两种来源只负责取得各自的显示票据，确认、无变化和失败共用同一条交互流程。
            let status = if let Some(candidate) = state.surface_candidate_for(&movement) {
                Some(owners.p1().preview.as_deref().and_then(|preview|
                    crate::ui::asset_preview::surface_projection::confirmed_gesture(preview, &candidate)))
            } else if let Some(candidate) = native_target.and_then(|target|
                super::native_source::scene_surface_candidate(target, &movement, state.scene_document.as_deref()?)) {
                Some(owners.p1().scene_projection.as_deref().and_then(|projection|
                    projection.gesture_status(&candidate.entry, candidate.input.ticket)))
            } else { None };
            if let Some(status) = status {
                match status {
                    Some(ModelGestureStatus::Visible) => {}
                    Some(ModelGestureStatus::Unchanged) => {
                        // 真正没有数据变化时直接结束，保留原选区与撤销链。
                        movement.preview = movement.before.clone();
                        movement.result_selection = None;
                    }
                    Some(ModelGestureStatus::Failed(error)) => {
                        editor.status = format!("GLB 表面预览失败：{error}");
                        movement.confirm_pending = false;
                        state.movement = Some(movement);
                        return;
                    }
                    _ => {
                        // 未取得与来源及手势同版的可见回执前，不能提交源草稿。
                        movement.confirm_pending = true;
                        state.movement = Some(movement);
                        editor.status = "正在显示 GLB 表面预览".into();
                        return;
                    }
                }
            }
            let result = owners.p1().confirm_movement(&mut state, &mut world, &mut session,
                &mut editor, &mut movement, &mesh);
            world.restore(&mut state);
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
                            super::operation_preview::operation_label(&movement)
                        )
                    } else {
                        "元素位置未改变".into()
                    };
                }
                Err(error) => editor.status = format!("未采用元素变换：{error}"),
            }
        } else {
            if sculpting && movement.valid {
                editor.status = "雕刻中，松开确认整笔，Esc 取消".into();
            } else if movement.valid && movement.topology.is_some() && !parameter_preview && state.jobs.waiting().is_none() {
                let mut message = super::operation_preview::operation_label(&movement).to_owned();
                if matches!(movement.topology, Some(TopologyOperation::Shape(ShapeEdit::MergeByDistance)))
                    && let Some((cursor, control, _)) = movement.last_input
                    && let Ok(distance) = super::operation_preview::merge_distance(&movement, cursor, control)
                {
                    message.push_str(&format!(" · {distance:.6} 米"));
                    if movement.parameter.is_none() { message.push_str("，左右移动调节"); }
                }
                editor.status = format!("{message} · 左键/Enter 确认，Esc 取消");
            } else if movement.valid && !parameter_preview && state.jobs.waiting().is_none() {
                editor.status = format!(
                    "正在{} · {}；XYZ 约束，{}，Esc/右键取消",
                    super::operation_preview::operation_label(&movement),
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
        return;
    }
    if state.uv_input(&uv_pointer, &pointer, &mut keyboard, &mut request, modified, &mut editor.status) { return; }
    if escape && state.surface.paint.drawing() {
        state.surface.paint.cancel();
        state.release_capture = true;
        keyboard.clear_just_pressed(KeyCode::Escape);
        editor.status = "已取消本次笔触".into();
        return;
    }
    if escape {
        if state.sculpt.active.take().is_some() {
            keyboard.clear_just_pressed(KeyCode::Escape);
            state.release_capture = true;
            editor.status = "已退出雕刻，保留当前选区".into();
            return;
        }
        state.selected = MeshSelection::default();
        state.release_capture = true;
        keyboard.clear_just_pressed(KeyCode::Escape);
        editor.status = "已清除元素选择；Tab 返回对象模式".into();
        return;
    }
    if let Some(action @ (MeshEditAction::Surface(_) | MeshEditAction::Modifier(_))) = request {
        let mut native = owners.p1();

        if action == MeshEditAction::Surface(MeshSurfaceAction::Paint(super::PaintAction::Save)) && state.inline_surface() {
            editor.save_requested = true;
            editor.status = "正在保存场景及贴图".into();
            return;
        }
        editor.status = match action {
            MeshEditAction::Modifier(edit) => state.modifier_action(edit, &session, native.documents.as_deref()),
            MeshEditAction::Surface(edit) => state.surface_action(edit, None, &session, native.documents.as_deref(),
                native.animation.as_deref_mut(), native.files.as_deref_mut()).map(String::from),
            _ => unreachable!(),
        }.unwrap_or_else(|reason| reason);
        state.release_capture = true;
        return;
    }
    if let Some(action @ (MeshEditAction::Inspect | MeshEditAction::SelectIssue(_) | MeshEditAction::SelectLoop { .. })) = request {
        state.release_capture = true;
        state.sculpt.active = None;
        editor.status = match action {
            MeshEditAction::Inspect => state.inspect(mesh).into(),
            MeshEditAction::SelectIssue(issue) => state.locate_issue(issue).unwrap_or_else(|e| e),
            MeshEditAction::SelectLoop { ring } => {
                let seeds = state.selected.clone();
                state.select_loop(mesh, seeds, ring).into()
            }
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
        editor.status = state.sculpt.adjust(action);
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
        let native = owners.p1();
        let result = state.paint_pointer(mouse, press_cursor, cursor.filter(|_| pointer_over_viewport), camera,
            &session, native.documents.as_deref());
        match result {
            Ok(Some(message)) => editor.status = message.into(),
            Err(error) => editor.status = error,
            _ => {}
        }
        return;
    }
    if request == Some(MeshEditAction::BoxSelect)
        || (!modified && keyboard.just_pressed(KeyCode::KeyB))
    {
        state.begin_box(camera);
        editor.status = state.update_box(camera, &pointer, &mut keyboard, request,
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
        editor.status = state.proportional.adjust(action);
        return;
    }
    if request == Some(MeshEditAction::ToggleSymmetry) {
        state.symmetry_x = !state.symmetry_x;
        state.release_capture = true;
        editor.status = if state.symmetry_x { "已开启局部 X 对称，变换、挤出和雕刻同步对侧".into() }
            else { "已关闭局部 X 对称".into() };
        return;
    }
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
        Some(MeshEditAction::Shape(_) | MeshEditAction::Slide) => request,
        Some(MeshEditAction::Extrude) => Some(MeshEditAction::Extrude),
        Some(MeshEditAction::Inset) => Some(MeshEditAction::Inset),
        Some(MeshEditAction::Bevel) => Some(MeshEditAction::Bevel),
        Some(MeshEditAction::LoopCut) => Some(MeshEditAction::LoopCut),
        Some(MeshEditAction::Knife) => Some(MeshEditAction::Knife),
        Some(MeshEditAction::Subdivide) => Some(MeshEditAction::Subdivide),
        Some(MeshEditAction::JoinTriangles) => request,
        _ => topology_shortcut,
    };
    if let Some(action) = topology {
        if state.evaluated() {
            editor.status = "要修改网格，请先编辑基础或应用修改器".into();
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
                editor.status = "正在计算选区与支点，Esc 取消".into();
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
                match super::topology_ops::extrusion_normal_native(&source.primitives, &mesh, source.world, face,
                    source.morph_offsets.as_deref().map(Vec::as_slice)) {
                    Ok(normal) => TopologyOperation::Extrude { normal },
                    Err(error) => {
                        editor.status = error;
                        return;
                    }
                }
            }
            MeshEditAction::Extrude => {
                editor.status = "请在面模式选择要挤出的区域".into();
                return;
            }
            MeshEditAction::Inset => TopologyOperation::Inset,
            MeshEditAction::Shape(edit) => {
                if let Some(reason) = edit.unavailable(state.kind, state.selected_count()) {
                    editor.status = reason.into();
                    return;
                }
                TopologyOperation::Shape(edit)
            }
            MeshEditAction::Bevel => TopologyOperation::Bevel,
            MeshEditAction::LoopCut => TopologyOperation::LoopCut,
            MeshEditAction::Slide if state.kind == MeshElementKind::Edge && !state.selected.is_empty() => TopologyOperation::Slide,
            MeshEditAction::Slide => { editor.status = "请先选择要滑移的边环".into(); return; }
            MeshEditAction::Knife => TopologyOperation::Knife,
            MeshEditAction::Subdivide => TopologyOperation::Subdivide(SubdivisionOptions::default()),
            MeshEditAction::JoinTriangles if state.kind == MeshElementKind::Face && state.selected_count() >= 2 =>
                TopologyOperation::JoinTriangles(QuadPreview::default()),
            MeshEditAction::JoinTriangles => {
                editor.status = "请在面模式选择至少两个相邻三角面".into();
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
            selected_vertices: mask,
            selected_elements: state.selected.clone(),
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
            visual_mesh: None,
            visual_origin: None,
            result_selection: None,
            surface_ticket: 0,
            last_input: None,
            confirm_pending: false,
            confirmation: stroke.and(quick_release),
            waiting_source: None,
        };
        if matches!(operation, TopologyOperation::Subdivide(_) | TopologyOperation::JoinTriangles(_)) {
            editor.status = refresh_topology(&mut movement, operation, &mesh, &mut state, &mut world, &session);
            if !movement.valid && state.jobs.waiting().is_none() {
                state.release_capture = true;
                return;
            }
        } else if stroke.is_some() {
            editor.status = "雕刻中，松开确认整笔，Esc 取消".into();
        } else if matches!(operation, TopologyOperation::Slide) {
            editor.status = "左右移动调整滑移比例，Ctrl 按 10% 吸附，Enter 确认，Esc 取消".into();
        } else if let TopologyOperation::Shape(edit) = operation {
            editor.status = if edit == ShapeEdit::MergeByDistance {
                "移入视口并左右移动调节合并距离，Enter 确认，Esc 取消".into()
            } else { format!("{}预览，Enter 确认，Esc 取消", edit.label()) };
        } else {
            editor.status = format!(
                "{}预览：移动鼠标调整，左键/Enter确认，Esc取消",
                operation.label()
            );
        }
        state.movement = Some(movement);
        state.release_capture = true;
        return;
    }
    if changing_selection { change_selection(&mut state, &mesh); }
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
            capture_deferred_input(keys, &mut start.constraint, &mut start.confirmation, viewport_cursor, false);
            state.pending_selection.as_mut().expect("已派发选区计算").transform = Some(start);
        }
    };
    if state.jobs.waiting() == Some(JobKind::SelectionGeometry) {
        remember_transform(&mut state, requested_transform, &mut keyboard);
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
        && pointer_over_viewport && hit_cursor.is_some()
        && !mouse.any_pressed([MouseButton::Right, MouseButton::Middle])
    {
        state.hover = hit_cursor.and_then(|cursor| mesh.pick(state.kind, camera, cursor));
        if mouse.just_pressed(MouseButton::Left) && !release_was_captured {
            let hover = state.hover;
            if pointer_while_waiting {
                // 连续 Shift 点选累积到同一份拟选区，第一笔按下时的选区仍用于检查是否换代。
                let mut proposed = state.waiting_pick.take().map_or_else(|| state.selected.clone(), |pick| pick.proposed);
                proposed.pick(hover, shift);
                state.waiting_pick = Some(WaitingSourcePick {
                    mesh: Arc::clone(&mesh), original: state.selected.clone(), proposed,
                    kind: state.kind, tool: state.tool, camera,
                    #[cfg(feature = "validation")]
                    serial: state.validation_pick_press_serial,
                });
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
        remember_transform(&mut state, requested_tool, &mut keyboard);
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
            visual_mesh: None,
            visual_origin: None,
            result_selection: None,
            surface_ticket: 0,
            last_input: None,
            confirm_pending: false,
            confirmation,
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
