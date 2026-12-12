//! 工程目录的选择与开启；文件只发布文档意图，不把源码当作场景资产。

use super::{components::*, resources::{ProjectBrowserState, ProjectFileViewport}, types::*, window};
use crate::{
    asset_catalog::{EditorAssetCatalog, project_files::{EditorProjectFileCatalog, ProjectFileNavigation}},
    resources::*, ui::{asset_preview::OpenProjectDocument, file_activation::{FileActivationClick, opens_row}, sidebars::SceneEditorSidebarState},
};
use bevy::{ecs::system::SystemParam, prelude::*};
use feathrise_editor_core::ProjectInputSettings;
use feathrise_editor_ui::EditorButtonClick;

#[derive(SystemParam)]
pub(super) struct BrowserInputGate<'w, 's> {
    sidebar: Res<'w, SceneEditorSidebarState>,
    layout: Res<'w, SceneEditorLayoutState>,
    mouse: Res<'w, SceneEditorNumericScrubMouseGuard>,
    hosted: Option<Res<'w, crate::workbench::WorkbenchModel>>,
    windows: Query<'w, 's, &'static Window>,
    settings: Option<Res<'w, SceneEditorSettingsState>>,
    scenes: Option<Res<'w, SceneBrowserState>>,
    deletion: Option<Res<'w, SceneDeletionTask>>,
    conflict: Option<Res<'w, crate::authoring::TerrainExternalChangeState>>,
}

impl BrowserInputGate<'_, '_> {
    pub(super) fn available(&self, editor: &SceneEditorState) -> bool {
        !self.mouse.blocked() && self.context_available(editor)
    }

    pub(super) fn context_available(&self, editor: &SceneEditorState) -> bool {
        editor.open && !editor.close_requested && !editor.new_scene_dialog_open
            && editor.pending_scene_transition.is_none() && !editor.unsaved_changes_confirmation_open()
            && self.sidebar.assets_browser_visible() && self.layout.content_shown()
            && !self.windows.iter().any(|window| !window.focused)
            && !self.hosted.as_ref().is_some_and(|model| !model.visible || model.modal || model.busy)
            && !self.settings.as_ref().is_some_and(|settings| settings.open)
            && !self.scenes.as_ref().is_some_and(|scenes| scenes.dialog.is_some())
            && !self.deletion.as_ref().is_some_and(|deletion| deletion.confirmation.is_some())
            && !self.conflict.as_ref().is_some_and(|conflict| conflict.modal_open())
    }
}

pub(super) fn update_active(
    editor: Res<SceneEditorState>,
    state: Res<ProjectBrowserState>,
    sidebar: Res<SceneEditorSidebarState>,
    layout: Res<SceneEditorLayoutState>,
    mut files: ResMut<EditorProjectFileCatalog>,
) {
    let active = editor.open && !editor.close_requested && sidebar.assets_browser_visible()
        && layout.content_shown() && state.view == ProjectBrowserView::ProjectFiles;
    if files.active != active { files.active = active; }
}

pub(super) fn files(
    gate: BrowserInputGate,
    state: Res<ProjectBrowserState>,
    editor: Res<SceneEditorState>,
    mut catalog: ResMut<EditorProjectFileCatalog>,
    mut assets: ResMut<EditorAssetCatalog>,
    viewport: Res<ProjectFileViewport>,
    scrolls: Query<(&ProjectBrowserContent, &ScrollPosition)>,
    buttons: Query<(&EditorButtonClick, &ProjectFileActionButton), Changed<EditorButtonClick>>,
    rows: Query<(&EditorButtonClick, &ProjectFileRow), Changed<EditorButtonClick>>,
    time: Option<Res<Time<Real>>>,
    documents: Option<Res<crate::ui::asset_preview::DocumentState>>,
    settings: Option<Res<ProjectInputSettings>>,
    mut last_click: Local<Option<FileActivationClick<(usize, u64, u64)>>>,
    mut open: Option<ResMut<Messages<OpenProjectDocument>>>,
) {
    if state.view != ProjectBrowserView::ProjectFiles || !gate.available(&editor) {
        *last_click = None;
        return;
    }
    for (click, button) in &buttons {
        if !click.is_clicked() { continue; }
        let navigation = match button.0 {
            ProjectFileAction::Up => ProjectFileNavigation::Up,
            ProjectFileAction::Refresh => ProjectFileNavigation::Refresh,
        };
        assets.cancel_pending_reveal();
        catalog.navigate(navigation);
        *last_click = None;
    }
    if catalog.is_loading() { *last_click = None; return; } // 新请求完成前不接受旧行的迟到释放。
    let Some((_, scroll)) = scrolls.iter().find(|(source, _)| source.0 == ProjectBrowserView::ProjectFiles) else { return; };
    for (click, row) in &rows {
        if !click.is_clicked() || row.revision != catalog.applied_revision || !window::current(&viewport, row, scroll) { continue; }
        let Some(index) = row.entry_index else { continue; };
        let Some(entry) = catalog.entries.get(index) else { continue; };
        let activate = opens_row(&mut last_click, (index, catalog.applied_revision, viewport.revision),
            time.as_ref().map(|time| time.elapsed_secs_f64()), entry.is_directory, settings.as_deref(), click.is_modified());
        assets.cancel_pending_reveal(); // 主动行选择拥有最新导航意图，不能被后台旧定位抢回。
        let open = if documents.is_some() { open.as_deref_mut() } else { None };
        select_project_entry(&mut catalog, index, activate, open);
    }
}

/// 目录单击由固定栏保留物理行选择，明确开启才提交目录导航；文件仍可立即更新预览选择。
pub(super) fn select_project_entry(
    catalog: &mut EditorProjectFileCatalog,
    index: usize,
    activate: bool,
    open: Option<&mut Messages<OpenProjectDocument>>,
) {
    if !activate && catalog.entries.get(index).is_some_and(|entry| entry.is_directory) { return; }
    let Some(identity) = catalog.select_entry(index) else { return; };
    if activate && crate::asset_catalog::document_format(&identity.relative_path).is_some()
        && let Some(open) = open {
        open.write(OpenProjectDocument { identity });
    }
}
