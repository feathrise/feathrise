//! 搜索快捷键、显式后台请求与滚轮所有权；候选和未完成输入不能执行文件动作。

use super::super::{resources::DocumentState, source};
use super::{components::*, resources::AssetSearchState, types::*, worker};
use super::workspace::{PanelScope, ReferenceWorkspace};
use crate::{
    resources::*,
    ui::{
        file_manager::browser::BrowserButton,
        sidebars::{EditorNavigatorTab, SceneEditorSidebarState},
        vegetation_preset_editor::VegetationPresetEditorState,
    },
};
use bevy::{
    ecs::system::SystemParam,
    input::{
        keyboard::KeyCode,
        mouse::MouseWheel,
    },
    input_focus::{FocusCause, InputFocus},
    prelude::*,
    text::EditableText,
    ui::RelativeCursorPosition,
};
use feathrise_editor_core::{ProjectInputSettings, editor_scroll_delta};

#[derive(SystemParam)]
pub(in super::super) struct SearchGate<'w> {
    guard: Res<'w, EditorTextInputGuard>,
    mouse: Res<'w, SceneEditorNumericScrubMouseGuard>,
    settings: Option<Res<'w, SceneEditorSettingsState>>,
    browser: Option<Res<'w, SceneBrowserState>>,
    deletion: Option<Res<'w, SceneDeletionTask>>,
    conflict: Option<Res<'w, crate::authoring::TerrainExternalChangeState>>,
    menu: Option<Res<'w, crate::ui::asset_preview::AssetTabMenuState>>,
    available: Res<'w, crate::ui::external_files::ExternalEditors>,
    floating: Option<Res<'w, crate::ui::file_manager::browser::BrowserSessions>>,
    files: Option<Res<'w, crate::ui::file_manager::FileManagerState>>,
}

impl SearchGate<'_> {
    pub(in super::super) fn blocked(&self, editor: &SceneEditorState) -> bool {
        self.blocked_with_mouse(editor, self.mouse.blocked())
    }

    /// 原搜索表单及只读跳转可借用当前文件窗的输入资格；中央编辑和保存动作仍走总门。
    pub(super) fn browser_blocked(&self, editor: &SceneEditorState) -> bool {
        self.blocked_with_mouse(editor, self.mouse.blocked()
            && !self.floating.as_ref().is_some_and(|browser| browser.accepts_service_input()))
    }

    pub(super) fn file_window_search_input(&self, editor: &SceneEditorState) -> bool {
        self.floating.as_ref().is_some_and(|browser|
            browser.search_window().is_some() && browser.accepts_service_input())
            && !self.browser_blocked(editor)
    }

    /// 已受理的后台查询与只读定位可继续收口，文件窗上的悬停变化不撤销之前的查询。
    pub(super) fn followup_blocked(&self, editor: &SceneEditorState) -> bool {
        let hosted = self.floating.as_ref().is_some_and(|browser| browser.search_window().is_some());
        self.blocked_with_mouse(editor, self.mouse.blocked() && !hosted)
    }

    fn blocked_with_mouse(&self, editor: &SceneEditorState, mouse_blocked: bool) -> bool {
        !editor.open
            || editor.close_requested
            || editor.new_scene_dialog_open
            || editor.pending_scene_transition.is_some()
            || self.guard.block_shortcuts
            || mouse_blocked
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
                .conflict
                .as_ref()
                .is_some_and(|state| state.modal_open())
            || self.menu.as_ref().is_some_and(|state| state.owns_mouse())
    }
}

pub(in super::super) fn busy(text: &EditableText) -> bool {
    text.is_composing() || text.pending_paste.is_some() || !text.pending_edits.is_empty()
}

fn queue_path_query(state: &mut AssetSearchState, documents: &DocumentState) {
    state.reference_requested = false;
    state.hint = if state.missing_assets { "正在检查资产路径…可取消" } else { "正在查看直接引用…可取消" }.into();
    state.pending = Some(SearchRequest {
        ticket: state.ticket, root: documents.root.clone(), folder: String::new(),
        query: state.reference_target.clone().unwrap_or_default(), references: true, missing_assets: state.missing_assets,
        filters: Vec::new(), case_sensitive: true, whole_word: false,
        // 两类路径查询在输入确认后才共享资产根内的草稿，仍由同一后台槽执行。
        drafts: documents.documents.iter().filter(|doc| !source::is_project(&doc.path)).map(|doc| Draft {
            stamp: DraftStamp { key: doc.source_key(), revision: doc.revision },
            text: doc.source.clone(), dirty: doc.dirty(),
        }).collect(),
        cancel: AssetSearchState::cancellation(),
    });
}

pub(super) fn input(
    mut editor: ResMut<SceneEditorState>,
    mut sidebar: ResMut<SceneEditorSidebarState>,
    mut layout: Option<ResMut<SceneEditorLayoutState>>,
    catalog: Res<EditorAssetCatalog>,
    mut documents: ResMut<DocumentState>,
    mut workspace: ResMut<VegetationPresetEditorState>,
    mut state: ResMut<AssetSearchState>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut focus: ResMut<InputFocus>,
    gate: SearchGate,
    fields: Query<(Entity, &SearchField, &EditableText)>,
    inputs: Query<&EditableText>,
    buttons: Query<(Entity, &feathrise_editor_ui::EditorButtonClick, &SearchAction, Option<&BrowserButton>), Changed<feathrise_editor_ui::EditorButtonClick>>,
    mut outer_scrolls: Query<
        &mut ScrollPosition,
        With<crate::components::SceneEditorLeftPanelScroll>,
    >,
    (mut external, mut file_commands): (MessageWriter<crate::ui::external_files::OpenExternalFile>,
        Option<ResMut<Messages<crate::ui::file_manager::FileManagerCommand>>>),
    (mut references, scope): (Option<ResMut<ReferenceWorkspace>>, PanelScope),
) {
    let search_window = gate.floating.as_ref().and_then(|browser| browser.search_window());
    let hosted = search_window.is_some();
    if state.floating_hosted() != hosted { state.set_floating_host(hosted); }
    if state.reference_requested && state.reference_root.as_ref().is_some_and(|root| *root != documents.root) {
        state.invalidate("路径查询范围已变化，请重新查询");
    }
    let host_folder = gate.floating.as_ref().zip(gate.files.as_ref())
        .and_then(|(browser, files)| browser.current_service_folder(files));
    if state.host_folder != host_folder { state.host_folder = host_folder; }
    let shown = state.open && (hosted || (sidebar.assets_browser_visible()
        && layout.as_ref().is_none_or(|layout| layout.content_shown())));
    let block_input = gate.browser_blocked(&editor);
    let floating_input = hosted && !block_input
        && gate.floating.as_ref().is_some_and(|browser| browser.accepts_service_input());
    let followup_blocked = gate.followup_blocked(&editor);
    let form_input = !followup_blocked && !block_input && (!hosted || floating_input);
    let reference_input = references.as_ref().is_some_and(|tab| tab.active(workspace.active_tab))
        && !gate.blocked(&editor);
    if followup_blocked {
        if (state.reference_requested && (!editor.open || editor.close_requested || editor.pending_scene_transition.is_some()))
            || state.pending.is_some()
            || state.jump.is_some()
            || state
                .running
                .as_ref()
                .is_some_and(|request| request.ticket == state.ticket)
        {
            let hint = if state.missing_assets { "缺失检查已取消，点击重新检查" }
                else if state.reference_target.is_some() { "引用查询已取消，点击重新查找" }
                else { "搜索已取消，按Enter重新搜索" };
            state.invalidate(hint);
        }
        if (!editor.open || editor.close_requested)
            && focus.get().is_some_and(|entity| fields.contains(entity))
        {
            focus.clear();
        }
    }
    if !shown && focus.get().is_some_and(|entity| fields.contains(entity)) {
        focus.clear();
    }
    if form_input && shown && !state.path_query() {
        for (entity, field, input) in &fields {
            if scope.is_reference(entity) { continue; }
            let value = input.value().to_string();
            let old = match field {
                SearchField::Query => &state.query,
                SearchField::Filter => &state.filter,
            };
            if old != &value {
                match field {
                    SearchField::Query => state.query = value,
                    SearchField::Filter => state.filter = value,
                }
                state.invalidate("条件已变化，按Enter搜索 · 文件类型留空为全部受支持文本");
            }
        }
    }
    if inputs.iter().any(busy) {
        return;
    }
    if !followup_blocked && state.reference_requested && state.path_query() {
        queue_path_query(&mut state, &documents);
        if !hosted {
            for mut scroll in &mut outer_scrolls { scroll.y = 0.0; }
        }
        focus.clear();
    }
    // 已从文件浮窗受理的查询不受悬停影响；中央按钮仍服从正常鼠标归属。
    if !gate.blocked_with_mouse(&editor, false) && let Some(tab) = references.as_mut()
        && tab.search.reference_requested && tab.search.reference_root.as_deref() == Some(documents.asset_root())
    {
        queue_path_query(&mut tab.search, &documents);
    }
    if !form_input && !reference_input { return; }
    let mut actions: Vec<_> = buttons
        .iter()
        .filter_map(|(entity, interaction, action, toolbar)| {
            if !interaction.is_clicked() { return None; }
            if scope.is_reference(entity) {
                return reference_input.then_some((*action, false, true));
            }
            if !form_input { return None; }
            if let Some(toolbar) = toolbar {
                if search_window != Some(toolbar.window) { return None; }
                // 浮窗工具显式选择同一表单的模式与宿主。移交给另一窗时不能反转已打开的状态。
                let action = if *action == SearchAction::Toggle { SearchAction::TextSearch } else { *action };
                Some((action, true, false))
            } else if hosted && matches!(action, SearchAction::Toggle | SearchAction::MissingAssets) {
                None // 固定工具须先显式收回表单，不能改写浮窗的模式。
            } else {
                Some((*action, false, false))
            }
        })
        .collect();
    let ctrl = keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight);
    let shift = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
    if form_input && ctrl && shift && keys.just_pressed(KeyCode::KeyF) {
        if state.path_query() { state.text_search(); }
        if !state.open {
            actions.push((SearchAction::Toggle, false, false));
        }
        if !hosted {
            // 固定栏搜索只打开左侧资产导航，不覆盖对象/文件属性意图。
            sidebar.navigator = EditorNavigatorTab::Assets;
            if let Some(layout) = layout.as_mut() {
                if let Some((_, inspector)) = layout.focus_restore.take() {
                    layout.inspector_visible = inspector;
                }
                layout.content_visible = true;
            }
            for mut scroll in &mut outer_scrolls { scroll.y = 0.0; }
        }
        if let Some((entity, _, _)) = fields
            .iter()
            .find(|(entity, kind, _)| **kind == SearchField::Query && !scope.is_reference(*entity))
        {
            focus.set(entity, FocusCause::Navigated);
        }
        keys.clear_just_pressed(KeyCode::KeyF); // 与当前文件Ctrl+F共享实体键盘，先消费组合边沿。
    }
    if form_input && shown && focus.get().is_some_and(|entity| fields.contains(entity)) {
        if keys.just_pressed(KeyCode::Enter) {
            actions.push((SearchAction::Submit, false, false));
            keys.clear_just_pressed(KeyCode::Enter);
        }
        if keys.just_pressed(KeyCode::Escape) {
            actions.push((SearchAction::Toggle, false, false));
            keys.clear_just_pressed(KeyCode::Escape);
        }
    }
    // 子按钮和所属结果行可能在同一帧报告释放，只执行子按钮的重新关联操作。
    if actions.iter().any(|(a, _, _)| matches!(a, SearchAction::Relink { .. })) {
        actions.retain(|(a, _, center)| *center || !matches!(a, SearchAction::Row { .. }));
    }
    for (action, window_tool, center) in actions {
        let shown = center || shown;
        if let SearchAction::ChooseEditor(ide) = action {
            if shown && gate.available.installed(ide) {
                state.preferred_editor = Some(ide);
            }
            continue;
        }
        let preferred_editor = state.selected_editor(&gate.available);
        let mut state = if center {
            references.as_mut().unwrap().reborrow().map_unchanged(|tab| &mut tab.search)
        } else {
            state.reborrow()
        };
        if !matches!(action, SearchAction::Toggle | SearchAction::TextSearch | SearchAction::MissingAssets) && !state.open {
            continue;
        }
        match action {
            SearchAction::Relink { ticket, index } if shown && ticket == state.ticket => {
                let Some(result) = state.current().filter(|r| r.missing_assets && r.root == documents.root) else { continue; };
                let Some((_, hit)) = result.hit_at(index) else { continue; };
                if let Some(missing) = &hit.missing_path && let Some(requests) = file_commands.as_deref_mut() {
                    requests.write(crate::ui::file_manager::FileManagerCommand { action: crate::ui::file_manager::FileAction::SelectRelinkTarget,
                        path: Some(result.root.join(missing)), sources: default() });
                }
            }
            SearchAction::MissingAssets if window_tool || !state.open || !state.missing_assets => {
                state.request_missing_assets(documents.root.clone());
                if !hosted {
                    for mut scroll in &mut outer_scrolls { scroll.y = 0.0; }
                }
                focus.clear(); // 入口可从折叠状态开始，不能让隐藏搜索输入吞掉后续键盘。
            }
            SearchAction::TextSearch => {
                state.text_search();
                if let Some((entity, _, _)) = fields.iter().find(|(entity, kind, _)| **kind == SearchField::Query && !scope.is_reference(*entity)) {
                    focus.set(entity, FocusCause::Navigated);
                }
            }
            SearchAction::Toggle | SearchAction::MissingAssets => {
                // 两个标题共用结果区。再次点已展开的缺失检查收起，重新执行留在正文。
                if action == SearchAction::Toggle && state.missing_assets {
                    state.text_search();
                } else {
                    state.open = !state.open;
                }
                if state.open && !state.path_query() {
                    if let Some((entity, _, _)) = fields
                        .iter()
                        .find(|(entity, kind, _)| **kind == SearchField::Query && !scope.is_reference(*entity))
                    {
                        focus.set(entity, FocusCause::Navigated);
                    }
                } else if !state.open {
                    let hint = if state.missing_assets { "缺失检查已收起，展开后可重新检查" }
                        else if state.reference_target.is_some() { "引用查询已收起，展开后可重新查找" }
                        else { "搜索已收起，按Enter重新搜索" };
                    state.invalidate(hint);
                    if focus.get().is_some_and(|entity| fields.contains(entity)) {
                        focus.clear();
                    }
                }
            }
            SearchAction::Cancel => state.invalidate("查询已取消，可重新检查或搜索"),
            SearchAction::AllAssets | SearchAction::CurrentFolder if !state.path_query() => {
                let current_folder = action == SearchAction::CurrentFolder;
                if state.current_folder != current_folder {
                    state.current_folder = current_folder;
                    state.invalidate("范围已变化，按Enter搜索");
                }
            }
            SearchAction::CaseSensitive | SearchAction::WholeWord if !state.path_query() => {
                if action == SearchAction::CaseSensitive {
                    state.case_sensitive = !state.case_sensitive;
                } else {
                    state.whole_word = !state.whole_word;
                }
                state.invalidate("匹配选项已变化，按Enter搜索");
            }
            SearchAction::Submit => {
                if state.missing_assets {
                    state.request_missing_assets(documents.root.clone());
                    continue;
                }
                if let Some(path) = state.reference_target.clone() {
                    state.request_references(path, documents.root.clone());
                    continue;
                }
                if state.query.is_empty() {
                    state.hint = "请输入需要查找的文字".into();
                    continue;
                }
                let filters = match worker::filters(&state.filter) {
                    Ok(filters) => filters,
                    Err(error) => {
                        state.hint = error;
                        continue;
                    }
                };
                state.invalidate("正在搜索…可继续编辑或取消");
                state.pending = Some(SearchRequest {
                    ticket: state.ticket,
                    root: documents.root.clone(),
                    folder: if state.current_folder {
                        state.host_folder.clone().unwrap_or_else(|| catalog.current_folder.clone())
                    } else {
                        String::new()
                    },
                    query: state.query.clone(),
                    references: false,
                    missing_assets: false,
                    filters,
                    case_sensitive: state.case_sensitive,
                    whole_word: state.whole_word,
                    drafts: documents
                        .documents
                        .iter()
                        .filter(|doc| !source::is_project(&doc.path))
                        .map(|doc| Draft {
                            stamp: DraftStamp {
                                key: doc.source_key(),
                                revision: doc.revision,
                            },
                            text: doc.source.clone(),
                            dirty: doc.dirty(),
                        })
                        .collect(),
                    cancel: AssetSearchState::cancellation(),
                });
            }
            SearchAction::External { ticket, index, editor: ide, in_project }
                if ticket == state.ticket && gate.available.installed(ide) =>
            {
                let Some(result) = state.current() else { continue; };
                let Some(ResultRow::Hit(file, hit)) = result.rows.get(index) else { continue; };
                let file = &result.files[*file];
                let hit = &file.hits[*hit];
                let position = Some((hit.line, if result.references { hit.column } else { 1 })); // 引用精确列；普通文字搜索沿用逻辑行首定位。
                use crate::ui::external_files::{ExternalEditor, ExternalFileAction, OpenExternalFile};
                let source = matches!(file.identity, ContentIdentity::ProjectSource(_));
                let action = match &file.identity {
                    ContentIdentity::SceneGlb => continue,
                    ContentIdentity::ProjectSource(digest) => ExternalFileAction::ProjectSource {
                        editor: ide, line: hit.line, column: hit.column, digest: *digest, in_project,
                    },
                    _ => match (ide, in_project) {
                        (ExternalEditor::VsCode, false) => ExternalFileAction::VsCode(position),
                        (ExternalEditor::VsCode, true) => ExternalFileAction::VsCodeProject(position),
                        (ExternalEditor::Zed, false) => ExternalFileAction::Zed(position),
                        (ExternalEditor::Zed, true) => ExternalFileAction::ZedProject(position),
                        (ExternalEditor::RustRover, false) => ExternalFileAction::RustRover(position),
                        (ExternalEditor::RustRover, true) => ExternalFileAction::RustRoverProject(position),
                    },
                };
                external.write(OpenExternalFile {
                    path: file.path.clone(), action,
                    has_draft: !source && (file.dirty || documents.has_unsaved_draft(&file.path)),
                });
            }
            SearchAction::Row { ticket, index } if ticket == state.ticket => {
                let Some(result) = state.current() else {
                    continue;
                };
                let Some(ResultRow::Hit(file, hit)) = result.rows.get(index) else {
                    continue;
                };
                let file = &result.files[*file];
                if let ContentIdentity::ProjectSource(digest) = &file.identity {
                    use crate::ui::external_files::{ExternalFileAction, OpenExternalFile};
                    if let Some(ide) = preferred_editor {
                        let hit = &file.hits[*hit];
                        external.write(OpenExternalFile { path: file.path.clone(), has_draft: false,
                            action: ExternalFileAction::ProjectSource { editor: ide, line: hit.line, column: hit.column, digest: *digest, in_project: true } });
                        state.hint = format!("已请求用 {} 打开工程并定位源码 · 源码保持只读", ide.name());
                    } else {
                        state.hint = "源码引用已找到；未检测到VS Code、Zed或RustRover，安装后重新打开编辑器即可定位".into();
                    }
                    continue; // 项目源码不导入assets草稿，不改变中央当前文件或选中资产。
                }
                let jump = PendingJump {
                    path: file.path.clone(),
                    identity: file.identity.clone(),
                    range: file.hits[*hit].range.clone(),
                };
                match documents.open_file(jump.path.clone(), &mut workspace, &editor, Some(&mut sidebar)) {
                    Ok(()) => {
                        editor.selected_asset = Some(jump.path.clone());
                        if super::super::cinematic::is_path(&jump.path) {
                            state.jump = None;
                            state.hint = "已打开剧情演出时间轴".into();
                        } else {
                            state.jump = Some(jump);
                            state.hint = "正在中央打开匹配位置…".into();
                        }
                        focus.clear();
                    }
                    Err(error) => state.hint = error,
                }
            }
            _ => (),
        }
    }
}

pub(super) fn scroll(
    mut wheels: MessageReader<MouseWheel>,
    settings: Option<Res<ProjectInputSettings>>,
    editor: Res<SceneEditorState>,
    sidebar: Res<SceneEditorSidebarState>,
    layout: Option<Res<SceneEditorLayoutState>>,
    gate: SearchGate,
    mut state: ResMut<AssetSearchState>,
    (mut references, workspace, scope): (Option<ResMut<ReferenceWorkspace>>, Option<Res<VegetationPresetEditorState>>, PanelScope),
    mut views: Query<
        (Entity, &RelativeCursorPosition, &ComputedNode, &mut ScrollPosition),
        With<SearchResults>,
    >,
) {
    if state.wheel_owned {
        state.wheel_owned = false;
    }
    let settings = settings.as_deref();
    let delta: f32 = wheels
        .read()
        .map(|event| editor_scroll_delta(settings, event.unit, event.y, super::constants::ROW_HEIGHT * 3.0))
        .sum();
    let hosted = gate.floating.as_ref().is_some_and(|browser| browser.search_window().is_some());
    let browser_input = state.open && !gate.browser_blocked(&editor)
        && if hosted {
            gate.floating.as_ref().is_some_and(|browser| browser.accepts_service_mouse())
        } else {
            sidebar.assets_browser_visible() && layout.as_ref().is_none_or(|layout| layout.content_shown())
        };
    let center_input = references.as_ref().zip(workspace.as_ref())
        .is_some_and(|(tab, workspace)| tab.active(workspace.active_tab)) && !gate.blocked(&editor);
    for (entity, cursor, node, mut scroll) in &mut views {
        let mut session = if scope.is_reference(entity) {
            if !center_input { continue; }
            references.as_mut().unwrap().reborrow().map_unchanged(|tab| &mut tab.search)
        } else {
            if !browser_input { continue; }
            state.reborrow()
        };
        if session.reset_scroll {
            scroll.y = 0.0;
            session.reset_scroll = false;
        }
        let count = session.current().map_or(0, |result| result.rows.len());
        if delta != 0.0 && cursor.cursor_over() && count > 0 {
            let height = node.size().y * node.inverse_scale_factor();
            scroll.y = (scroll.y + delta).clamp(
                0.0,
                (count as f32 * super::constants::ROW_HEIGHT - height).max(0.0),
            );
            state.wheel_owned = true;
        }
    }
}
