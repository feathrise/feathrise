//! 唯一编辑状态机：元素/框选、G/R/S与拓扑预览，完整身份核对后每笔只提交一次。

use feathrise_editor_mesh_model::{MeshOperations, MAX_SUBDIVISION_CUTS, SubdivisionCorner, SubdivisionOptions};
use super::{
    geometry::*,
    jobs::{CommitGuard, IMMEDIATE_VERTICES, JobKind, Prepared},
    native_source::{NativeOrigin, main_scene_source},
    preview::{EditWorld, make_preview_mesh},
    resources::MeshEditState,
    selection::{MeshSelection, SelectionTransfer},
    selection_geometry::SelectionTransform,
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
use crate::ui::mesh_display::{MeshDisplay, Projection};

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
mod entry;
mod active;
mod actions;
mod motion;
mod picking;
pub(super) use session::{sample, SessionFrame};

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
    commands: Option<ResMut<'w, Messages<crate::ui::asset_preview::documents::RequestDocumentCommand>>>,
    animation: Option<ResMut<'w, crate::ui::asset_preview::AnimationEditorState>>,
    documents: Option<Res<'w, crate::ui::asset_preview::DocumentState>>,
    animation_host: Option<Res<'w, feathrise_editor_animation_model::host::AnimationHost>>,
    display: MeshDisplay<'w>,
    requests: Option<ResMut<'w, Messages<crate::ui::scene_source_glb::SourceGlbRequest>>>,
    source_mesh: Option<ResMut<'w, Messages<crate::ui::asset_preview::animation::OpenSourceMesh>>>,
    files: Option<ResMut<'w, crate::ui::file_manager::FileManagerState>>,
    textures: Option<MessageReader<'w, 's, crate::ui::file_manager::PickedMeshTexture>>,
    receipts: Option<MessageReader<'w, 's, crate::ui::scene_source_glb::SourceGlbReceipt>>,
    editing: Option<ResMut<'w, crate::ui::scene_source_glb::Editing>>,
    scene_tabs: Option<ResMut<'w, crate::ui::scene_documents::SceneDocuments>>,
}

const WAIT_CANVAS: &str = "正在等待 GLB 画布与草稿同步";
const WAIT_ENTRY: &str = "正在准备网格，Tab 或 Esc 取消";
const WAIT_NODE: &str = "正在等待选中节点与 GLB 草稿同步，Esc 取消等待";
const INSTANCE_FAILED: &str = "网格实例不可用：";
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

fn scene_target(session: &EditorAuthoringSession, index: usize, record: feathrise_scene_content::ScenePlacementRecord,
    binding: SceneBinding) -> EditTarget {
    EditTarget::Scene(SceneTarget {
        scene_id: session.draft.as_ref().expect("选择来自当前草稿").scene_id.clone(),
        index, author_revision: session.revision, structure_revision: session.placement_structure_revision,
        record, binding, source: None,
    })
}

fn target_is_current(
    target: &SceneTarget,
    editor: &SceneEditorState,
    session: &EditorAuthoringSession,
    selected: Option<(usize, &feathrise_scene_content::ScenePlacementRecord)>,
    wall: Option<(usize, &feathrise_scene_content::SceneBoundaryPath)>,
) -> bool {
    session.revision == target.author_revision
        && session.placement_structure_revision == target.structure_revision
        && editor.tool == EditorTool::Inspect
        && if target.boundary().is_some() {
            wall.is_some_and(|(index, current)| index == target.index && current.id == target.record.id)
        } else {
            selected == Some((target.index, &target.record))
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
    state.retire_mesh(world);
    state.target = None;
    state.jobs.cancel();
    state.pivot = None;
    state.pending_selection = None;
    if let Some(movement) = state.movement.take() { world.retire(movement); }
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
    if let Some(movement) = state.movement.take() { world.retire(movement); }
    state.release_capture = true;
}

impl MeshEditState {

    /// 先处理取消，再判断投影是否可用或收取后台结果，避免等待资产时吞掉一次 Esc。
    fn cancel_tool(&mut self, world: &mut EditWorld) -> Option<&'static str> {
        let message = match self.jobs.waiting() {
            Some(JobKind::Analyze) => "已取消网格分析，保留原选择",
            Some(JobKind::Texture | JobKind::SurfaceDraft) => {
                world.restore(self);
                "已取消网格任务"
            }
            Some(JobKind::Commit) => match self.jobs.commit_guard()? {
                CommitGuard::Modifier => "已取消修改器求值",
                CommitGuard::SurfaceProjection => "已取消等待显示的表面编辑",
            },
            None if self.surface.paint.drawing() => {
                self.surface.paint.cancel();
                "已取消本次笔触"
            }
            None if self.uv_dragging() || self.surface.view.picking() => {
                self.surface.view.cancel_pick();
                self.cancel_uv_drag();
                "已取消 UV 手势"
            }
            _ => return None,
        };
        if self.jobs.waiting().is_some() { self.jobs.cancel(); }
        self.release_capture = true;
        Some(message)
    }

    /// 已提交的事务在入口优先收回执，读取文档也有自己的票据。其余输入都属于原显示实例。
    fn cancel_instance_input(&mut self, world: &mut EditWorld) {
        if let Some(selection) = self.box_selection.take() { self.selected = selection.before; }
        if self.jobs.waiting() != Some(JobKind::Enter) && (self.movement.is_some() || self.jobs.waiting().is_some()) {
            cancel_move(self, world);
        }
        self.pending_selection = None;
        self.waiting_pick = None;
        self.sculpt_pending = None;
        self.cancel_uv_drag();
        self.surface.view.cancel_pick();
        self.surface.paint.cancel();
    }

    /// 只有已采用的网格才能替换选区依据。重读尚未完成就再次换代时，仍从同一份原网格映射。
    fn detach_mesh(&mut self) {
        if let Some(mesh) = self.world_mesh.take() {
            self.reload_selection = Some(SelectionTransfer::Reload(mesh, self.kind, self.selected.clone()));
        }
        self.scene_document = None;
        self.inspection = None;
        self.pivot = None;
    }

    fn retire_overlay(&mut self, world: &mut EditWorld) {
        if let Some(overlay) = self.confirmed_overlay.take() { world.retire(overlay); }
    }

    /// 选区快照可能持有旧网格的最后一份邻接表。重读成功或退出时都交给作者后台统一释放。
    fn retire_mesh(&mut self, world: &mut EditWorld) {
        self.retire_overlay(world);
        let pending = match &mut self.target {
            Some(EditTarget::Native(target)) => target.pending_commit.take(),
            _ => None,
        };
        if self.world_mesh.is_some() || self.reload_selection.is_some() || pending.is_some() {
            let old = (self.world_mesh.take(), self.reload_selection.take(), pending);
            world.retire(old);
        }
    }

    fn reload(&mut self, session: &EditorAuthoringSession, context: &mut NativeContext,
        editor: &mut SceneEditorState, world: &mut EditWorld) {
        // 拓扑与分配操作返回的选区只适用于本次提交的文档。换文档后只能按来源重新映射。
        let previous = match &self.target {
            Some(EditTarget::Native(target)) => target.pending_commit.as_ref().map(|commit| &commit.selection),
            _ => None,
        }.or(self.reload_selection.as_ref()).cloned();
        match self.load_document(session, context.documents.as_deref(), previous) {
            Ok(()) => editor.status = "正在同步 GLB 草稿和网格选择".into(),
            Err(reason) => { exit(self, world); editor.status = reason; }
        }
    }

    /// 首次提交和重做都等待真实节点认领，不能拿转换前的实体或画面继续编辑。
    fn bind_main_scene(&mut self, session: &EditorAuthoringSession, index: usize,
        selection: Option<SelectionTransfer>) -> bool {
        let Some((object, source, hash)) = main_scene_source(session, index) else { return false; };
        let Some(node) = source.node.as_ref().map(|node| node.index) else { return false; };
        let edits = session.draft.as_ref().expect("已采用场景网格").source_glb_edits.clone();
        let pending_commit = selection.map(|selection| PendingCommit {
            receipt: CommitReceipt::Scene { request: None, expected: edits.clone() }, selection,
        });
        self.detach_mesh();
        self.target = Some(EditTarget::Native(NativeTarget {
            world: source.world, node, origin: NativeOrigin::Scene { object, source, edits, hash },
            root: Entity::PLACEHOLDER, entity: Entity::PLACEHOLDER, source: None, pending_commit,
        }));
        true
    }

    /// 跨过首次修改的撤销边界时，编辑模式和选择属于同一对象，底层来源在配方与场景节点间切换。
    pub(in crate::authoring) fn reload_scene_history(
        &mut self, session: &EditorAuthoringSession,
        index: usize, previous: &feathrise_scene_content::ScenePlacementRecord, current: &feathrise_scene_content::ScenePlacementRecord,
    ) {
        let Some(draft) = &session.draft else { return; };
        if (self.moving() && self.jobs.waiting() != Some(JobKind::Enter)) || self.committing() || self.surface.paint.drawing()
            || previous.id != current.id || draft.placements.placements.get(index) != Some(current)
            || current.terrain_patch.is_some() || current.building_preset_id.is_some()
            || !self.edits_placement(&draft.scene_id, &current.id, None) { return; }
        let revision = match self.target.as_ref() {
            Some(EditTarget::Scene(target)) if target.index == index && target.record == *previous => target.author_revision,
            Some(EditTarget::Native(target)) => {
                let NativeOrigin::Scene { object, source, .. } = &target.origin else { return; };
                let recipe = self.scene_document.as_ref().and_then(|scene| scene.input.builtin());
                if recipe.map_or(source.path != previous.asset_path, |old| old != (index, previous))
                    || source.path != draft.placements_path()
                    || !matches!(&object.key, crate::ui::scene_context_menu::SceneObjectKey::Placement { index: i, .. } if *i == index)
                { return; }
                object.revision
            }
            _ => return,
        };
        if revision.wrapping_add(1) != session.revision { return; }
        if self.jobs.waiting() == Some(JobKind::Enter) { self.jobs.cancel(); }
        self.cancel_uv_drag();
        self.hover = None;
        self.handle_hover = None;
        self.waiting_pick = None;
        if !is_builtin_mesh(&current.asset_target) {
            self.bind_main_scene(session, index, None);
            return;
        }
        self.detach_mesh();
        self.target = Some(scene_target(session, index, current.clone(), SceneBinding::Builtin(None)));
    }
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

/// 只采样当前编辑系统所需的界面输入，来源和目标由 SessionFrame 冻结。
#[derive(SystemParam)]
pub(super) struct Controls<'w, 's> {
    operations: Res<'w, MeshOperations>,
    keyboard: ResMut<'w, ButtonInput<KeyCode>>,
    pointer: feathrise_editor_ui::CanvasPointer<'w, 's>,
    uv_pointer: super::uv_input::Pointer<'w, 's>,
    viewport: Option<Res<'w, SceneEditorViewportState>>,
    mode: Res<'w, ViewportModeState>,
    batch: Option<Res<'w, crate::authoring::placement_batch::PlacementBatchState>>,
    selection: Option<Res<'w, crate::viewport::multi_select::PlacementSelectionSet>>,
    guard: Res<'w, crate::resources::SceneEditorNumericScrubMouseGuard>,
    standalone: Option<Res<'w, crate::standalone::StandaloneEditorMode>>,
    writes: Option<Res<'w, FileWriteReservations>>,
}

pub(super) fn handle_input(
    In(frame): In<SessionFrame>,
    mut inputs: ParamSet<(MoveInputContext, ResMut<MeshEditState>)>,
    mut editor: ResMut<SceneEditorState>,
    session: ResMut<EditorAuthoringSession>,
    controls: Controls,
    mut owners: ParamSet<(MeshEditExternalOwners, NativeContext)>,
    world: EditWorld,
) {
    route(frame, &mut inputs, &mut editor, session, controls, &mut owners, world);
    // 成功或无变化时已取走后续命令。Esc、来源失效和无效落点不能把命令留给下一笔操作。
    let mut state = inputs.p1();
    if !state.confirming() && let Some(next) = state.after_confirmation.take() {
        let tab = owners.p1().scene_tabs.as_mut().is_some_and(|tabs| tabs.cancel_mesh_tab());
        if tab || next.save || next.close || next.leave || editor.close_requested || editor.pending_scene_transition.is_some() {
            let reason = editor.status.clone();
            crate::ui::scene_source_glb::preserve_confirmed_failure(&mut editor, &reason);
        }
    }
}

fn route(frame: SessionFrame, inputs: &mut ParamSet<(MoveInputContext, ResMut<MeshEditState>)>,
    editor: &mut SceneEditorState, mut session: ResMut<EditorAuthoringSession>, controls: Controls,
    owners: &mut ParamSet<(MeshEditExternalOwners, NativeContext)>, mut world: EditWorld) {
    let Controls { operations, mut keyboard, pointer, uv_pointer, viewport, mode, batch, selection, guard, standalone, writes } = controls;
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
    let (
        document_ready,
        field_owns_input,
        color_input,
        layout_owns_mouse,
        window_focused,
        pointer_over_ui,
        snapping,
        wall,
        scene_selection,
        scene_placement,
        indexing_placement,
    ) = {
        let context = inputs.p0();
        let wall = crate::authoring::boundary::confirmed_path(&editor, &session, &context.candidates)
            .filter(|(_, wall)| wall.visible && (wall.surface.is_some() || wall.points.len() >= 2)
                && viewport.as_ref().is_some_and(|view| view.framed_scene_id == editor.selected_scene_id));
        let scene_selection = context.browser.selection.clone();
        let scene_placement = context.browser.transform_placement_id().map(str::to_owned);
        let indexing_placement = !context.browser.placement_index_ready(session.placement_structure_revision);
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
            wall,
            scene_selection,
            scene_placement,
            indexing_placement,
        )
    };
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
    let mut state = inputs.p1();
    let waiting_on_scene = native_frame.is_none() && matches!(&state.target,
        Some(EditTarget::Native(target)) if scene_selection_current(target));
    state.overlay_blocked = !frame.allows_overlay(&state, editor, waiting_on_scene);
    if let Some(textures) = owners.p1().textures.as_mut() {
        for picked in textures.read() { state.surface.collect_texture(picked); }
    }
    // 撤销、重做或换目标可以直接替换待加载的目标。旧回执不再拥有画面。
    if state.confirmed_overlay.is_some() && !state.committing()
        && !matches!(&state.target, Some(EditTarget::Native(target)) if target.pending_commit.is_some()) {
        state.retire_overlay(&mut world);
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
    // MoveCamera 的投影已包含当前画布尺寸和 DPI，手势与异步结果只需核对这一份快照。
    let camera = view.map(|view| view.camera);
    let cursor = view.and_then(|view| pointer.position(view.cursor));
    let pointer_over_viewport = view.is_some_and(|view| view.hovered) && !pointer_over_ui
        && cursor.is_some_and(|p| p.abs().max_element() <= 0.5);
    let press_cursor = if state.active() && !pointer_over_ui && mouse.just_pressed(MouseButton::Left) && pointer.primary_active() {
        view.as_ref().and_then(|frame| pointer.start(frame.hovered, frame.cursor))
    } else { None };
    // 先识别本帧刚发生的确认，避免松手与保存、切模式恰好落在同帧时先取消变换。
    let accepting = |dragging, over| confirm_input(request, &keyboard, mouse, dragging, over);
    let surface_release = window_focused && mouse.just_released(MouseButton::Left)
        && (state.releasing_uv_move(&uv_pointer, &pointer) || state.paint_open() && !state.surface.paint.selected(PaintAction::Sample)
            && (state.surface.paint.drawing() || pointer_over_viewport && press_cursor.is_some() && !release_was_captured));
    let protected = state.confirming() || surface_release || window_focused && (
        state.movement.as_ref().is_some_and(|m| accepting(m.dragging, pointer_over_viewport))
        || state.pending_selection.as_ref().is_some_and(|p| p.transform.is_some())
            && accepting(false, pointer_over_viewport && !release_was_captured)
    );
    // 独立工作台的 F12 完整留给 toggle_scene_editor，只有一体模式需要随本笔确认收起编辑器。
    let legacy_f12 = standalone.is_none() && window_focused && keyboard.just_pressed(KeyCode::F12);
    let close_key = legacy_f12 && state.active();
    if close_key { keyboard.clear_just_pressed(KeyCode::F12); }
    // 松手即冻结后续命令。提交前继续推进原来的选区、落点和显示回执，不能跳进历史轮询。
    let save_key = frame.shortcuts.save;
    let history_keys = frame.shortcuts.history;
    let save_pressed = save_key.is_some();
    let history_pressed = history_keys.iter().any(Option::is_some);
    if protected {
        let tab = window_focused && keyboard.just_pressed(KeyCode::Tab)
            && !keyboard.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight, KeyCode::AltLeft,
                KeyCode::AltRight, KeyCode::SuperLeft, KeyCode::SuperRight]);
        if tab { keyboard.clear_just_pressed(KeyCode::Tab); }
        let next = state.after_confirmation.get_or_insert_default();
        next.leave |= tab || request == Some(MeshEditAction::Toggle);
        if close_key && (context_ready || editor.close_requested) {
            next.close = !next.close;
        }
        let owns_scene = state.owns_scene_command(editor);
        if !owns_scene && state.command_scene().is_some() && !state.committing() {
            // 还在等待显示的手势没有发出事务。真正切换场景后，它也无权取消新场景的关闭或保存。
            state.after_confirmation = None;
            exit(&mut state, &mut world);
            return;
        }
        // 回执可能在本次输入中结束确认。先消费本帧旧历史快捷键，避免稍后的公共分派撤掉刚入栈的一笔。
        if window_focused && context_ready && !field_owns_input && frame.shortcuts.can_defer {
            for key in history_keys.into_iter().flatten() { keyboard.clear_just_pressed(key); }
            if let Some(key) = save_key {
                state.defer_save();
                keyboard.clear_just_pressed(key);
            }
        }
        if owns_scene && editor.save_requested {
            state.defer_save();
            editor.save_requested = false;
        }
    }
    let cancel = keyboard.just_pressed(KeyCode::Escape) || request == Some(MeshEditAction::Cancel)
        || mouse.just_pressed(MouseButton::Right);
    if window_focused && cancel && !field_owns_input && let Some(message) = state.cancel_tool(&mut world) {
        keyboard.clear_just_pressed(KeyCode::Escape);
        editor.status = message.into();
        return;
    }
    if protected {
        // 同版资源短暂等待时，松手可冻结落点并开始计算，实际交给历史前仍须核对原实例。
        if state.jobs.commit_guard() == Some(CommitGuard::SurfaceProjection) {
            let current = native_frame.filter(|frame| state.matches_frame(frame) && !frame.busy && window_focused);
            if current.is_some_and(|frame| frame.waiting()) { return; }
            if !current.is_some_and(|frame| frame.ready()) {
                state.jobs.cancel();
                editor.status = "网格显示已变化，已取消等待中的表面编辑".into();
                return;
            }
            state.jobs.guard_commit(None);
        }
        if state.committing() {
            owners.p1().advance_commit(&mut state, &mut world, &mut session, editor);
            // 场景源可能先于输入接管新版本。收到本笔回执的同一帧即可继续绘制原落点。
            if state.overlay_blocked && state.confirmed_overlay.is_some() {
                state.overlay_blocked = !frame.allows_overlay(&state, editor, waiting_on_scene);
            }
            return;
        }
        request = request.filter(|r| matches!(r, MeshEditAction::Cancel | MeshEditAction::Confirm));
    } else if close_key {
        if context_ready || editor.close_requested { editor.toggle_close_request(); }
        exit(&mut state, &mut world);
        return;
    }
    if legacy_f12 && state.pending_entry.is_some() {
        state.pending_entry = None; // 关闭键仍留给编辑器，不让稍后重开时自动进入旧目标。
        return;
    }
    let main_scene_locked = writes.as_deref().zip(session.draft.as_ref()).is_some_and(|(writes, draft)|
        writes.blocks_main_scene(draft));
    let selected = frame.builtin_index.and_then(|index|
        Some((index, session.draft.as_ref()?.placements.placements.get(index)?)));
    let active_blocker = state.target.as_ref().and_then(|target| match target {
        EditTarget::Native(target) => native_write_blocker(writes.as_deref(), &target.origin),
        EditTarget::Scene(target) => (main_scene_locked && target.boundary().is_none()).then_some(BLENDER_FILE_BLOCKER),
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
    // 未确认预览先撤销，随后只保存原文档已有的修改。交回公共保存入口后鼠标释放门不能再吞掉这次按键。
    if !protected && window_focused && !field_owns_input && state.movement.is_some() && let Some(key) = save_key {
        let current = context_ready && state.target.as_ref().is_some_and(|target| match target {
            EditTarget::Scene(target) => !asset_host && target_is_current(target, editor, &session, selected, wall),
            EditTarget::Native(target) => native_frame.is_some_and(|frame| frame.matches_target(target)),
        });
        if current && !frame.shortcuts.can_defer { return; }
        if current && (asset_host || !editor.save_requested && batch.as_ref().is_none_or(|batch| !batch.busy())) {
            cancel_move(&mut state, &mut world);
            keyboard.clear_just_pressed(key);
            editor.status = "已取消未确认的元素变换，正在保存此前确认的修改".into();
            state.defer_save();
            owners.p1().finish_confirmation(&mut state, &mut world, editor);
            return;
        }
        if matches!(&state.target, Some(EditTarget::Native(_))) {
            // 来源失效时也要撤掉候选，按键由当前工作区判定。
            exit(&mut state, &mut world);
            editor.status = "已取消未确认的元素变换".into();
            return;
        }
    }
    if !state.active() && guard.blocked() {
        return; // 数字捕获在松键帧已清空，公共门仍持有该次释放；只拦新会话，不能用自身预览的门取消自己。
    }
    let document_available = (context_ready || protected && (editor.close_requested || editor.pending_scene_transition.is_some()))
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
    let builtin = state.scene_document.as_ref().and_then(|scene| scene.input.builtin());
    // 收放右栏或拖动分隔条只暂时占用鼠标。保留空闲网格的选区，仍核对文档、目标和模式。
    let pause_for_layout = layout_owns_mouse && !state.moving() && !state.surface.paint.drawing();
    let input_borrowed = menu_or_navigation || field_owns_input;
    let modified = keyboard.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight,
        KeyCode::AltLeft, KeyCode::AltRight, KeyCode::SuperLeft, KeyCode::SuperRight]);
    let toggle = request == Some(MeshEditAction::Toggle) || keyboard.just_pressed(KeyCode::Tab) && !modified;
    // 已确认的操作由前面的回执流程接管。其余退出先于索引等待和重读，避免吃掉换根当帧的 Tab。
    if state.active() && toggle && !protected && window_focused && !pause_for_layout && (!input_borrowed || state.moving()) {
        keyboard.clear_just_pressed(KeyCode::Tab);
        exit(&mut state, &mut world);
        editor.status = "对象模式：已保留确认的网格编辑".into();
        return;
    }
    // 保存冻结的是已确认草稿，保存期间不接受新手势，也不因磁盘基线换代丢掉选区。
    if state.active() && !asset_host && (session.saving || editor.save_requested)
        && context_ready && mode.mode == ViewportMode::Select {
        if state.movement.is_some() { cancel_move(&mut state, &mut world); }
        return;
    }
    // 原对象仍选中，结构索引在转换和撤销后异步换代。只等待相同修订的同一对象，期间不接收手势。
    if indexing_placement && !asset_host && context_ready && mode.mode == ViewportMode::Select
        && let Some(EditTarget::Scene(target)) = &state.target
        && target.boundary().is_none() && target.author_revision == session.revision
        && target.structure_revision == session.placement_structure_revision
        && scene_placement.as_ref() == Some(&target.record.id)
        && session.draft.as_ref().is_some_and(|d| d.scene_id == target.scene_id
            && d.placements.placements.get(target.index) == Some(&target.record))
    { return; }
    if state.active()
        && ((!available && !pause_for_layout)
            || mode.mode != ViewportMode::Select
            || !state.target.as_ref().is_some_and(|target| match target {
                EditTarget::Scene(target) => !asset_host && target_is_current(target, editor, &session, selected, wall),
                EditTarget::Native(target) => if asset_host { frame.asset_target_current }
                else if let Some((index, record)) = builtin {
                    // 关闭和切场景期间菜单已停用，已冻结的手势仍按原场景和作者版本推进。
                    editor.tool == EditorTool::Inspect && selected == Some((index, record))
                        && matches!(&target.origin, NativeOrigin::Scene { object, .. }
                            if object.current_document(editor, &session))
                } else {
                    native_frame.is_some_and(|frame| frame.node == target.node && target.origin.same_target(&frame.origin))
                        // 撤销首次表面修改后已是内置对象，同名选择不能再替代原生来源票据。
                        || selected.is_none() && waiting_on_scene
                },
            }))
    {
        exit(&mut state, &mut world);
        editor.status = "点边面编辑已结束；未确认的元素变换已取消".into();
        return;
    }
    if let Some(EditTarget::Native(target)) = &state.target {
        let changed = native_frame.is_some_and(|now|
            !now.matches_target(target) && (!asset_host || now.projection != Projection::Canvas));
        let stale = builtin.is_some() && state.scene_document.as_ref().is_some_and(|doc| !doc.input.current(&session));
        if changed || stale {
            let next = builtin.map(|(index, record)| (index, record.clone()));
            let pending = target.pending_commit.as_ref().filter(|commit| native_frame.is_some_and(|now| commit.matches_frame(now))).cloned();
            // 仅同一笔采用、相同世界姿态能延续松手线框。新实例不能借用旧姿态。
            if pending.is_none() || native_frame.is_some_and(|now| now.world != target.world) {
                state.retire_overlay(&mut world);
            }
            state.cancel_instance_input(&mut world);
            state.detach_mesh();
            if let Some((index, record)) = next {
                state.target = Some(scene_target(&session, index, record, SceneBinding::Builtin(None)));
            } else {
                state.target = Some(native_frame.expect("已核对新实例").target(pending));
                state.reload(&session, &mut owners.p1(), editor, &mut world);
                return;
            }
        }
    }
    // 撤销、换根和读取中的姿态变化都按最新真实实例展开配方，旧结果由同一读取票据拦截。
    if let Some(EditTarget::Scene(target)) = state.target.as_mut()
        && let SceneBinding::Builtin(expected) = &mut target.binding
        && frame.builtin.is_some() && *expected != frame.builtin {
        *expected = frame.builtin;
        state.reload(&session, &mut owners.p1(), editor, &mut world);
        return;
    }
    // 树菜单可直接操作当前网格。与相机导航一样只暂借输入，外部文件菜单和真正的目标失效仍由上面处理。
    if !window_focused || pause_for_layout || input_borrowed || !protected && (save_pressed || history_pressed) {
        state.cancel_uv_drag();
    }
    if !window_focused {
        state.surface.paint.cancel();
        state.surface.view.cancel_pick();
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
        } else if let Some(selection) = state.box_selection.take() {
            state.selected = selection.before;
            state.release_capture = true;
            editor.status = "已取消框选，保留原选择".into();
        }
        return;
    }
    if pause_for_layout || (input_borrowed && !state.moving()) { return; }
    if !state.active() {
        if state.entering() || toggle && document_available {
            keyboard.clear_just_pressed(KeyCode::Tab);
            if state.entering() && (toggle || keyboard.just_pressed(KeyCode::Escape)) {
                state.pending_entry = None;
                keyboard.clear_just_pressed(KeyCode::Escape);
                editor.status = "已取消进入网格编辑".into();
            } else if !release_was_captured && !mouse.any_pressed([MouseButton::Right, MouseButton::Middle]) {
                state.open_entry(entry::Selection { frame: &frame, selected, wall, available, mode: mode.mode,
                    writes: writes.as_deref(), main_scene_locked }, &mut owners.p1(), &session, editor, &mut world);
            }
        }
        return;
    }
    if !available {
        state.waiting_pick = None; // 视口或作者上下文消失后不能复活旧点击。
        return;
    }
    if !protected && !state.moving() && (save_pressed || history_pressed) { return; }
    let waiting_for_instance = native_frame.is_none() && !state.editing_wall() && frame.builtin.is_none();
    if (state.jobs.waiting() == Some(JobKind::Enter) || waiting_for_instance)
        && (keyboard.just_pressed(KeyCode::Escape) || request == Some(MeshEditAction::Cancel)) {
        keyboard.clear_just_pressed(KeyCode::Escape);
        exit(&mut state, &mut world);
        editor.status = "已取消等待，返回对象模式".into();
        return;
    }
    let intent = if protected { active::Intent::default() } else { active::Intent::read(request, &keyboard, modified) };
    let changing_selection = intent.changes(&state);
    let requested_transform = intent.requested_transform;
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
            intent.apply(&mut state, &pick.mesh);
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
        let waiting_gesture = frame.waiting() && (state.movement.is_some() || starting_while_waiting
            || surface_release && state.matches_frame(frame) && !frame.busy);
        if !frame.ready() && !waiting_gesture {
            // 进入阶段的后台网格读取不能被就绪门取消；换代后先认领新目标，再等待显示票据。
            if state.movement.is_some() { cancel_move(&mut state, &mut world); }
            if let Some(selection) = state.box_selection.take() { state.selected = selection.before; }
            if state.pending_selection.as_ref().is_some_and(|pending| pending.boxed())
                || matches!(frame.projection, Projection::Failed(_)) || keyboard.just_pressed(KeyCode::Escape)
                || mouse.any_just_pressed([MouseButton::Middle, MouseButton::Right]) || request == Some(MeshEditAction::Cancel) {
                state.cancel_selection();
            }
            if matches!(frame.projection, Projection::Failed(_)) {
                state.waiting_pick = None;
                state.cancel_uv_drag();
                state.surface.view.cancel_pick();
                state.surface.paint.cancel();
            }
            editor.status = frame.projection_message().into();
            return;
        }
        if frame.ready() && state.world_mesh.is_some()
            && (matches!(editor.status.as_str(), WAIT_CANVAS | WAIT_NODE) || editor.status.starts_with(INSTANCE_FAILED))
        {
            editor.status = EDIT_HINT.into();
        }
    }
    if waiting_for_instance {
        state.cancel_instance_input(&mut world);
        editor.status = frame.entry_error.map_or_else(|| WAIT_NODE.into(), |reason| format!("{INSTANCE_FAILED}{reason}"));
        return;
    }
    let camera = camera.expect("已检查相机");
    if let Err(reason) = state.start_picked_texture(owners.p1().documents.as_deref()) { editor.status = reason; }
    if state.jobs.waiting() != Some(JobKind::SelectionGeometry) {
        state.pending_selection = None;
    }
    let ready = state.jobs.poll();
    let Some(mesh) = state.world_mesh.clone() else {
        active::accept_entry(&mut state, &session, editor, &mut world, frame.builtin, ready);
        return;
    };
    active::Interaction {
        ops: *operations,
        state: &mut state, world: &mut world, session: &mut session, editor, keyboard: &mut keyboard,
        camera, mesh, cursor, press_cursor, pointer_over_viewport, release_was_captured, modified, snapping,
        request, starting_while_waiting, pointer_while_waiting,
        #[cfg(feature = "validation")] validation_move_key,
        #[cfg(feature = "validation")] validation_pick_press,
    }.dispatch(&mut owners.p1(), &pointer, &uv_pointer, native_frame, intent, ready);
    if surface_release {
        if state.surface.view.picking() && !state.committing() {
            // 未达到移动距离的 UV 单击只改变选区，保存仍可交给此前确认的草稿。
            owners.p1().finish_confirmation(&mut state, &mut world, editor);
        } else if native_frame.is_some_and(|frame| frame.waiting()) && state.jobs.waiting() == Some(JobKind::Commit) {
            state.jobs.guard_commit(Some(CommitGuard::SurfaceProjection));
        }
    }
}
