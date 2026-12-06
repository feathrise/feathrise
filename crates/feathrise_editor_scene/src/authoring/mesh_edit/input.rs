//! 唯一编辑状态机：元素/框选、G/R/S与拓扑预览，完整身份核对后每笔只提交一次。

use super::{
    geometry::*,
    jobs::{IMMEDIATE_VERTICES, JobKind, Prepared, prepare_world_mesh},
    preview::{EditWorld, make_preview_mesh},
    resources::MeshEditState,
    selection::MeshSelection,
    topology_ops::{
        MAX_SUBDIVISION_CUTS, SubdivisionCorner, SubdivisionOptions, subdivide_record_with_options,
    },
    types::*,
};
use crate::{
    authoring::{EditorAuthoringSession, is_builtin_mesh},
    components::SceneEditorViewport,
    resources::{SceneEditorState, SceneEditorViewportState},
    types::EditorTool,
    viewport::{
        modes::{ViewportMode, ViewportModeState},
        placement_move::{MoveCamera, MoveInputContext, pick_placement_handle, selected_record},
    },
};
use bevy::{ecs::system::SystemParam, prelude::*, ui::RelativeCursorPosition};
use std::sync::Arc;

/// 公共外部所有者不包含三维预览本身，允许它持续接收已经捕获的拖动。
#[derive(SystemParam)]
pub(crate) struct SharedExternalOwners<'w> {
    menus: (
        Option<Res<'w, crate::ui::asset_context_menu::AssetContextMenuState>>,
        Option<Res<'w, crate::ui::scene_context_menu::SceneContextMenuState>>,
        Option<Res<'w, crate::ui::scene_sidebar::SceneDirectoryMenuState>>,
        Option<Res<'w, crate::ui::asset_preview::AssetTabMenuState>>,
    ),
    previews: (
        Option<Res<'w, crate::ui::asset_preview::AudioPreviewState>>,
        Option<Res<'w, crate::ui::asset_preview::DocumentMinimapState>>,
        Option<Res<'w, crate::ui::water_preset_editor::WaterPresetLivePreviewNavigation>>,
        Option<Res<'w, crate::ui::asset_preview::AnimationEditorState>>,
    ),
    authoring: (
        Option<Res<'w, crate::ui::status_bar::EditorStatusBarState>>,
        Option<Res<'w, crate::ui::scene_objects::SceneObjectState>>,
        Option<Res<'w, crate::ui::terrain_objects::TerrainObjectsEditorState>>,
        Option<Res<'w, crate::ui::context_help::EditorContextHelpState>>,
        Option<Res<'w, crate::authoring::basic_shapes::BasicShapeState>>,
        Option<Res<'w, crate::viewport::spatial_brush::SpatialBrushState>>,
        Option<Res<'w, crate::viewport::subscenes::SubsceneTransformState>>,
        Option<Res<'w, crate::viewport::placement_move::PlacementMoveState>>,
        Option<Res<'w, crate::viewport::multi_select::PlacementSelectionSet>>,
    ),
}

impl SharedExternalOwners<'_> {
    pub(crate) fn owns_mouse(&self) -> bool {
        self.menus
            .0
            .as_ref()
            .is_some_and(|state| state.owns_mouse())
            || self
                .menus
                .1
                .as_ref()
                .is_some_and(|state| state.owns_mouse())
            || self
                .menus
                .2
                .as_ref()
                .is_some_and(|state| state.owns_mouse())
            || self
                .menus
                .3
                .as_ref()
                .is_some_and(|state| state.owns_mouse())
            || self
                .previews
                .0
                .as_ref()
                .is_some_and(|state| state.owns_mouse())
            || self
                .previews
                .1
                .as_ref()
                .is_some_and(|state| state.owns_mouse())
            || self
                .previews
                .2
                .as_ref()
                .is_some_and(|state| state.dragging())
            || self
                .previews
                .3
                .as_ref()
                .is_some_and(|state| state.owns_mouse()) // 场景页和右侧动画可同时可见；时间轴及释放帧也必须封锁建模快捷键。
            || self
                .authoring
                .0
                .as_ref()
                .is_some_and(|state| state.owns_mouse())
            || self.authoring.1.as_ref().is_some_and(|state| state.busy())
            || self
                .authoring
                .2
                .as_ref()
                .is_some_and(|state| state.owns_mouse())
            || self
                .authoring
                .3
                .as_ref()
                .is_some_and(|state| state.owns_mouse())
            || self
                .authoring
                .4
                .as_ref()
                .is_some_and(|state| state.owns_mouse())
            || self
                .authoring
                .5
                .as_ref()
                .is_some_and(|state| state.owns_mouse())
            || self
                .authoring
                .6
                .as_ref()
                .is_some_and(|state| state.owns_mouse())
            || self
                .authoring
                .7
                .as_ref()
                .is_some_and(|state| state.owns_mouse())
            || self
                .authoring
                .8
                .as_ref()
                .is_some_and(|state| state.owns_mouse())
    }
}

/// 元素编辑还要让位于资产预览本身；该额外资源不能放进预览自己的控制器。
#[derive(SystemParam)]
pub(crate) struct MeshEditExternalOwners<'w> {
    shared: SharedExternalOwners<'w>,
    preview: Option<Res<'w, crate::ui::asset_preview::AssetPreviewNavigation>>,
}

impl MeshEditExternalOwners<'_> {
    pub(crate) fn owns_mouse(&self) -> bool {
        self.shared.owns_mouse() || self.preview.as_ref().is_some_and(|preview| preview.dragging())
    }
}

fn target_is_current(
    target: &EditTarget,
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

fn exit(state: &mut MeshEditState, world: &mut EditWorld, session: &EditorAuthoringSession) {
    world.restore(state, session);
    state.target = None;
    state.jobs.cancel();
    state.world_mesh = None;
    state.pivot = None;
    state.movement = None;
    state.box_selection = None;
    state.hover = None;
    state.handle_hover = None;
    state.selected = MeshSelection::default();
    state.release_capture = true; // 返回对象模式的这次鼠标释放仍属于元素编辑。
}

fn cancel_move(state: &mut MeshEditState, world: &mut EditWorld, session: &EditorAuthoringSession) {
    world.restore(state, session);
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
    let (record, mesh, visual, selected, origin) = match result? {
        Prepared::Subdivision { record, selected, mesh, visual } => {
            (record, mesh, visual, Some(selected), None)
        }
        Prepared::Motion { record, mesh, visual, origin } => (record, mesh, visual, None, origin),
        Prepared::Source { .. } | Prepared::Selection { .. } => unreachable!("只有网格候选进入预览"),
    };
    if !mesh.matches_record(&record) {
        return Err("候选网格和编辑快照的身份不一致".into());
    }
    world.show_prepared(state, session, &record, visual)?;
    movement.preview = record;
    movement.visual_mesh = Some(mesh);
    movement.visual_origin = origin;
    movement.result_selection = selected;
    movement.valid = true;
    Ok(())
}

fn refresh_subdivision(
    movement: &mut ElementMove,
    options: SubdivisionOptions,
    mesh: &WorldMesh,
    state: &mut MeshEditState,
    world: &mut EditWorld,
    session: &EditorAuthoringSession,
) -> String {
    // 冻结源和选择随任务共享；大操作等待结果时保留上一有效画面，旧票据不可采用。
    movement.valid = false;
    movement.topology = Some(TopologyOperation::Subdivide(options));
    let (before, kind, selected) = (movement.before.clone(), state.kind, movement.selected_elements.clone());
    let work = move || {
        let result = subdivide_record_with_options(&before, kind, &selected, options)?;
        let (record, selected) = (result.record, result.selected);
        let (mesh, visual) = prepare_preview(&record)?;
        Ok(Prepared::Subdivision { record, selected, mesh, visual })
    };
    // 保守估计整网的最多新增点；小网格沿用原即时预览，超过旧同步预算走后台。
    let cuts = usize::from(options.cuts);
    let estimate = mesh.vertices.len() + mesh.edges().len() * cuts + mesh.faces().len() * cuts * cuts;
    if estimate > IMMEDIATE_VERTICES {
        state.jobs.submit(JobKind::Subdivide, work);
        return format!("正在计算细分 · {} 切，Esc 取消", options.cuts);
    }
    state.jobs.cancel();
    match apply_preview(work(), movement, state, world, session) {
        Ok(()) => subdivision_status(options),
        Err(error) => format!("细分预览无效：{error}"),
    }
}

fn prepare_preview(record: &feathrise_scene_content::ScenePlacementRecord) -> Result<(Arc<WorldMesh>, Option<Mesh>), String> {
    Ok((prepare_world_mesh(record)?, Some(make_preview_mesh(record)?)))
}

fn subdivision_status(options: SubdivisionOptions) -> String {
    format!("细分预览 · {} 切，Enter 确认，Esc 取消", options.cuts)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn handle_input(
    mut inputs: ParamSet<(MoveInputContext, ResMut<MeshEditState>)>,
    mut editor: ResMut<SceneEditorState>,
    mut session: ResMut<EditorAuthoringSession>,
    mut keyboard: ResMut<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    viewport: Option<Res<SceneEditorViewportState>>,
    nodes: Query<(&RelativeCursorPosition, &ComputedNode), With<SceneEditorViewport>>,
    mode: Res<ViewportModeState>,
    external: MeshEditExternalOwners,
    batch: Option<Res<crate::authoring::placement_batch::PlacementBatchState>>,
    selection: Option<Res<crate::viewport::multi_select::PlacementSelectionSet>>,
    guard: Res<crate::resources::SceneEditorNumericScrubMouseGuard>,
    mut world: EditWorld,
) {
    // 公共对象上下文也只读编辑模式状态；先提取常量大小的身份/门，再取得状态写权，避免读写冲突。
    let (
        context_ready,
        window_focused,
        pointer_over_ui,
        snapping,
        selected,
        wall,
        save_pressed,
        save_key,
        history_pressed,
    ) = {
        let context = inputs.p0();
        let selected = viewport
            .as_deref()
            .and_then(|viewport| {
                selected_record(
                    &editor,
                    &session,
                    &context.browser,
                    &context.candidates,
                    viewport,
                )
            })
            .filter(|(_, record)| is_builtin_mesh(&record.asset_target))
            .map(|(index, record)| (index, record.clone()));
        let wall = crate::authoring::boundary::confirmed_path(&editor, &session, &context.candidates)
            .filter(|(_, wall)| wall.visible && (wall.surface.is_some() || wall.points.len() >= 2)
                && viewport.as_ref().is_some_and(|view| view.framed_scene_id == editor.selected_scene_id));
        let (save_pressed, save_key, history_pressed) = context.preferences.as_ref().map_or_else(
            || {
                let bindings = feathrise_editor_core::EditorKeyBindings::default();
                (
                    bindings.pressed(feathrise_editor_core::EditorShortcutAction::Save, &keyboard),
                    bindings
                        .get(feathrise_editor_core::EditorShortcutAction::Save)
                        .map(|binding| binding.key),
                    [
                        feathrise_editor_core::EditorShortcutAction::Undo,
                        feathrise_editor_core::EditorShortcutAction::Redo,
                    ]
                    .into_iter()
                    .any(|action| bindings.pressed(action, &keyboard)),
                )
            },
            |settings| {
                (
                    settings
                        .editor_keybindings
                        .pressed(feathrise_editor_core::EditorShortcutAction::Save, &keyboard),
                    settings
                        .editor_keybindings
                        .get(feathrise_editor_core::EditorShortcutAction::Save)
                        .map(|binding| binding.key),
                    [
                        feathrise_editor_core::EditorShortcutAction::Undo,
                        feathrise_editor_core::EditorShortcutAction::Redo,
                    ]
                    .into_iter()
                    .any(|action| settings.editor_keybindings.pressed(action, &keyboard)),
                )
            },
        );
        (
            context.scene_commands_ready(&editor) && !external.owns_mouse(),
            context.window_focused(),
            context.pointer_over_ui(),
            context.snap_settings(),
            selected,
            wall,
            save_pressed,
            save_key,
            history_pressed,
        )
    };
    let mut state = inputs.p1();
    if !state.active() {
        state.jobs.poll();
    }
    let release_was_captured = state.release_capture;
    if !mouse.any_pressed([MouseButton::Left, MouseButton::Right, MouseButton::Middle])
        && !mouse.any_just_released([MouseButton::Left, MouseButton::Right, MouseButton::Middle])
    {
        state.release_capture = false;
    }
    let request = state.request.take();
    state.hover = None;
    state.handle_hover = None;
    // F12 必须先收回未确认的幽灵，再进入现有关闭保护；输入所有权不能让编辑器无法关闭。
    if window_focused && state.active() && keyboard.just_pressed(KeyCode::F12) {
        exit(&mut state, &mut world, &session);
        if context_ready {
            editor.toggle_close_request();
        }
        keyboard.clear_just_pressed(KeyCode::F12);
        return;
    }
    if window_focused
        && state.moving()
        && save_pressed
        && context_ready
        && !session.saving
        && !editor.save_requested
        && batch.as_ref().is_none_or(|batch| !batch.busy())
        && state
            .target
            .as_ref()
            .is_some_and(|target| target_is_current(target, &editor, &session, selected.as_ref(), wall))
    {
        exit(&mut state, &mut world, &session);
        editor.save_requested = true;
        if let Some(key) = save_key {
            keyboard.clear_just_pressed(key);
        }
        editor.status = "已取消未确认的元素变换，正在保存此前确认的场景修改".into();
        return; // 复用已有保存请求，不把临时幽灵写入磁盘；释放帧的鼠标门不能吞掉已配置的保存键。
    }
    if !state.active() && guard.blocked() {
        return; // 数字捕获在松键帧已清空，公共门仍持有该次释放；只拦新会话，不能用自身预览的门取消自己。
    }
    let node = nodes.single().ok();
    let camera = viewport
        .as_deref()
        .zip(node)
        .and_then(|(viewport, (_, node))| {
            MoveCamera::new(&editor, viewport, node.inverse_scale_factor())
        });
    let document_available = context_ready
        && !session.saving
        && !editor.save_requested
        && batch.as_ref().is_none_or(|batch| !batch.busy())
        && selection
            .as_ref()
            .is_none_or(|selection| selection.members.len() <= 1);
    let available = document_available && viewport.is_some() && camera.is_some();
    if state.active()
        && (!available
            || mode.mode != ViewportMode::Select
            || !state.target.as_ref().is_some_and(|target| {
                target_is_current(target, &editor, &session, selected.as_ref(), wall)
            }))
    {
        exit(&mut state, &mut world, &session);
        editor.status = "点边面编辑已结束；未确认的元素变换已取消".into();
        return;
    }
    if !window_focused {
        // 系统切窗只暂停网格输入，保留编辑目标、元素模式和已确认选区。
        // 先撤销预览，再丢掉失焦时产生的释放和确认，避免回到窗口后采用旧手势。
        keyboard.clear_just_pressed(KeyCode::Tab);
        if state.movement.is_some() {
            cancel_move(&mut state, &mut world, &session);
            editor.status = "窗口失焦，已取消未确认的元素变换".into();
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
    if !available {
        return;
    }
    if state.active() && !state.moving() && (save_pressed || history_pressed) {
        // 空闲时保留边沿给原保存/历史分派；合法的G/R/S/B/E等及数字重绑优先于元素快捷键。
        // 预览期间仍由变换持有输入，撤销/重做不能取消或采用尚未确认的网格。
        return;
    }
    let camera = camera.expect("已检查相机");
    let modified = keyboard.any_pressed([
        KeyCode::ControlLeft,
        KeyCode::ControlRight,
        KeyCode::AltLeft,
        KeyCode::AltRight,
        KeyCode::SuperLeft,
        KeyCode::SuperRight,
    ]);
    let keyboard_toggle = keyboard.just_pressed(KeyCode::Tab) && !modified;
    if request == Some(MeshEditAction::Toggle) || keyboard_toggle {
        keyboard.clear_just_pressed(KeyCode::Tab);
        if state.active() {
            exit(&mut state, &mut world, &session);
            editor.status = "对象模式：已保留确认的网格编辑".into();
            return;
        }
        if release_was_captured || mouse.any_pressed([MouseButton::Right, MouseButton::Middle]) {
            return;
        }
        let (index, record, boundary, count) = if let Some((index, path)) = wall {
            let count = path.surface.as_ref().map_or(path.points.len() * 2, |surface| surface.geometry.vertex_count());
            let record = crate::authoring::boundary::mesh_record(path, path.surface.clone());
            (index, record, Some(Arc::new(path.clone())), count)
        } else if let Some((index, record)) = selected {
            let Some(geometry) = record.asset_target.editable_geometry() else {
                editor.status = "所选对象没有可编辑的网格".into();
                return;
            };
            if record.terrain_patch.is_some() || record.building_preset_id.is_some() {
                editor.status = "该对象使用独立的作者工具".into();
                return;
            }
            if let Err(error) = record.asset_target.validate() {
                editor.status = format!("无法进入网格编辑：{error}");
                return;
            }
            (index, record, None, geometry.vertex_count())
        } else {
            editor.status = "请先选择支持点边面编辑的对象".into();
            return;
        };
        let entry = {
            let mut record = record.clone();
            let boundary = boundary.clone();
            move || {
                if let Some(path) = &boundary && path.surface.is_none() {
                    // 历史折线仅在入口转换，后续操作持有与普通网格一致的冻结配方。
                    record = crate::authoring::boundary::mesh_record(path, Some(path.editable_surface()?));
                }
                let mesh = prepare_world_mesh(&record)?;
                Ok(Prepared::Source { record, mesh })
            }
        };
        state.target = Some(EditTarget {
            scene_id: session.draft.as_ref().expect("选择来自当前草稿").scene_id.clone(),
            index,
            author_revision: session.revision,
            structure_revision: session.placement_structure_revision,
            record,
            boundary,
        });
        // 进入编辑时由用户选取元素，避免给空白中心显示一个像顶点的手柄。
        state.selected = MeshSelection::default();
        state.kind = MeshElementKind::Vertex;
        if !state.supports_tool(state.tool) {
            state.tool = ViewportMode::Move;
        }
        if count <= IMMEDIATE_VERTICES {
            match entry() {
                Ok(Prepared::Source { record, mesh }) => {
                    state.target.as_mut().expect("已有编辑目标").record = record;
                    state.world_mesh = Some(mesh);
                }
                Err(error) => {
                    exit(&mut state, &mut world, &session);
                    editor.status = format!("无法进入网格编辑：{error}");
                    return;
                }
                _ => unreachable!("入口只准备网格来源"),
            }
        } else {
            state.jobs.submit(JobKind::Enter, entry);
        }
        state.release_capture = true;
        editor.tool = EditorTool::Inspect;
        editor.placement_transform_enabled = false;
        world.commands.queue(|world: &mut World| {
            if let Some(mut mode) = world.get_resource_mut::<ViewportModeState>() {
                mode.mode = ViewportMode::Select;
            }
        }); // MoveInputContext 只读同一模式资源，延迟原子切换避免系统参数读写冲突。
        editor.status = if state.world_mesh.is_some() {
            "编辑模式 · 1 点 / 2 边 / 3 面 · A 全选 · Tab 返回对象"
        } else {
            "正在准备网格选区，Tab 返回对象模式"
        }.into();
        return;
    }
    if !state.active() {
        return;
    }
    let ready = state.jobs.poll();
    if state.world_mesh.is_none() {
        match ready {
            Some((JobKind::Enter, Ok(Prepared::Source { record, mesh }))) => {
                // JobKind::Enter 由会话票据筛选，函数开头已复核场景、对象及作者修订。
                state.target.as_mut().expect("活动来源").record = record;
                state.world_mesh = Some(mesh);
                editor.status = "编辑模式 · 1 点 / 2 边 / 3 面 · A 全选 · Tab 返回对象".into();
            }
            Some((JobKind::Enter, Err(error))) => {
                exit(&mut state, &mut world, &session);
                editor.status = format!("无法进入网格编辑：{error}");
            }
            _ => {}
        }
        return;
    }
    let mesh = Arc::clone(state.world_mesh.as_ref().expect("网格已准备"));
    let cursor = node.and_then(|(cursor, _)| cursor.normalized);
    let pointer_over_viewport =
        node.is_some_and(|(cursor, _)| cursor.cursor_over()) && !pointer_over_ui;
    let escape = keyboard.just_pressed(KeyCode::Escape)
        || (state.moving() && mouse.just_pressed(MouseButton::Right))
        || request == Some(MeshEditAction::Cancel);
    if matches!(state.jobs.waiting(), Some(JobKind::BoxSelection))
        || matches!(ready, Some((JobKind::BoxSelection, _)))
    {
        if escape {
            state.jobs.cancel();
            keyboard.clear_just_pressed(KeyCode::Escape);
            editor.status = "已取消框选，保留原选择".into();
        } else if let Some((_, Ok(Prepared::Selection {
            selected, camera: frozen_camera, viewport_size,
        }))) = ready {
            if camera == frozen_camera && node.is_some_and(|(_, node)| node.size() == viewport_size) {
                state.selected = selected;
                editor.status = format!("框选完成，已选 {} {}", state.selected_count(), state.kind.label());
            } else {
                editor.status = "视口已变化，已保留原选择".into();
            }
        }
        return;
    }
    if let Some(mut selection) = state.box_selection.take() {
        if escape
            || camera != selection.camera
            || node.is_none_or(|(_, node)| node.size() != selection.viewport_size)
        {
            state.selected = selection.before;
            state.release_capture = true;
            keyboard.clear_just_pressed(KeyCode::Escape);
            editor.status = "已取消框选，保留原选择".into();
            return;
        }
        if pointer_over_viewport && let Some(cursor) = cursor {
            if selection.start.is_none() && mouse.just_pressed(MouseButton::Left) {
                selection.start = Some(cursor);
                selection.add = keyboard.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
                selection.subtract =
                    keyboard.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]);
            }
            selection.current = Some(cursor);
        }
        let confirm =
            request == Some(MeshEditAction::Confirm) || keyboard.just_pressed(KeyCode::Enter);
        keyboard.clear_just_pressed(KeyCode::Enter);
        if confirm || (selection.start.is_some() && mouse.just_released(MouseButton::Left)) {
            // 按钮/Enter采用最后冻结的框；尚未画框时明确退出并保留选择，不留无效确认入口。
            if (confirm || pointer_over_viewport)
                && let (Some(start), Some(end)) = (selection.start, selection.current)
            {
                let source = Arc::clone(&mesh);
                let kind = state.kind;
                let viewport_size = selection.viewport_size;
                let work = move || {
                    let selected = source.in_box(kind, camera, start, end);
                    let mut result = selection.before;
                    if selection.subtract {
                        result.subtract(&selected);
                    } else if selection.add {
                        result.union_with(&selected);
                    } else {
                        result = selected;
                    }
                    result
                };
                if mesh.vertices.len() > IMMEDIATE_VERTICES {
                    state.jobs.submit(JobKind::BoxSelection, move || Ok(Prepared::Selection {
                        selected: work(), camera, viewport_size,
                    }));
                    editor.status = "正在计算框选，Esc 取消".into();
                } else {
                    state.selected = work();
                    editor.status = format!("框选完成：已选{}{}", state.selected_count(), state.kind.label());
                }
            } else {
                state.selected = selection.before;
                editor.status = if confirm {
                    "框选已结束，保留原选择"
                } else {
                    "框选在视口外释放，保留原选择"
                }
                .into();
            }
            state.release_capture = true;
        } else if selection.start.is_some() && !mouse.pressed(MouseButton::Left) {
            state.selected = selection.before;
            state.release_capture = true;
        } else {
            state.box_selection = Some(selection);
        }
        keyboard.clear_just_pressed(KeyCode::KeyB);
        return;
    }
    if state.movement.is_some() {
        if escape || keyboard.just_pressed(KeyCode::Tab) {
            cancel_move(&mut state, &mut world, &session);
            keyboard.clear_just_pressed(KeyCode::Escape);
            keyboard.clear_just_pressed(KeyCode::Tab);
            editor.status = "已取消元素变换，恢复原网格".into();
            return;
        }
        let mut movement = state.movement.take().expect("移动状态已检查");
        let current_camera = movement.camera == camera
            && node.is_some_and(|(_, node)| node.size() == movement.viewport_size);
        if !current_camera || mouse.pressed(MouseButton::Middle) {
            world.restore(&mut state, &session);
            state.jobs.cancel();
            state.release_capture = true;
            editor.status = "视口或导航状态变化，已取消元素变换".into();
            return;
        }
        if movement.dragging && !movement.confirm_pending
            && ((!mouse.pressed(MouseButton::Left) && !mouse.just_released(MouseButton::Left))
                || (mouse.just_released(MouseButton::Left) && !pointer_over_viewport))
        {
            world.restore(&mut state, &session);
            state.jobs.cancel();
            state.release_capture = true;
            editor.status = "手柄在视口外释放，已取消元素变换".into();
            return;
        }
        for (key, constraint) in [
            (KeyCode::KeyX, MoveConstraint::X),
            (KeyCode::KeyY, MoveConstraint::Y),
            (KeyCode::KeyZ, MoveConstraint::Z),
        ] {
            if !movement.confirm_pending
                && movement.topology.is_none()
                && keyboard.just_pressed(key)
            {
                movement.constraint = if movement.constraint == constraint {
                    MoveConstraint::View
                } else {
                    constraint
                };
            }
            keyboard.clear_just_pressed(key);
        }
        let subdividing = matches!(movement.topology, Some(TopologyOperation::Subdivide(_)));
        if let Some((_, result)) = ready {
            match apply_preview(result, &mut movement, &mut state, &mut world, &session) {
                Ok(()) => {
                    if let Some(TopologyOperation::Subdivide(options)) = movement.topology {
                        editor.status = subdivision_status(options);
                    }
                }
                Err(error) => editor.status = format!(
                    "{}预览无效：{error}", super::operation_preview::operation_label(&movement),
                ),
            }
        }
        if let Some(TopologyOperation::Subdivide(options)) = movement.topology {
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
                editor.status = refresh_subdivision(&mut movement, next, &mesh, &mut state, &mut world, &session);
            }
        } else if !movement.confirm_pending && pointer_over_viewport && let Some(cursor) = cursor {
            let control = keyboard.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]);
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
                movement.last_input = movement.start_cursor.map(|_| input);
                let mut frozen = movement.clone();
                // 试算只读源记录，后台不持有上一版预览的密集网格缓存。
                frozen.preview = frozen.before.clone();
                frozen.visual_mesh = None;
                frozen.result_selection = None;
                let (kind, source) = (state.kind, Arc::clone(&mesh));
                let work = move || {
                    let record = super::operation_preview::pointer_preview(&frozen, &source, kind, cursor, control)?;
                    let (mesh, visual) = prepare_preview(&record)?;
                    let origin = (frozen.tool == MeshEditTool::Move).then(|| {
                        selection_center(&mesh.vertices, &frozen.selected_vertices)
                    }).flatten();
                    Ok(Prepared::Motion { record, mesh, visual, origin })
                };
                if mesh.vertices.len() > IMMEDIATE_VERTICES
                    || movement.topology.is_some() && mesh.vertices.len() > IMMEDIATE_VERTICES / 2
                {
                    movement.valid = false;
                    state.jobs.submit(JobKind::Motion, work);
                    editor.status = format!("正在计算{}预览", super::operation_preview::operation_label(&movement));
                } else if let Err(error) = apply_preview(work(), &mut movement, &mut state, &mut world, &session) {
                    editor.status = format!("{}预览无效：{error}", super::operation_preview::operation_label(&movement));
                }
            }
        }
        let confirm = movement.confirm_pending || keyboard.just_pressed(KeyCode::Enter)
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
            if state.jobs.waiting().is_some() {
                if !subdividing {
                    // 手柄释放后等待这一次真实输入对应的候选，不采用前一个落点。
                    movement.confirm_pending = true;
                }
                state.movement = Some(movement);
                return;
            }
            if !movement.valid {
                if movement.dragging {
                    world.restore(&mut state, &session);
                    state.release_capture = true;
                    editor.status = "释放时几何无效，已恢复变换前的网格".into();
                    return;
                }
                if !subdividing {
                    editor.status = "当前几何无效，不能确认；请继续移动或 Esc 取消".into();
                }
                state.movement = Some(movement);
                return;
            }
            let target = state.target.as_ref().expect("活动目标存在").clone();
            match world.commit(&target, &movement.preview, &mut session, &mut editor) {
                Ok(changed) => {
                    world.restore(&mut state, &session);
                    let target = state.target.as_mut().expect("提交不清理活动目标");
                    target.record = movement.preview.clone();
                    if target.boundary.is_some() && changed {
                        target.boundary = session.draft.as_ref()
                            .and_then(|draft| draft.boundaries.as_ref())
                            .and_then(|doc| doc.paths.get(target.index)).cloned().map(Arc::new);
                    }
                    target.author_revision = session.revision;
                    if let Some(selected) = movement.result_selection.take() {
                        state.selected = selected;
                    } else if movement.topology.is_some() {
                        state.kind = MeshElementKind::Face;
                        state.selected = match movement.topology {
                            Some(TopologyOperation::Extrude { face, .. }) => MeshSelection::single(face),
                            Some(TopologyOperation::Inset) => movement.selected_elements.clone(),
                            _ => movement.visual_mesh.as_ref()
                                .map_or_else(MeshSelection::default, |mesh| mesh.all(MeshElementKind::Face)),
                        };
                    }
                    if let Some(mesh) = movement.visual_mesh.take() {
                        state.world_mesh = Some(mesh);
                        state.pivot = None;
                    }
                    state.release_capture = true;
                    editor.status = if changed {
                        format!(
                            "已{}所选元素；一次撤销恢复完整网格",
                            super::operation_preview::operation_label(&movement)
                        )
                    } else {
                        "元素位置未改变".into()
                    };
                }
                Err(error) => {
                    world.restore(&mut state, &session);
                    state.release_capture = true;
                    editor.status = format!("未采用元素变换：{error}");
                }
            }
        } else {
            if movement.valid && !subdividing && state.jobs.waiting().is_none() {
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
    if escape {
        state.selected = MeshSelection::default();
        state.release_capture = true;
        keyboard.clear_just_pressed(KeyCode::Escape);
        editor.status = "已清除元素选择；Tab 返回对象模式".into();
        return;
    }
    let control = keyboard.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]);
    if request == Some(MeshEditAction::BoxSelect)
        || (!modified && keyboard.just_pressed(KeyCode::KeyB))
    {
        state.box_selection = Some(BoxSelection {
            start: None,
            current: cursor,
            before: state.selected.clone(),
            add: false,
            subtract: false,
            camera,
            viewport_size: node.expect("框选需要视口节点").1.size(),
        });
        state.release_capture = true;
        keyboard.clear_just_pressed(KeyCode::KeyB);
        editor.status = "框选：左键拖动，Shift添加，Ctrl减选，Esc取消".into();
        return;
    }
    let topology = match request {
        Some(MeshEditAction::Extrude) => Some(MeshEditAction::Extrude),
        Some(MeshEditAction::Inset) => Some(MeshEditAction::Inset),
        Some(MeshEditAction::Bevel) => Some(MeshEditAction::Bevel),
        Some(MeshEditAction::LoopCut) => Some(MeshEditAction::LoopCut),
        Some(MeshEditAction::Knife) => Some(MeshEditAction::Knife),
        Some(MeshEditAction::Subdivide) => Some(MeshEditAction::Subdivide),
        _ if !modified && keyboard.just_pressed(KeyCode::KeyE) => Some(MeshEditAction::Extrude),
        _ if !modified && keyboard.just_pressed(KeyCode::KeyI) => Some(MeshEditAction::Inset),
        _ if !modified && keyboard.just_pressed(KeyCode::KeyK) => Some(MeshEditAction::Knife),
        _ if control && keyboard.just_pressed(KeyCode::KeyB) => Some(MeshEditAction::Bevel),
        _ if control && keyboard.just_pressed(KeyCode::KeyR) => Some(MeshEditAction::LoopCut),
        _ => None,
    };
    if let Some(action) = topology {
        for key in [
            KeyCode::KeyE,
            KeyCode::KeyI,
            KeyCode::KeyK,
            KeyCode::KeyB,
            KeyCode::KeyR,
        ] {
            keyboard.clear_just_pressed(key);
        }
        let before = &state.target.as_ref().expect("活动目标存在").record;
        let operation = match action {
            MeshEditAction::Extrude
                if state.kind == MeshElementKind::Face && state.selected_count() == 1 =>
            {
                let face = state.selected.iter().next().expect("选择了恰好一个面");
                match feathrise_scene_content::extrusion_normal(before, face) {
                    Ok(normal) => TopologyOperation::Extrude { face, normal },
                    Err(error) => {
                        editor.status = error;
                        return;
                    }
                }
            }
            MeshEditAction::Extrude => {
                editor.status = "请在面模式选择一个面，再挤出".into();
                return;
            }
            MeshEditAction::Inset => TopologyOperation::Inset,
            MeshEditAction::Bevel => TopologyOperation::Bevel,
            MeshEditAction::LoopCut => TopologyOperation::LoopCut,
            MeshEditAction::Knife => TopologyOperation::Knife,
            MeshEditAction::Subdivide => TopologyOperation::Subdivide(SubdivisionOptions::default()),
            _ => unreachable!(),
        };
        let mask = if matches!(operation, TopologyOperation::Subdivide(_)) {
            MeshSelection::default() // 细分不依赖变换手柄的选区中心。
        } else {
            mesh.selected_vertices(state.kind, &state.selected)
        };
        let origin = selection_center(&mesh.vertices, &mask)
            .unwrap_or_else(|| before.translation.into());
        let before = before.clone();
        let mut movement = ElementMove {
            preview: before.clone(),
            before,
            selected_vertices: mask,
            selected_elements: state.selected.clone(),
            origin,
            start_cursor: if pointer_over_viewport { cursor } else { None },
            camera,
            viewport_size: node.expect("有视口").1.size(),
            constraint: MoveConstraint::View,
            handle: None,
            tool: MeshEditTool::Select,
            topology: Some(operation),
            dragging: false,
            valid: false,
            snapping,
            visual_mesh: None,
            visual_origin: None,
            result_selection: None,
            last_input: None,
            confirm_pending: false,
        };
        if let TopologyOperation::Subdivide(options) = operation {
            editor.status = refresh_subdivision(&mut movement, options, &mesh, &mut state, &mut world, &session);
            if !movement.valid && state.jobs.waiting().is_none() {
                state.release_capture = true;
                return;
            }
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
    if let Some(MeshEditAction::Tool(tool)) = request {
        if state.supports_tool(tool) {
            state.tool = tool;
            state.release_capture = true; // 工具按钮的释放不能拾取背后的网格元素。
        }
        return;
    }
    let requested_kind = match request {
        Some(MeshEditAction::Kind(kind)) => Some(kind),
        _ if !modified && keyboard.just_pressed(KeyCode::Digit1) => Some(MeshElementKind::Vertex),
        _ if !modified && keyboard.just_pressed(KeyCode::Digit2) => Some(MeshElementKind::Edge),
        _ if !modified && keyboard.just_pressed(KeyCode::Digit3) => Some(MeshElementKind::Face),
        _ => None,
    };
    if let Some(kind) = requested_kind {
        state.selected = mesh.convert_selection(state.kind, kind, &state.selected);
        state.kind = kind;
        if !state.supports_tool(state.tool) {
            state.tool = ViewportMode::Move;
        }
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
    if request == Some(MeshEditAction::SelectAll)
        || (!modified && keyboard.just_pressed(KeyCode::KeyA))
    {
        state.selected = mesh.all(state.kind);
        keyboard.clear_just_pressed(KeyCode::KeyA);
    }
    let vertices = &mesh.vertices;
    let shift = keyboard.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
    if pointer_over_viewport
        && !shift
        && state.tool.transforms_placement()
        && !mouse.any_pressed([MouseButton::Right, MouseButton::Middle])
        && let Some(origin) = state.selection_origin(&mesh)
    {
        state.handle_hover = cursor.and_then(|cursor| {
            pick_placement_handle(state.transform_handles(), camera, origin, Mat3::IDENTITY,
                cursor, false, false, true)
        });
    }
    let drag_handle = state.handle_hover
        .filter(|_| mouse.just_pressed(MouseButton::Left) && !release_was_captured);
    if drag_handle.is_none()
        && pointer_over_viewport
        && !mouse.any_pressed([MouseButton::Right, MouseButton::Middle])
    {
        state.hover = cursor.and_then(|cursor| mesh.pick(state.kind, camera, cursor));
        if mouse.just_pressed(MouseButton::Left) && !release_was_captured {
            if let Some(index) = state.hover {
                if shift {
                    state.selected.toggle(index);
                } else {
                    state.selected = MeshSelection::single(index);
                }
            } else if !shift {
                state.selected = MeshSelection::default();
            }
        }
    }
    if state.tool.transforms_placement() {
        state.selection_origin(&mesh);
    }
    let requested_tool = if let Some(handle) = drag_handle {
        Some(handle.mode())
    } else if request == Some(MeshEditAction::Rotate)
        || (!modified && keyboard.just_pressed(KeyCode::KeyR))
    {
        Some(ViewportMode::Rotate)
    } else if request == Some(MeshEditAction::Move)
        || (!modified && keyboard.just_pressed(KeyCode::KeyG))
    {
        Some(ViewportMode::Move)
    } else if request == Some(MeshEditAction::Scale)
        || (!modified && keyboard.just_pressed(KeyCode::KeyS))
    {
        Some(ViewportMode::Scale)
    } else {
        None
    };
    keyboard.clear_just_pressed(KeyCode::KeyG);
    keyboard.clear_just_pressed(KeyCode::KeyR);
    keyboard.clear_just_pressed(KeyCode::KeyS);
    if let Some(mode) = requested_tool.filter(|mode| state.supports_tool(*mode)) {
        let tool = match mode {
            ViewportMode::Move => MeshEditTool::Move,
            ViewportMode::Rotate if state.kind != MeshElementKind::Vertex || state.selected_count() > 1 => MeshEditTool::Rotate,
            ViewportMode::Scale => MeshEditTool::Scale,
            _ => return,
        };
        let mask = mesh.selected_vertices(state.kind, &state.selected);
        let Some(origin) = selection_center(&vertices, &mask) else {
            editor.status = "请先选择需要变换的点、边或面".into();
            return;
        };
        let start_cursor = if pointer_over_viewport { cursor } else { None };
        let before = state.target.as_ref().expect("活动目标存在").record.clone();
        state.movement = Some(ElementMove {
            preview: before.clone(),
            before,
            selected_vertices: mask,
            selected_elements: state.selected.clone(),
            origin,
            start_cursor,
            camera,
            viewport_size: node.expect("相机需要视口节点").1.size(),
            constraint: drag_handle.map_or(MoveConstraint::View, handle_constraint),
            handle: drag_handle,
            tool,
            topology: None,
            dragging: drag_handle.is_some(),
            valid: true,
            snapping,
            visual_mesh: None,
            visual_origin: None,
            result_selection: None,
            last_input: None,
            confirm_pending: false,
        });
        state.release_capture = true;
        if !state.tool.accepts_transform(mode) {
            state.tool = mode;
        }
        editor.status = format!(
            "正在{}；XYZ 约束，{}，Esc/右键取消",
            tool.label(),
            if drag_handle.is_some() {
                "松开/Enter 确认"
            } else {
                "左键/Enter 确认"
            }
        );
    }
}
