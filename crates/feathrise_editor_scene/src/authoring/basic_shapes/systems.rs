//! 统一网格入口消费：打开面板不切文档，坐标创建直接采用，点放才切回场景。

use super::{CUBOID_SELECTION, placement::is_cuboid_selection, resources::BasicShapeState};
use crate::{
    authoring::{EditorAuthoringSession, edit, is_builtin_mesh},
    resources::{SceneEditorNumericScrubMouseGuard, SceneEditorSettingsState, SceneEditorState},
    types::EditorTool,
    ui::{
        gltf_browser::EditorGltfBrowserState,
        sidebars::{EditorLeftSidebarTab, SceneEditorSidebarState},
        terrain_objects::TerrainObjectsEditorState,
        vegetation_preset_editor::{PresetWorkspaceTab, VegetationPresetEditorState},
    },
    viewport::modes::{ViewportMode, ViewportModeState},
};
use bevy::{prelude::*, window::PrimaryWindow};

#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct CreationContext<'w, 's> {
    files: Option<Res<'w, crate::ui::file_manager::FileWriteReservations>>,
    commands: Commands<'w, 's>,
    asset_server: Res<'w, AssetServer>,
    layers: crate::ui::collision_layers::LayerSelection<'w>,
    browser: ResMut<'w, EditorGltfBrowserState>,
    selection: Option<ResMut<'w, crate::resources::EditorViewportSelectionState>>,
    placements: Option<ResMut<'w, crate::viewport::multi_select::PlacementSelectionSet>>,
    candidates: Option<ResMut<'w, crate::viewport::LayerCandidateState>>,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn control_menu(
    mut state: ResMut<BasicShapeState>,
    mut editor: ResMut<SceneEditorState>,
    mut session: ResMut<EditorAuthoringSession>,
    mut keyboard: ResMut<ButtonInput<KeyCode>>,
    guard: Res<SceneEditorNumericScrubMouseGuard>,
    settings: Option<Res<SceneEditorSettingsState>>,
    mut workspace: ResMut<VegetationPresetEditorState>,
    mut mode: ResMut<ViewportModeState>,
    mut sidebar: ResMut<SceneEditorSidebarState>,
    meshes: Res<TerrainObjectsEditorState>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut context: CreationContext,
) {
    state.captured_this_frame = false;
    let open_requested = std::mem::take(&mut state.request_menu);
    let request = state.creation_request.take();
    let request_identity = state.creation_identity.take();
    let cancel_requested = std::mem::take(&mut state.cancel_requested);
    if !is_cuboid_selection(&editor) {
        state.placement_target = None;
        state.placement_identity = None; // 完成一次创建后的修订不应阻塞下一次添加。
    }
    let available = editor.open
        && !editor.close_requested && !editor.save_requested
        && !editor.scene_transition_in_progress && editor.pending_scene_transition.is_none()
        && !editor.new_scene_dialog_open && !editor.suppress_world_pick_this_frame
        && !editor.unsaved_changes_confirmation_open() && !session.saving
        && !settings.as_ref().is_some_and(|state| state.open || state.owns_mouse_this_frame)
        && !windows.single().is_ok_and(|window| !window.focused)
        && session.draft.as_ref().is_some_and(|draft| editor.selected_scene_id.as_ref() == Some(&draft.scene_id));
    let stale = state.placement_identity.is_some() && (state.placement_target(&session).is_none()
        || !context.layers.available(state.placement_layer)
        || !meshes.creation_source.is_builtin()
        || state.placement_target.as_ref().is_some_and(|target|
            matches!(target, feathrise_scene_content::ScenePlacementAssetTarget::EditableMesh { geometry, .. } if geometry.is_open())
                != (meshes.creation_source == crate::ui::terrain_objects::CreationSource::Plane))
        || meshes.placement_mode != crate::ui::terrain_objects::CreationPlacementMode::Viewport
        || workspace.active_tab != PresetWorkspaceTab::Scene);
    if !available || stale {
        if is_cuboid_selection(&editor) {
            cancel(&mut state, &mut editor, &mut mode);
        }
        return; // 请求和点放身份都不能跨场景/作者换代或模态保护延迟采用。
    }
    if (cancel_requested || keyboard.just_pressed(KeyCode::Escape)) && is_cuboid_selection(&editor) {
        cancel(&mut state, &mut editor, &mut mode);
        keyboard.clear_just_pressed(KeyCode::Escape);
        return; // 这次Esc只取消点放，不继续关闭中央文档或F12。
    }
    if open_requested && !guard.blocked() {
        sidebar.left = EditorLeftSidebarTab::Meshes;
        sidebar.right = EditorLeftSidebarTab::Meshes.work_page();
        state.captured_this_frame = true;
    }
    let Some(request) = request else { return; };
    // 面板已经核验按钮资格；释放帧的公共鼠标门可能正由该按钮自身持有，不能二次拒收。
    if !request.target.is_builtin() || request.target.validate().is_err()
        || request.position.is_some_and(|point| !point.is_finite())
        || !session.draft.as_ref().is_some_and(|draft| request_identity.as_ref() == Some(&(draft.scene_id.clone(), session.revision)))
    {
        return;
    }
    if context.files.as_ref().is_some_and(|files| files.blocks_scene_placements(&session)) {
        editor.status = crate::ui::file_manager::BLENDER_FILE_BLOCKER.into();
        return;
    }
    if !context.layers.available(request.layer) {
        editor.status = "该碰撞层已删除或正在删除，请重新选择".into();
        return;
    }
    state.captured_this_frame = true; // 创建按钮的释放不能同时落到视口。
    state.work_plane = None;
    if let Some(position) = request.position {
        let is_wind_zone = super::super::wind_zones::parameters(&request.target).is_some();
        let is_effect = request.target.is_builtin() && !is_builtin_mesh(&request.target);
        if let Some(id) = edit::create_builtin_at(&mut context.commands, &context.asset_server,
            &mut editor, &mut session, request.target, request.layer, position)
        {
            super::select_created(id, &session, &mut context.browser, context.placements.as_deref_mut(), context.candidates.as_deref_mut());
            if let Some(selection) = context.selection.as_deref_mut() { selection.clear_vegetation_selection(); }
            sidebar.reveal_scene_properties();
            // 无网格对象创建后即可用公共手柄编辑。风区的尺寸与风向也由变换携带。
            mode.mode = if is_wind_zone { ViewportMode::Transform }
                else if is_effect { ViewportMode::Move } else { ViewportMode::Select };
            editor.placement_transform_enabled = is_effect;
            state.placement_target = None;
            state.placement_identity = None;
        }
        return; // 世界中心坐标直接采用，保留当前中央文档与未保存文本。
    }
    let draft = session.draft.as_ref().expect("上方资格已经确认草稿");
    state.placement_identity = Some((draft.scene_id.clone(), session.revision));
    let label = super::creation_label(&request.target);
    state.placement_layer = request.layer;
    state.placement_target = Some(request.target); // 后续面板调整不得改写已武装点放的规格。
    editor.selected_asset = Some(CUBOID_SELECTION.into());
    editor.tool = EditorTool::PlaceAsset;
    editor.domain_brush_active = false;
    editor.placement_transform_enabled = false;
    mode.mode = ViewportMode::Edit;
    sidebar.left = EditorLeftSidebarTab::Meshes;
    sidebar.observed_tool = EditorTool::PlaceAsset;
    sidebar.right = EditorLeftSidebarTab::Meshes.work_page();
    workspace.active_tab = PresetWorkspaceTab::Scene;
    workspace.touch_ui();
    editor.status = if super::placement::work_plane_is_available(&session) {
        format!("添加{label}：当前为空场景，底面贴Y=0工作平面；左键放置，Esc取消")
    } else {
        format!("添加{label}：按当前规格预览，底面贴地；左键放置，Esc取消")
    };
}

fn cancel(state: &mut BasicShapeState, editor: &mut SceneEditorState, mode: &mut ViewportModeState) {
    let label = state.placement_target.as_ref().map(super::creation_label).unwrap_or("网格");
    state.placement_target = None;
    state.placement_identity = None;
    state.work_plane = None;
    state.captured_this_frame = true;
    editor.tool = EditorTool::Inspect;
    editor.selected_asset = None;
    editor.placement_transform_enabled = false;
    mode.mode = ViewportMode::Select;
    editor.status = format!("已取消添加{label}");
}
