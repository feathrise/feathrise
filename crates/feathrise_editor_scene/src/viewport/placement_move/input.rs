//! 单一手柄手势：开始前让位给 UI，取得所有权后独占到所有鼠标键静默。

use super::super::{
    LayerCandidateState, LayerTarget,
    components::ViewportHost,
    modes::{ViewportMode, ViewportModeState},
};
use super::{
    animation::AnimationDrag,
    math::{MoveCamera, MoveSample, handle_point},
    resources::PlacementMoveState,
    rotation::{pick_rotation, rotation_yaw},
    scale::scale_values,
    transaction::{MoveWorld, update_preview, update_world_rotation},
    types::{MoveDrag, MoveHandle, PendingBuildingMove, PlacementPointer},
};
use crate::authoring::buildings::{
    BuildingEditRequest, BuildingEditTarget, BuildingEditValidation, clipmap_controls_identity,
};
use crate::authoring::{
    EditorAuthoringSession, PlacementTerrainSampler, TerrainExternalChangeState,
};
use crate::authoring::placement_pose::{
    placement_record_frame, placement_record_world_position, placement_rotation,
    placement_supports_full_rotation, set_placement_rotation,
};
use crate::components::SceneEditorViewport;
use crate::resources::{
    SceneBrowserDragState, SceneBrowserState, SceneDeletionTask, SceneEditorLayoutState,
    SceneEditorNumericScrubMouseGuard, SceneEditorSettingsState, SceneEditorState,
    SceneEditorViewportState,
};
use crate::types::EditorTool;
use feathrise_editor_core::{PresetWorkspaceTab, PresetWorkspaceState};
use crate::ui::{
    building_presets::BuildingPlacementControls,
    courtyard::{CourtyardUiState, CourtyardViewportMode},
    gltf_browser::EditorGltfBrowserState,
    placement_transform::PlacementTransformInputState,
    scene_motion::Workbench,
    text_input::{EditorTextInput, EditorTextInputGuard},
};
use bevy::{
    ecs::system::SystemParam, input_focus::InputFocus, prelude::*, ui::RelativeCursorPosition,
    window::PrimaryWindow,
};
use feathrise_editor_ui::{ActiveNumericInput, ActiveNumericInputScrub};
use feathrise_editor_animation_model::gizmo::{MoveConstraint, rotation_delta, snapped_rotation_delta};
use feathrise_scene_content::ScenePlacementRecord;
use feathrise_scene::DynamicClipmapGroundSurface;

#[derive(SystemParam)]
pub(crate) struct MoveInputContext<'w, 's> {
    pub browser: Res<'w, EditorGltfBrowserState>,
    pub candidates: Res<'w, LayerCandidateState>,
    validation: BuildingEditValidation<'w>,
    workspace: Res<'w, PresetWorkspaceState>,
    media: Option<Res<'w, crate::ui::asset_preview::AssetPreviewWorkspace>>,
    pub(super) mode: Res<'w, ViewportModeState>,
    transform: Res<'w, PlacementTransformInputState>,
    courtyard: Res<'w, CourtyardUiState>,
    settings: Res<'w, SceneEditorSettingsState>,
    pub(crate) preferences: Option<Res<'w, feathrise_editor_core::EditorSettings>>,
    lod: crate::authoring::mesh_lod::MeshLodInputGate<'w>,
    folders: Res<'w, SceneBrowserState>,
    scene_drag: Res<'w, SceneBrowserDragState>,
    conflict: Res<'w, TerrainExternalChangeState>,
    deletion: Res<'w, SceneDeletionTask>,
    layout: Res<'w, SceneEditorLayoutState>,
    numeric: Res<'w, ActiveNumericInput>,
    scrub: Res<'w, ActiveNumericInputScrub>,
    mesh_edit: Option<Res<'w, crate::authoring::mesh_edit::MeshEditState>>,
    snapshot: Option<Res<'w, crate::standalone::embedded_snapshot::EmbeddedSnapshotState>>,
    text: Res<'w, EditorTextInputGuard>,
    focus: Option<Res<'w, InputFocus>>,
    fields: Query<'w, 's, (), Or<(With<EditorTextInput>, With<bevy::text::EditableText>)>>, // 官方原生文字控件也独占字符键，不能仅依赖编辑器标记或IME候选。
    windows: Query<'w, 's, &'static Window, With<PrimaryWindow>>,
    controls: Query<
        'w,
        's,
        &'static RelativeCursorPosition,
        Or<(
            With<super::super::modes::ViewportControlsRoot>,
            With<super::super::modes::ViewportModeToolsRoot>,
            With<super::super::modes::ViewportModeMenuRoot>,
            With<super::super::modes::MeshEditToolbarRoot>,
            With<crate::components::SceneEditorOrientationAxisRoot>,
            With<crate::viewport::shading::ViewShadingRoot>,
        )>, // 新竖向图标栏与紧凑菜单也拥有鼠标，不能让同帧按下穿透到手柄。
    >,
    popups: Query<
        'w,
        's,
        &'static RelativeCursorPosition,
        With<super::super::content_selection::LayerCandidatePopup>,
    >,
}

impl MoveInputContext<'_, '_> {
    pub(super) fn local_gizmos(&self) -> bool {
        !self.snapshot.as_ref().is_some_and(|snapshot| snapshot.enabled)
    }

    pub(crate) fn snap_settings(&self) -> feathrise_editor_core::EditorSnapSettings {
        self.preferences.as_ref().map_or_else(Default::default, |settings| settings.editor_snapping.sanitized())
    }

    fn available(&self, editor: &SceneEditorState) -> bool {
        self.pointer_available(editor)
            && !self.mesh_edit_active()
            && editor.tool == EditorTool::Inspect
            && self.mode.mode.transforms_placement() && editor.placement_transform_enabled
    }

    pub(crate) fn selection_available(&self, editor: &SceneEditorState, host: ViewportHost) -> bool {
        let ready = match host {
            ViewportHost::Scene => self.scene_commands_ready(editor),
            ViewportHost::Asset => self.asset_document_ready(editor) && !self.field_owns_input(),
        };
        ready && self.window_focused() && !self.mesh_edit_active()
            && editor.tool == EditorTool::Inspect && self.mode.mode == ViewportMode::Select
    }

    pub(crate) fn sculpt_available(&self, editor: &SceneEditorState) -> bool {
        !self.mesh_edit_active() && self.scene_commands_available(editor) && editor.tool.is_volume_sculpt() && self.mode.mode == ViewportMode::Edit
    }

    pub(crate) fn sculpt_parameters_available(&self, editor: &SceneEditorState) -> bool {
        !self.mesh_edit_active() && self.document_available(editor) && editor.tool.is_volume_sculpt() && self.mode.mode == ViewportMode::Edit
    }

    pub(crate) fn batch_available(&self, editor: &SceneEditorState) -> bool {
        editor.tool == EditorTool::Inspect && !self.mesh_edit_active() && self.scene_commands_available(editor)
    }

    /// 树菜单已锁定具体摆放。源动画只接管视口和快捷键，原位建模、绑骨等工具仍独占文档。
    pub(crate) fn tree_batch_available(&self, editor: &SceneEditorState) -> bool {
        self.window_focused() && !self.mesh_edit_active() && self.scene_tab_ready(editor)
            && self.lod.ready() && !self.field_owns_input()
            && !self.media.as_ref().is_some_and(|media| media.scene_tool_active())
    }

    fn mesh_edit_active(&self) -> bool {
        self.mesh_edit.as_ref().is_some_and(|state| state.active())
    }

    pub(crate) fn pointer_over_ui(&self) -> bool {
        // 模式栏在对象输入之后才更新悬停缓存。这里直接读取本帧控件，避免离开工具栏后吞掉首次按下。
        self.candidates.pointer_over_ui
            || self.controls.iter().any(|cursor| cursor.cursor_over())
            || self.popups.iter().any(|cursor| cursor.cursor_over())
    }

    pub(crate) fn pointer_available(&self, editor: &SceneEditorState) -> bool {
        self.scene_commands_available(editor) && editor.tool == EditorTool::Inspect
    }

    pub(crate) fn scene_commands_available(&self, editor: &SceneEditorState) -> bool {
        self.window_focused() && self.scene_commands_ready(editor)
    }

    pub(crate) fn scene_document_ready(&self, editor: &SceneEditorState) -> bool {
        self.document_ready(editor) && self.lod.ready()
    }

    pub(crate) fn scene_commands_ready(&self, editor: &SceneEditorState) -> bool {
        self.scene_document_ready(editor) && !self.field_owns_input()
    }

    pub(crate) fn numeric_field(&self) -> Option<Entity> {
        self.numeric.entity.or(self.scrub.entity)
    }

    pub(crate) fn field_owns_input(&self) -> bool {
        self.numeric_field().is_some() || self.text.block_shortcuts
            || self.focus.as_ref().and_then(|focus| focus.get()).is_some_and(|entity| self.fields.contains(entity))
    }

    pub(crate) fn layout_owns_mouse(&self) -> bool {
        self.layout.drag.is_some() || self.layout.owns_mouse_this_frame
    }

    /// 属性输入暂时接管键鼠，仍保留同一文件上的选区。
    pub(crate) fn asset_document_ready(&self, editor: &SceneEditorState) -> bool {
        (self.asset_host() || self.media.as_ref().is_some_and(|media| media.scene_tool_active()))
            && self.common_document_ready(editor) && self.lod.ready()
    }

    fn asset_host(&self) -> bool { self.workspace.active_tab != PresetWorkspaceTab::Scene }

    /// 属性框本身拥有数值焦点；只检查文档和模态门，不能用视口的“无数值输入”门取消自己。
    pub(crate) fn document_available(&self, editor: &SceneEditorState) -> bool {
        self.window_focused() && self.document_ready(editor)
    }

    pub(crate) fn window_focused(&self) -> bool {
        self.windows.single().map_or(true, |window| window.focused)
    }

    fn scene_tab_ready(&self, editor: &SceneEditorState) -> bool {
        !self.asset_host() && self.common_document_ready(editor)
    }

    fn document_ready(&self, editor: &SceneEditorState) -> bool {
        self.scene_tab_ready(editor) && self.media.as_ref().is_none_or(|media| media.scene_animation.is_none())
    }

    fn common_document_ready(&self, editor: &SceneEditorState) -> bool {
        editor.open
            && !editor.close_requested
            && !editor.new_scene_dialog_open
            && !editor.suppress_world_pick_this_frame
            && !editor.scene_transition_in_progress
            && editor.pending_scene_transition.is_none()
            && !editor.unsaved_changes_confirmation_open()
            && !self.settings.open
            && !self.settings.owns_mouse_this_frame
            && self.folders.dialog.is_none()
            && !self.scene_drag.blocks_other_mouse()
            && !self.conflict.modal_open()
            && !self.deletion.busy()
            && self.courtyard.mode == CourtyardViewportMode::Idle
            && !self.transform.relocation_armed()
            && !self.layout_owns_mouse()
    }
}

/// 当前完整实例按索引借用，候选悬停或其他类型不能激活残留资产选择。
pub(crate) fn selected_record<'a>(
    editor: &SceneEditorState,
    session: &'a EditorAuthoringSession,
    browser: &EditorGltfBrowserState,
    candidates: &LayerCandidateState,
    viewport: &SceneEditorViewportState,
) -> Option<(usize, &'a ScenePlacementRecord)> {
    if viewport.framed_scene_id != editor.selected_scene_id { return None; }
    selected_placement(editor, session, browser, candidates)
}

/// 相机尚未取景时可以冻结作者选区，实际操作仍通过 selected_record 检查相机归属。
pub(crate) fn selected_placement<'a>(
    editor: &SceneEditorState,
    session: &'a EditorAuthoringSession,
    browser: &EditorGltfBrowserState,
    candidates: &LayerCandidateState,
) -> Option<(usize, &'a ScenePlacementRecord)> {
    let draft = session.draft.as_ref()?;
    if editor.selected_scene_id.as_ref() != Some(&draft.scene_id) { return None; }
    let id = browser.transform_placement_id()?;
    if candidates.selected.as_ref().is_some_and(
        |selected| !matches!(selected, LayerTarget::Placement(selected) if selected == id),
    ) || candidates.has_viewport_candidates() && candidates.selected.is_none()
    {
        return None;
    }
    let index = browser.placement_record_index(id, session.placement_structure_revision)?;
    let record = draft
        .placements
        .placements
        .get(index)
        .filter(|record| record.id == id && record.editor.selectable())?;
    Some((index, record))
}

fn drag_is_current(
    drag: &MoveDrag,
    editor: &SceneEditorState,
    session: &EditorAuthoringSession,
    context: &MoveInputContext,
    viewport: &SceneEditorViewportState,
    camera: MoveCamera,
    controls: &BuildingPlacementControls,
) -> bool {
    session.revision == drag.author_revision
        && context.mode.mode == drag.viewport_mode
        && session.terrain_revision == drag.terrain_revision
        && session.placement_structure_revision == drag.structure_revision
        && camera == drag.camera
        && (drag.before.building_preset_id.is_none()
            || clipmap_controls_identity(controls) == drag.building_controls)
        && selected_record(
            editor,
            session,
            &context.browser,
            &context.candidates,
            viewport,
        )
        .is_some_and(|(index, record)| {
            index == drag.record_index
                && record.id == drag.before.id
                && record.translation == drag.before.translation
                && record.height_mode == drag.before.height_mode
                && record.terrain_offset == drag.before.terrain_offset
                && placement_rotation(record) == placement_rotation(&drag.before)
                && record.scale == drag.before.scale
                && (!matches!(drag.handle, MoveHandle::Light(_)) || record.asset_target == drag.before.asset_target)
                && record.terrain_patch == drag.before.terrain_patch
                && session.draft.as_ref().is_some_and(|draft| placement_record_frame(draft, record) == Ok(drag.frame))
        })
} // 派生变换可能不推进作者revision，仍核对常数大小的姿态字段，不能用旧预览覆盖它。

pub(crate) fn pick_placement_handle(
    handles: impl Into<super::types::TransformHandles>, camera: MoveCamera, origin: Vec3, basis: Mat3, cursor: Vec2,
    building: bool, yaw_only: bool, local: bool,
) -> Option<MoveHandle> {
    let handles = handles.into();
    if let Some(handle) = handles.pick(*camera, origin, basis, cursor, building, yaw_only, local) {
        return Some(handle.into());
    }
    ((yaw_only || !local) && handles.shows(ViewportMode::Rotate) && pick_rotation(camera, origin, cursor))
        .then_some(MoveHandle::RotationY)
}

pub(super) fn placement_scale_basis(frame: feathrise_scene_content::TerrainObjectTransform, record: &feathrise_scene_content::ScenePlacementRecord) -> Mat3 {
    Mat3::from_quat(frame.rotation() * placement_rotation(record))
}

pub(super) fn yaw_only(record: &feathrise_scene_content::ScenePlacementRecord) -> bool {
    !placement_supports_full_rotation() || record.building_preset_id.is_some() || record.terrain_patch.is_some()
}

pub(crate) fn handle_placement_move(
    mut state: ResMut<PlacementMoveState>,
    mut editor: ResMut<SceneEditorState>,
    mut session: ResMut<EditorAuthoringSession>,
    pointer: feathrise_editor_ui::CanvasPointer,
    mut keyboard: ResMut<ButtonInput<KeyCode>>,
    guard: Res<SceneEditorNumericScrubMouseGuard>,
    viewport: Option<Res<SceneEditorViewportState>>,
    nodes: Query<(&RelativeCursorPosition, &ComputedNode), With<SceneEditorViewport>>,
    context: MoveInputContext,
    controls: Res<BuildingPlacementControls>,
    clipmap: Option<Res<DynamicClipmapGroundSurface>>,
    mut worlds: ParamSet<(MoveWorld, super::source_node::SourceNodeWorld, crate::viewport::context::ViewportPointer)>,
    mut buildings: MessageWriter<BuildingEditRequest>,
    mut multi_selection: Option<ResMut<crate::viewport::multi_select::PlacementSelectionSet>>,
    batch: Option<Res<crate::authoring::placement_batch::PlacementBatchState>>,
    (mut animation, files): (Option<ResMut<Workbench>>, Option<Res<crate::ui::file_manager::FileWriteReservations>>),
) {
    if (state.group.is_some() || state.source_drag.is_some() || state.wall.dragging()) && keyboard.just_pressed(KeyCode::F12) {
        editor.toggle_close_request();
        keyboard.clear_just_pressed(KeyCode::F12);
    } // 整组手势先恢复当前作者姿态，再沿统一安全关闭流程收尾，不让输入占用永久锁住F12。
    let mouse = &*pointer.buttons;
    state.release_when_quiet(mouse);
    state.hover = None;
    let can_edit = !session.saving && batch.as_ref().is_none_or(|batch| !batch.busy());
    let available = can_edit && context.available(&editor);
    let light_available = can_edit && context.local_gizmos()
        && (available || context.selection_available(&editor, ViewportHost::Scene))
        && multi_selection.as_ref().is_none_or(|selection| selection.members.len() <= 1);
    let asset_host = context.asset_host();
    let scene_gesture = state.drag.is_some() || state.group.is_some() || state.pending_building.is_some();
    // 切到文件时先让场景侧的已有手势收到失效并恢复，不能让新的宿主分支截断收尾。
    if !state.wall.dragging() && (state.source_drag.is_some() || state.source_pending.is_some() || asset_host && !scene_gesture
        || state.drag.is_none() && state.group.is_none() && state.pending_building.is_none()
            && multi_selection.as_ref().is_none_or(|selection| selection.members.len() <= 1)
            && context.browser.transform_source_node().is_some())
    {
        let view = worlds.p2().document_input(if asset_host { ViewportHost::Asset } else { ViewportHost::Scene });
        let node_available = if asset_host {
            can_edit && context.asset_document_ready(&editor) && !context.field_owns_input() && context.window_focused()
                && !context.mesh_edit_active() && editor.tool == EditorTool::Inspect && editor.placement_transform_enabled
        } else { available };
        worlds.p1().update(&mut state, &mut editor, &session, &context, &pointer, &mut keyboard,
            node_available, guard.blocked(), asset_host, viewport.as_deref(), view);
        return;
    }
    state.source_display = None;
    // 场景摆放整体变换写入场景自己的主文件，引用源 GLB 的状态在节点事务中另行检查。
    let placements_locked = files.as_ref().zip(session.draft.as_ref()).is_some_and(|(files, draft)| files.blocks_main_scene(draft));
    let available = available && !placements_locked;
    let light_available = light_available && !placements_locked;
    let sample = nodes.single().ok().and_then(|(cursor, node)| {
        let camera = MoveCamera::new(&editor, viewport.as_deref()?, node.inverse_scale_factor())?;
        let inside = cursor.cursor_over();
        let position = pointer.position(cursor.normalized).filter(|p| p.is_finite());
        let handle = if !(available || light_available) || guard.blocked() || state.owns_mouse || context.pointer_over_ui() {
            None
        } else if mouse.just_pressed(MouseButton::Left) {
            pointer.start(inside, cursor.normalized).filter(|_| pointer.primary_active())
        } else {
            cursor.normalized.filter(|_| inside)
        };
        Some(PlacementPointer { camera, ui_size: node.size(), handle, position, inside })
    });
    let wall_target = viewport.as_ref().filter(|_| available && state.drag.is_none()
        && state.group.is_none() && state.pending_building.is_none()
        && multi_selection.as_ref().is_none_or(|s| s.members.len() <= 1))
        .and_then(|view| super::wall::Target::selected(&editor, &session, &context.candidates, view));
    if state.wall.dragging() || wall_target.is_some() {
        if !state.wall.dragging()
            && let (Some(target), Some(PlacementPointer { camera, ui_size, handle: Some(normalized), .. })) = (wall_target, sample)
            && let Some(origin) = state.wall.origin(&target, session.boundary_revision)
        {
            let handle = pick_placement_handle(context.mode.mode, camera, origin,
                target.scale_basis(), normalized, false, true, context.local_gizmos());
            if let Some(handle) = capture_gizmo(&mut state, mouse, handle) {
                state.wall.start(target, &session, context.mode.mode, camera, ui_size,
                    origin, handle, normalized, context.snap_settings(), &mut editor);
                keyboard.clear();
            }
        }
        super::wall::update(&mut state.wall, &mut editor, &mut session, &context, mouse,
            &mut keyboard, available, viewport.as_deref(), sample);
        return;
    }
    let mut world = worlds.p0();
    let terrain_content = clipmap
        .as_ref()
        .and_then(|surface| surface.snapshot.as_ref())
        .filter(|snapshot| {
            session
                .draft
                .as_ref()
                .is_some_and(|draft| draft.scene_id == snapshot.scene_id)
                && snapshot.authoring_height_revision() == Some(session.terrain_revision)
        })
        .map(|snapshot| snapshot.content_revision_words());
    let group_available = available && (!guard.blocked() || state.group.is_some());
    if super::group::handle_group(&mut state, multi_selection.as_deref_mut(), &mut editor, &mut session,
        mouse, &mut keyboard, &context, viewport.as_deref(), sample, group_available,
        terrain_content, clipmap.as_deref(), &mut world) { return; }
    if let Some(pending) = state.pending_building.take() {
        let drag = &pending.drag;
        let current = editor.open
            && !editor.close_requested
            && !editor.scene_transition_in_progress
            && !editor.new_scene_dialog_open
            && !session.saving
            && !placements_locked
            && session.revision == drag.author_revision
            && session.terrain_revision == drag.terrain_revision
            && session.placement_structure_revision == drag.structure_revision
            && clipmap_controls_identity(&controls) == drag.building_controls
            && context.browser.transform_placement_id() == Some(drag.before.id.as_str())
            && editor.selected_scene_id.as_ref() == Some(&drag.scene_id);
        if current
            && context.validation.pending_for(
                &pending.target,
                Vec3::from_array(drag.preview.translation).xz(),
                drag.preview.yaw_degrees,
            )
        {
            state.pending_building = Some(pending);
        } else {
            // 【需求设计】松手不闪回。校验结束再恢复当前权威值：成功是新落位，失败仍是原位。
            // 拒绝请求也会经过这里，不能让模型留在未写入草稿的候选位置。
            world.cancel(&mut session, drag);
        }
    }
    if state.drag.is_none() {
        if state.owns_mouse {
            keyboard.clear();
            return;
        }
        let (Some(viewport), Some(PlacementPointer { camera, ui_size, handle: Some(normalized), .. })) =
            (viewport.as_ref(), sample) else { return; };
        let Some((record_index, record)) = selected_record(
            &editor,
            &session,
            &context.browser,
            &context.candidates,
            viewport,
        ) else {
            return;
        };
        let Some(draft) = session.draft.as_ref() else { return; };
        let Ok(frame) = placement_record_frame(draft, record) else { return; };
        let frame_pose = match animation.as_deref().filter(|workbench| workbench.owns(&draft.scene_id, &record.id)) {
            Some(workbench) => {
                if !workbench.can_pose(&draft.scene_id, &record.id) {
                    return;
                }
                let Some(pose) = workbench.pose_for(record, &draft.scene_id) else { return; };
                Some(AnimationDrag::new(workbench, pose))
            }
            None => None,
        };
        let origin = if let Some(edit) = &frame_pose { Vec3::from_array(edit.pose.translation) }
            else if let Ok(origin) = placement_record_world_position(draft, record) { origin }
            else { return; };
        let Ok(source_bounds) = crate::authoring::placement_record_bounds(draft, record) else { return; };
        let Ok(local_before) = record.validated_transform(&draft.scene_id, source_bounds) else { return; };
        let world_before = frame.as_transform().to_matrix() * local_before.to_matrix();
        let basis = frame_pose.as_ref().map_or_else(|| placement_scale_basis(frame, record),
            |edit| super::scale::frame_scale_basis(edit.pose.rotation_degrees));
        let local = context.local_gizmos();
        let handle = pick_placement_handle(context.mode.mode, camera, origin, basis, normalized,
            record.building_preset_id.is_some(), frame_pose.is_none() && yaw_only(record), local)
            .filter(|handle| local || frame_pose.is_none() || handle.mode() != ViewportMode::Rotate);
        // 轴、平面和旋转环先取得其原有命中区域，灯界只接管剩余指针位置。
        let optical = if handle.is_none() && light_available && frame_pose.is_none() {
            super::light::LightGuide::new(origin, basis, record).and_then(|guide| guide.pick(camera, normalized))
        } else { None };
        let Some(handle) = capture_gizmo(&mut state, mouse, handle.or_else(|| optical.map(|(handle, _)| MoveHandle::Light(handle)))) else {
            return;
        };
        if record.building_preset_id.is_some() && context.validation.pending() {
            editor.status = "上一项建筑操作仍在校验，请等待完成后继续变换".into();
            keyboard.clear();
            return;
        }
        if record.building_preset_id.is_some()
            && controls.level_terrain
            && handle.mode() == ViewportMode::Move
        {
            editor.status = "联合整平需要真实地形表层；请用“吸附地面”，或关闭联合整平后拖动手柄".into();
            keyboard.clear();
            return;
        }
        let patch_source = match world.patch_source_snapshot(draft, record) {
            Ok(source) => source,
            Err(error) => { editor.status = format!("暂不能变换：{error}"); keyboard.clear(); return; }
        };
        if draft.manifest.world_bounds().is_none() { return; }
        let Some(start_point) = optical.map(|(_, point)| point).or_else(|| camera.ray(normalized)
            .and_then(|ray| handle_point(ray, origin, handle)))
        else {
            return;
        };
        state.drag = Some(MoveDrag {
            scene_id: draft.scene_id.clone(),
            record_index,
            structure_revision: session.placement_structure_revision,
            author_revision: session.revision,
            terrain_revision: session.terrain_revision,
            terrain_content,
            before: record.clone(),
            preview: record.clone(),
            animation: frame_pose,
            applied_world: world_before,
            frame,
            world_origin: origin,
            world_before,
            source_bounds,
            patch_source,
            formal_runtime_identity: world.group_runtime_identity(),
            handle,
            viewport_mode: context.mode.mode,
            start_point,
            start_cursor: normalized,
            camera,
            viewport_ui_size: ui_size,
            building_controls: clipmap_controls_identity(&controls),
            snapping: context.snap_settings(),
            translation_control: keyboard.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]),
            valid: true,
            preview_applied: false,
        });
        editor.status = if matches!(handle, MoveHandle::Light(_)) { format!("正在拖动 {}；Esc 取消", handle.label()) }
            else { format!("正在拖动 {}；Ctrl 吸附，Esc 取消", handle.label()) };
        keyboard.clear();
        // 同帧按下、拖动并释放也走下方的正式事务，不能等到下一帧丢掉松手事件。
        if !mouse.just_released(MouseButton::Left) { return; }
    }
    if let Some(mut drag) = state.drag.take() {
        let escaped = keyboard.just_pressed(KeyCode::Escape);
        let interrupted = !pointer.primary_active();
        keyboard.clear(); // 只消费边沿，保留 Ctrl 电平用于吸附；F12/保存/撤销不能泄漏到并行入口。
        let current = (if matches!(drag.handle, MoveHandle::Light(_)) { light_available } else { available })
            && drag.formal_runtime_current(world.runtime_status.as_deref())
            && match &drag.animation {
                Some(edit) => animation.as_deref().is_some_and(|workbench| edit.current(workbench, &drag.scene_id, &drag.before.id)),
                None => animation.as_deref().is_none_or(|workbench| !workbench.owns(&drag.scene_id, &drag.before.id)),
            }
            && session.draft.as_ref().is_some_and(|draft| drag.patch_source.as_ref()
                .is_none_or(|source| world.patch_source_current(draft, source)))
            && sample.is_some_and(|s| s.ui_size == drag.viewport_ui_size)
            && drag
                .terrain_content
                .is_none_or(|content| terrain_content == Some(content))
            && viewport
                .as_ref()
                .zip(sample.map(|s| s.camera))
                .is_some_and(|(viewport, camera)| {
                    drag_is_current(
                        &drag, &editor, &session, &context, viewport, camera, &controls,
                    )
                });
        let Some(normalized) = sample.and_then(|s| s.position).filter(|_| current && !escaped && !interrupted) else {
            world.cancel(&mut session, &drag);
            editor.status = if placements_locked { crate::ui::file_manager::BLENDER_FILE_BLOCKER }
                else { "已取消变换，恢复当前资产姿态" }.into();
            return; // owns_mouse 留到静默帧，失焦和和弦均不能立刻归还。
        };
        if drag.terrain_content.is_none() {
            drag.terrain_content = terrain_content;
        } // 首次等待可在同作者修订下绑定完整快照，此后内容换代必须取消。
        let origin = drag.world_origin;
        let Some(sample) = MoveSample::new(drag.camera, origin, drag.handle, drag.start_cursor, normalized) else {
            world.cancel(&mut session, &drag);
            editor.status = "手柄与视线接近平行，已取消变换".into();
            return;
        };
        let MoveSample { point, moved } = sample;
        drag.translation_control = keyboard.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]);
        let position = sample.translation(origin, drag.start_point, drag.handle, drag.translation_snap());
        if let Some(edit) = drag.animation.as_mut() {
            let ctrl = keyboard.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]);
            let snap = drag.snapping.active(ctrl);
            let result = match drag.handle.mode() {
                ViewportMode::Move => position.ok_or("移动位置无效".into()).map(|position| edit.translate(position)),
                ViewportMode::Rotate => edit.rotate(drag.handle, drag.camera, origin, drag.start_cursor, normalized, moved,
                    if snap { drag.snapping.rotation_degrees } else { 0.0 }),
                ViewportMode::Scale => edit.scale(drag.handle, drag.camera, origin, drag.start_cursor,
                    if moved { normalized } else { drag.start_cursor },
                    if snap && moved { drag.snapping.scale_factor } else { 0.0 }),
                _ => unreachable!("变换手柄只属于移动、旋转、缩放"),
            };
            // 动画手势只发布帧姿势供预览。松手后写入临时姿势，原摆放和历史只由各自的命令拥有。
            if mouse.pressed(MouseButton::Left) {
                if let Err(error) = result { editor.status = error; }
                state.drag = Some(drag);
            } else if mouse.just_released(MouseButton::Left) && result.is_ok()
                && let Some(edit) = drag.animation.take()
                && let Some(workbench) = animation.as_deref_mut()
                && edit.publish(workbench, &drag.scene_id, &drag.before.id)
            {
                editor.status = "已调整当前帧姿势，可插入关键帧".into();
            }
            return;
        }
        let sampler = if drag.before.terrain_patch.is_none()
            && (drag.before.height_mode.follows_terrain() || drag.before.terrain_binding.is_some())
            && drag.before.building_preset_id.is_none()
            && drag.handle.mode() == ViewportMode::Move
        {
            session.draft.as_ref().and_then(|draft| {
                PlacementTerrainSampler::from_sources(
                    draft,
                    clipmap.as_deref(),
                    session.terrain_revision,
                )
                .ok()
            })
        } else {
            None
        };
        let previous = (
            drag.preview.translation,
            drag.preview.terrain_offset,
            placement_rotation(&drag.preview),
            drag.preview.scale,
            crate::authoring::local_lights::parameters(&drag.preview.asset_target),
        );
        let was_valid = drag.valid;
        let snapping = drag.snapping.active(keyboard.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]));
        let candidate = match drag.handle {
            MoveHandle::Light(handle) => super::light::update(&mut drag, handle, normalized, moved),
            MoveHandle::RotationY => {
                let step = if drag.before.building_preset_id.is_some() {
                    90.0
                } else if snapping {
                    drag.snapping.rotation_degrees
                } else {
                    0.0
                };
                let patch = drag.before.terrain_patch.is_some();
                let base = if patch { 0.0 } else { drag.before.yaw_degrees };
                let yaw = if moved {
                    rotation_yaw(
                        base,
                        origin,
                        drag.start_point,
                        point,
                        step,
                    )
                } else {
                    Some(base)
                };
                yaw.ok_or_else(|| "指针接近旋转轴心，角度无法确定".to_owned())
                    .and_then(|yaw| if patch { update_world_rotation(&mut drag, yaw) }
                        else { drag.preview.yaw_degrees = yaw; Ok(()) })
            }
            MoveHandle::AnimationRotation(constraint) => {
                let before = placement_rotation(&drag.before);
                let step = if snapping { drag.snapping.rotation_degrees.to_radians() } else { 0.0 };
                if moved {
                    rotation_delta(*drag.camera, drag.start_cursor, normalized, origin, constraint)
                        .and_then(|(axis, angle)| {
                            // 保留原世界 Y 朝向的绝对吸附，其它轴吸附本笔拖动的转角。
                            let base = if constraint == MoveConstraint::Y { drag.before.yaw_degrees.to_radians() } else { 0.0 };
                            let angle = snapped_rotation_delta(angle, base, step);
                            set_placement_rotation(&mut drag.preview, Quat::from_axis_angle(axis, angle) * before)
                        })
                } else {
                    // 无变化恢复原持久化表示，避免四元数往返产生舍入并清掉 redo。
                    drag.preview.yaw_degrees = drag.before.yaw_degrees;
                    drag.preview.editor = drag.before.editor.clone();
                    Ok(())
                }
            }
            handle if handle.mode() == ViewportMode::Scale => {
                let scale = if moved {
                    scale_values(drag.camera, origin, placement_scale_basis(drag.frame, &drag.before),
                        drag.start_cursor, normalized, handle, drag.before.scale,
                        if snapping { drag.snapping.scale_factor } else { 0.0 })
                } else {
                    Some(drag.before.scale)
                };
                scale
                    .ok_or_else(|| "资产原缩放或目标倍率无效".to_owned())
                    .map(|scale| drag.preview.scale = scale)
            }
            _ => position
                .ok_or_else(|| "移动位置无效".to_owned())
                .and_then(|position| update_preview(&mut drag, position, sampler.as_ref())),
        }; // 三类手柄只改自己的标量；旋转和缩放不重采样高度或覆盖离地偏移。
        drag.valid = candidate.is_ok();
        let preview_changed = !was_valid || previous != (drag.preview.translation, drag.preview.terrain_offset,
            placement_rotation(&drag.preview), drag.preview.scale, crate::authoring::local_lights::parameters(&drag.preview.asset_target));
        if let Err(error) = candidate {
            if drag.handle.mode() == ViewportMode::Move
                && let Some(snapshot) = clipmap
                    .as_ref()
                    .and_then(|surface| surface.snapshot.as_ref())
                    .filter(|snapshot| {
                        snapshot.scene_id == drag.scene_id
                            && snapshot.authoring_height_revision() == Some(drag.terrain_revision)
                    })
            {
                let position = position.unwrap_or(origin);
                let _ = snapshot.request_authoritative_rect(
                    position.xz() - Vec2::splat(0.01),
                    position.xz() + Vec2::splat(0.01),
                ); // 复用已有有界高度页通道，不创建新的任务槽。
            }
            editor.status = format!("暂不能变换：{error}；松手将取消");
        } else if preview_changed && (mouse.pressed(MouseButton::Left) || drag.before.building_preset_id.is_some()) {
            // 普通对象在松手帧由 commit 校验并同步一次。提前预览会让提交查不到尚未生成的根，
            // 再生成一份重叠的模型。建筑则要保留最终预览，等待异步校验。
            if let Err(error) = world.preview(&mut session, &drag.preview) {
                drag.valid = false;
                editor.status = format!("变换预览失败：{error}");
            } else {
                drag.preview_applied = true;
                // 原World已通过完整记录/源父校验；失败分支必须保留上次实际显示的矩阵。
                drag.applied_world = drag.frame.as_transform().to_matrix()
                    * Mat4::from_scale_rotation_translation(
                        Vec3::from_array(drag.preview.scale),
                        placement_rotation(&drag.preview),
                        Vec3::from_array(drag.preview.translation),
                    );
            }
        }
        if mouse.pressed(MouseButton::Left) && drag.valid && preview_changed {
            let [x, y, z] = drag.preview.translation;
            let label = if matches!(drag.handle, MoveHandle::Light(_)) {
                "灯光预览"
            } else if drag.handle.mode() == ViewportMode::Rotate {
                "旋转预览"
            } else if drag.handle.mode() == ViewportMode::Scale {
                "缩放预览"
            } else if drag.before.building_preset_id.is_some() {
                "建筑移动预览"
            } else {
                "移动预览"
            };
            let detail = match drag.handle {
                MoveHandle::Light(handle) => handle.value(&drag.preview).map_or_else(String::new, |v| format!("{v:.2}")),
                MoveHandle::RotationY => format!("{:.1}°", drag.preview.yaw_degrees),
                MoveHandle::AnimationRotation(_) => {
                    let (x, y, z) = placement_rotation(&drag.preview).to_euler(EulerRot::XYZ);
                    format!("({:.1}°, {:.1}°, {:.1}°)", x.to_degrees(), y.to_degrees(), z.to_degrees())
                }
                handle if handle.mode() == ViewportMode::Scale => {
                    let [a, b, c] = drag.preview.scale;
                    format!("({a:.3}, {b:.3}, {c:.3})")
                }
                _ => format!("({x:.3}, {y:.3}, {z:.3})"),
            };
            editor.status = format!("{label} {}：{detail}；Esc 取消", drag.handle.label());
        } // 高度页到达后恢复有效预览时必须清除旧等待提示，不能仍告知用户“松手将取消”。
        if !mouse.pressed(MouseButton::Left) {
            if !mouse.just_released(MouseButton::Left) || !drag.valid {
                world.cancel(&mut session, &drag);
                editor.status = "目标尚未就绪，已取消变换并恢复姿态".into();
            } else if drag.before.building_preset_id.is_some() {
                if drag.preview.translation != drag.before.translation
                    || drag.preview.yaw_degrees != drag.before.yaw_degrees
                {
                    let target = BuildingEditTarget {
                        scene_id: drag.scene_id.clone(),
                        placement_id: drag.before.id.clone(),
                        record_index: drag.record_index,
                        structure_revision: drag.structure_revision,
                        author_revision: drag.author_revision,
                    };
                    let request = if drag.handle == MoveHandle::RotationY {
                        BuildingEditRequest::RotateTo {
                            target: target.clone(),
                            yaw_degrees: drag.preview.yaw_degrees,
                        }
                    } else {
                        BuildingEditRequest::Relocate {
                            target: target.clone(),
                            world_xz: Vec3::from_array(drag.preview.translation).xz(),
                            terrain_hit: None,
                        }
                    };
                    buildings.write(request);
                    state.pending_building = Some(PendingBuildingMove { target, drag });
                    editor.status = "建筑候选已提交；通过地基与重叠校验后采用姿态".into();
                } else {
                    world.cancel(&mut session, &drag);
                    editor.status = "姿态未变化".into();
                }
            } else {
                match world.commit(&mut session, &mut editor, drag) {
                    Ok(true) => editor.status = "已更新资产变换；本次拖动可撤销".into(),
                    Ok(false) => editor.status = "姿态未变化".into(),
                    Err(error) => editor.status = format!("变换未应用：{error}"),
                }
            }
            return;
        }
        state.drag = Some(drag);
    }
}

/// 悬停、主键捕获及和弦拒绝对全部普通对象使用同一入口。
fn capture_gizmo(state: &mut PlacementMoveState, mouse: &ButtonInput<MouseButton>,
    handle: Option<MoveHandle>) -> Option<MoveHandle> {
    state.hover = handle;
    if mouse.just_pressed(MouseButton::Left)
        && !mouse.any_pressed([MouseButton::Right, MouseButton::Middle])
        && let Some(handle) = handle
    {
        state.capture_mouse();
        Some(handle)
    } else {
        None
    }
}
