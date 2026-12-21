//! 试听与滑杆共用当前预览身份、可见宿主和全局作者输入门。

use super::super::{
    AssetPreviewWorkspace, DocumentState,
    types::{AssetPreviewContent, AssetPreviewState},
};
use crate::{resources::*, ui::sidebars::*};
use bevy::{ecs::system::SystemParam, prelude::*, window::PrimaryWindow};
use feathrise_editor_core::PresetWorkspaceState;
use feathrise_editor_scene_model::audio::AudioHost;

#[derive(SystemParam)]
pub(super) struct AudioContext<'w, 's> {
    pub editor: Res<'w, SceneEditorState>,
    pub sidebar: Res<'w, SceneEditorSidebarState>,
    pub workspace: Res<'w, PresetWorkspaceState>,
    pub layout: Option<Res<'w, SceneEditorLayoutState>>,
    pub numeric: Option<Res<'w, feathrise_editor_ui::ActiveNumericInputScrub>>,
    pub settings: Option<Res<'w, SceneEditorSettingsState>>,
    pub browser: Option<Res<'w, SceneBrowserState>>,
    pub deletion: Option<Res<'w, SceneDeletionTask>>,
    pub external: Option<Res<'w, crate::authoring::TerrainExternalChangeState>>,
    pub scene_drag: Option<Res<'w, SceneBrowserDragState>>,
    pub text: Option<Res<'w, EditorTextInputGuard>>,
    pub windows: Query<'w, 's, &'static Window, With<PrimaryWindow>>,
}

/// 输入后可能切换文件或打开模态，任务阶段重新采样。稳定帧不克隆路径或媒体会话。
pub(super) fn publish(
    context: AudioContext,
    documents: Res<DocumentState>,
    preview: Res<AssetPreviewState>,
    media: Res<AssetPreviewWorkspace>,
    mut host: ResMut<AudioHost>,
) {
    if host.asset_root != documents.asset_root() {
        host.asset_root = documents.asset_root().to_path_buf();
    }
    host.open = context.editor.open && !context.editor.close_requested;
    host.owner = context.owner(&preview, &media);
    host.input_allowed = context
        .numeric
        .as_ref()
        .is_none_or(|active| active.entity.is_none())
        && context
            .scene_drag
            .as_ref()
            .is_none_or(|drag| !drag.blocks_other_mouse() && drag.press.is_none())
        && context
            .text
            .as_ref()
            .is_none_or(|guard| !guard.block_shortcuts);
}

impl AudioContext<'_, '_> {
    fn owner(
        &self,
        preview: &AssetPreviewState,
        media: &AssetPreviewWorkspace,
    ) -> Option<Option<u64>> {
        if !self.editor.open
            || self.editor.close_requested
            || self.editor.new_scene_dialog_open
            || self.editor.pending_scene_transition.is_some()
            || self.editor.unsaved_changes_confirmation_open()
            || !matches!(preview.content, AssetPreviewContent::Audio { .. })
            || self.settings.as_ref().is_some_and(|state| state.open)
            || self
                .browser
                .as_ref()
                .is_some_and(|state| state.dialog.is_some())
            || self
                .deletion
                .as_ref()
                .is_some_and(|state| state.confirmation.is_some())
            || self
                .external
                .as_ref()
                .is_some_and(|state| state.modal_open())
            || self
                .windows
                .single()
                .ok()
                .is_some_and(|window| !window.focused)
        {
            return None;
        }
        if media.active(self.workspace.active_tab) {
            return media
                .expanded
                .as_ref()
                .filter(|tab| preview.selected_path.as_deref() == Some(tab.path.as_str()))
                .map(|tab| Some(tab.id));
        }
        (self.sidebar.right == EditorRightSidebarTab::Assets
            && self
                .layout
                .as_ref()
                .is_none_or(|state| state.inspector_shown())
            && preview.selected_path == self.editor.selected_asset)
            .then_some(None)
    }
}
