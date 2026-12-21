use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use feathrise_editor_ui::ActiveNumericInputScrub;

use super::types::*;
use crate::authoring::TerrainExternalChangeState;
use crate::resources::{SceneBrowserDragState, SceneBrowserState, SceneDeletionTask, SceneEditorNumericScrubMouseGuard, SceneEditorState};
use crate::ui::sidebars::{EditorRightSidebarTab, SceneEditorSidebarState};

#[derive(SystemParam)]
pub(super) struct PreviewInputContext<'w, 's> {
    animation: Option<Res<'w, super::animation::AnimationEditorState>>,
    rigging: Option<Res<'w, super::rigging::RiggingState>>,
    external: Option<Res<'w, crate::game_authoring::ExternalAssetPreviewRequest>>,
    tool_hosts: Query<'w, 's, &'static crate::game_authoring::DomainToolPreviewHost>,
    editor: Res<'w, SceneEditorState>,
    sidebar: Res<'w, SceneEditorSidebarState>,
    layout: Option<Res<'w, crate::resources::SceneEditorLayoutState>>,
    central: Option<Res<'w, super::AssetPreviewWorkspace>>,
    workspace: Option<Res<'w, feathrise_editor_core::PresetWorkspaceState>>,
    settings: Option<Res<'w, crate::resources::SceneEditorSettingsState>>,
    numeric: Res<'w, SceneEditorNumericScrubMouseGuard>,
    active_numeric: Res<'w, ActiveNumericInputScrub>,
    scene_drag: Res<'w, SceneBrowserDragState>,
    browser: Res<'w, SceneBrowserState>,
    deletion: Res<'w, SceneDeletionTask>,
    conflict: Res<'w, TerrainExternalChangeState>,
    windows: Query<'w, 's, (Entity, &'static Window), With<PrimaryWindow>>,
}

/// 只采样工作台的输入归属，工具不能借隐藏的资产页接管指针。
pub(super) fn control_asset_preview(
    context: PreviewInputContext,
    state: Res<AssetPreviewState>,
    mut input: ResMut<feathrise_editor_scene_model::preview::ImageInput>,
) {
    let ready = matches!(state.content, AssetPreviewContent::Image { phase: AssetPreviewPhase::Ready, .. });
    let window = context.windows.single().ok();
    let central = context.central.as_ref().zip(context.workspace.as_ref()).is_some_and(|(media, workspace)| {
        media.active(workspace.active_tab) && media.expanded.as_ref().is_some_and(|entry| state.selected_path.as_deref() == Some(entry.path.as_str()))
    });
    let tool_page = context.external.as_ref().filter(|external| external.active)
        .and_then(|external| external.host).and_then(|host| context.tool_hosts.get(host).ok());
    let preview_page_visible = tool_page.map_or(context.sidebar.right == EditorRightSidebarTab::Scene,
        |host| context.sidebar.tool_page_visible(crate::ui::sidebars::EditorLeftSidebarTab::Domain(host.0)));
    let enabled = context.editor.open
        && (central || context.layout.as_ref().is_none_or(|layout| layout.inspector_shown()))
        && (central || if state.external_preview.is_some() { preview_page_visible } else { context.sidebar.right == EditorRightSidebarTab::Assets })
        && (central || state.selected_path == context.editor.selected_asset || state.external_preview.is_some())
        && ready && (!central || context.central.as_ref().is_none_or(|media| !media.restore_view))
        && !context.editor.close_requested && context.editor.pending_scene_transition.is_none()
        && context.settings.as_ref().is_none_or(|state| !state.open)
        && !context.editor.new_scene_dialog_open && context.browser.dialog.is_none()
        && context.deletion.confirmation.is_none() && !context.conflict.modal_open()
        && !context.scene_drag.blocks_other_mouse() && context.scene_drag.press.is_none()
        && context.active_numeric.entity.is_none() && window.is_some_and(|(_, window)| window.focused)
        && !context.animation.as_ref().is_some_and(|state| state.owns_mouse())
        && !context.rigging.as_ref().is_some_and(|state| state.owns_mouse());
    input.set_if_neq(feathrise_editor_scene_model::preview::ImageInput {
        enabled, blocked: context.numeric.blocked(), window: window.map(|(id, _)| id),
    });
}

#[cfg(test)]
use feathrise_editor_asset_preview::testing::{image_gesture, sync_asset_preview_view};
#[cfg(test)]
use bevy::{input::mouse::{MouseMotion, MouseScrollUnit, MouseWheel}, ui::RelativeCursorPosition};
#[cfg(test)]
#[path = "navigation_tests.rs"]
mod tests;
