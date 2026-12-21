//! 把现有作者相机、工具模式和笔刷预览借给地点表单，不持有规则记录或正文。
use crate::{
    authoring::EditorAuthoringSession,
    resources::SceneEditorState,
    types::EditorTool,
    ui::{
        gameplay_sidebar::{GameplaySidebarPage, GameplaySidebarState},
        sidebars::{EditorLeftSidebarTab, SceneEditorSidebarState},
    },
    viewport::{
        SceneEditorBrushGizmos,
        modes::{ViewportMode, ViewportModeState},
        plane_pointer::PlanePointer,
    },
};
use bevy::prelude::*;
use feathrise_editor_core::{PresetWorkspaceState, PresetWorkspaceTab};
use feathrise_editor_documents_model::session::rules::{LocationViewport, RulesStage};

pub(super) fn install(app: &mut App) {
    app.configure_sets(
        Update,
        (RulesStage::Sample, RulesStage::Pick, RulesStage::Finish)
            .chain()
            .after(crate::SceneEditorSystemSet::Input)
            .before(crate::viewport::modes::sync_mode),
    )
    .add_systems(
        Update,
        sample
            .in_set(RulesStage::Sample)
            .run_if(|view: Option<Res<LocationViewport>>| view.is_some_and(|v| v.active.is_some())),
    )
    .add_systems(
        Update,
        finish
            .in_set(RulesStage::Finish)
            .run_if(|editor: Res<SceneEditorState>| editor.tool == EditorTool::LocationRegion),
    );
}

fn sample(
    mut view: ResMut<LocationViewport>,
    mut editor: ResMut<SceneEditorState>,
    mut mode: ResMut<ViewportModeState>,
    sidebar: Res<SceneEditorSidebarState>,
    pages: Res<GameplaySidebarState>,
    workspace: Res<PresetWorkspaceState>,
    session: Res<EditorAuthoringSession>,
    pointer: PlanePointer,
    model: Option<Res<crate::workbench::WorkbenchModel>>,
) {
    view.bounds = None;
    view.point = None;
    if !editor.open
        || editor.close_requested
        || editor.scene_transition_in_progress
        || editor.pending_scene_transition.is_some()
        || editor.selected_scene_id != view.active
        || session.draft.as_ref().map(|d| &d.scene_id) != view.active.as_ref()
        || !sidebar.tool_page_visible(EditorLeftSidebarTab::Gameplay)
        || pages.page != GameplaySidebarPage::Locations
        || workspace.active_tab != PresetWorkspaceTab::Scene
    {
        view.active = None;
        return;
    }
    if std::mem::take(&mut view.starting) {
        mode.mode = ViewportMode::Edit;
        editor.tool = EditorTool::LocationRegion;
        editor.status = "地点区域 · 在视口点击第一个角，Esc 取消".into();
    } else if mode.mode != ViewportMode::Edit || editor.tool != EditorTool::LocationRegion {
        view.active = None;
        return;
    }
    if !mode.pointer_over_controls
        && !editor.new_scene_dialog_open
        && !editor.unsaved_changes_confirmation_open()
        && !model.is_some_and(|m| m.modal || m.busy)
    {
        view.point = pointer.on_plane(view.bottom);
    }
}

fn finish(
    view: Res<LocationViewport>,
    mut editor: ResMut<SceneEditorState>,
    mut mode: ResMut<ViewportModeState>,
    mut gizmos: Gizmos<SceneEditorBrushGizmos>,
) {
    if view.active.is_none() {
        editor.tool = EditorTool::Inspect;
        if mode.mode == ViewportMode::Edit {
            mode.mode = ViewportMode::Select;
        }
    } else if let Some((min, max)) = view.bounds {
        gizmos.cube(
            Transform::from_translation(min * 0.5 + max * 0.5).with_scale(max - min),
            Color::srgb(0.20, 0.86, 0.85),
        );
    }
}
