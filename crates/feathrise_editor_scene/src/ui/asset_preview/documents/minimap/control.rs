//! 只核对窗口、工作区和模态授权，滚动和拖动由文档插件统一处理。

use super::super::{
    components::DocumentMinimapRail,
    resources::DocumentState,
    types::{Document, ViewMode},
};
use crate::{resources::*, ui::systems::EDITOR_SCROLL_LINE_HEIGHT};
use bevy::{
    ecs::system::SystemParam, input::mouse::MouseWheel, prelude::*, ui::RelativeCursorPosition,
    window::PrimaryWindow,
};
use feathrise_editor_core::{EditorSettings, editor_scroll_delta};
use feathrise_editor_core::{PresetWorkspaceState, PresetWorkspaceTab};
use feathrise_editor_documents_model::visuals::{
    DocumentViews,
    minimap::{MinimapPointer, MinimapTrack},
};
use feathrise_editor_ui::UiInteraction;

#[derive(SystemParam)]
pub(in super::super) struct InputContext<'w, 's> {
    editor: Res<'w, SceneEditorState>,
    workspace: Res<'w, PresetWorkspaceState>,
    guard: Res<'w, SceneEditorNumericScrubMouseGuard>,
    numeric: Option<Res<'w, feathrise_editor_ui::ActiveNumericInputScrub>>,
    settings: Option<Res<'w, SceneEditorSettingsState>>,
    preferences: Option<Res<'w, EditorSettings>>,
    browser: Option<Res<'w, SceneBrowserState>>,
    deletion: Option<Res<'w, SceneDeletionTask>>,
    external: Option<Res<'w, crate::TerrainExternalChangeState>>,
    scene_drag: Option<Res<'w, SceneBrowserDragState>>,
    windows: Query<'w, 's, (Entity, &'static Window), With<PrimaryWindow>>,
}

pub(in super::super) fn handle_input(
    mut wheels: MessageReader<MouseWheel>,
    documents: Res<DocumentState>,
    context: InputContext,
    views: Res<DocumentViews>,
    pointer: MinimapPointer,
    rails: Query<
        (&ComputedNode, &RelativeCursorPosition, &UiInteraction),
        With<DocumentMinimapRail>,
    >,
) {
    let state = &pointer.state;
    let window = context.windows.single().ok();
    // 即使被模态或鼠标门阻塞也消费消息，恢复时不重放旧滚轮。
    let preferences = context.preferences.as_deref();
    let delta: f32 = wheels
        .read()
        .filter(|event| window.is_some_and(|(entity, _)| event.window == entity))
        .map(|event| {
            editor_scroll_delta(preferences, event.unit, event.y, EDITOR_SCROLL_LINE_HEIGHT)
        })
        .sum();
    let enabled = state.shown
        && documents.visible
        && documents.in_center()
        && context.workspace.active_tab == PresetWorkspaceTab::Document
        && context.editor.open
        && !context.editor.close_requested
        && !context.editor.new_scene_dialog_open
        && context.editor.pending_scene_transition.is_none()
        && context.settings.as_ref().is_none_or(|item| !item.open)
        && context
            .browser
            .as_ref()
            .is_none_or(|item| item.dialog.is_none())
        && context
            .deletion
            .as_ref()
            .is_none_or(|item| item.confirmation.is_none())
        && context
            .external
            .as_ref()
            .is_none_or(|item| !item.modal_open())
        && context
            .numeric
            .as_ref()
            .is_none_or(|item| item.entity.is_none())
        && context
            .scene_drag
            .as_ref()
            .is_none_or(|item| !item.blocks_other_mouse())
        && window.is_some_and(|(_, window)| window.focused)
        && (state.drag.is_some() || !context.guard.blocked());
    let identity = documents
        .current()
        .filter(|doc| enabled && doc.mode == ViewMode::Edit)
        .map(Document::view_revision);
    let track = rails
        .single()
        .ok()
        .map(|(rail, cursor, interaction)| MinimapTrack {
            rail,
            cursor,
            interacted: *interaction != UiInteraction::None,
        });
    (views.pointer)(identity, delta, track, pointer);
}
