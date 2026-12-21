//! 场景工作台决定可见性、专用内容入口和活动路径，文档加载与保存由会话插件推进。

use feathrise_editor_core::{PresetWorkspaceTab, PresetWorkspaceState};
use crate::{
    resources::{SceneEditorLayoutState, SceneEditorState},
    ui::sidebars::{EditorRightSidebarTab, SceneEditorSidebarState},
};
use super::resources::DocumentState;
use bevy::prelude::*;
#[cfg(test)]
pub(super) use feathrise_editor_document_session::testing::{capture_edits, drive_tasks};

/// 作者文件按类型进入对应工作区，继续共用磁盘读取、缓存与保存。
pub(in super::super) fn open_file(
    state: &mut DocumentState, path: String, workspace: &mut PresetWorkspaceState,
    editor: &SceneEditorState, sidebar: Option<&mut SceneEditorSidebarState>,
) -> Result<(), String> {
    if super::cinematic::is_path(&path) {
        super::cinematic::open_file(path, state, workspace, editor, sidebar)
    } else {
        state.expand(path, workspace)
    }
}

pub(super) fn visible(
    editor: &SceneEditorState,
    sidebar: &SceneEditorSidebarState,
    layout: Option<&SceneEditorLayoutState>,
    central: bool,
) -> bool {
    editor.open
        && !editor.close_requested
        && (central
            || (sidebar.right == EditorRightSidebarTab::Assets
                && layout.is_none_or(SceneEditorLayoutState::inspector_shown)))
        && !editor.new_scene_dialog_open
}

pub(super) fn sync_selection(
    preview: Res<super::super::types::AssetPreviewState>,
    editor: Res<SceneEditorState>,
    sidebar: Res<SceneEditorSidebarState>,
    workspace: Option<Res<PresetWorkspaceState>>,
    layout: Option<Res<SceneEditorLayoutState>>,
    replacement: Option<Res<super::search::AssetReplaceState>>,
    host_page: Option<Res<crate::workbench::WorkbenchHostPageState>>,
    mut state: ResMut<DocumentState>,
) {
    if state.expanded.is_none()
        && workspace.as_ref().is_some_and(|workspace| workspace.active_tab == PresetWorkspaceTab::Document)
        && !state.parked.is_empty()
    {
        state.expanded = state.parked.pop(); // 从其他作者页返回文档宿主时恢复最近使用的剩余标签。
    }
    let tab = workspace.as_ref().map_or(PresetWorkspaceTab::Scene, |workspace| workspace.active_tab);
    let central = state.expanded.is_some() && tab == PresetWorkspaceTab::Document;
    if state.central_active != central {
        state.central_active = central;
    }
    if state.cinematic.as_ref().is_some_and(|film| editor.selected_scene_id.as_ref() != Some(&film.scene)) {
        state.cinematic = None;
    }
    let cinematic = super::cinematic::active_in_scene(&state, &editor, tab)
        && host_page.as_ref().is_none_or(|page| !page.active);
    // 演出占用文件会话的活动身份和加载槽，界面接收端则是场景底部时间轴与右栏。
    let shown = !cinematic && visible(&editor, &sidebar, layout.as_deref(), central)
        && (central || state.expanded.is_none())
        && replacement.as_ref().is_none_or(|state| !state.preview_visible()); // 差异预览也停放唯一源码，不能让隐藏正文接收输入。
    if state.visible != shown {
        state.visible = shown;
    }
    let wanted = if cinematic {
        state.cinematic.as_ref().map(|film| film.path.as_str())
    } else if state.expanded.is_some() {
        state.expanded.as_ref().map(|doc| doc.path.as_str())
    } else if matches!(
        preview.content,
        super::super::types::AssetPreviewContent::Document
    ) {
        preview.selected_path.as_deref()
    } else {
        None
    };
    if state.active.as_deref() == wanted {
        return;
    }
    let wanted = wanted.map(str::to_owned);
    state.active = wanted.clone();
    state.error.clear();
    state.pending_load = None;
    state.load_ticket = state.load_ticket.wrapping_add(1); // 已运行旧IO继续占槽，结果因票据失效不采用。
    if let Some(path) = wanted.filter(|path| !state.documents.iter().any(|doc| doc.path == *path)) {
        state.request_load(path);
    }
}
