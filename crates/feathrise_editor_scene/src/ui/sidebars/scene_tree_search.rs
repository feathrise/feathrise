//! 场景树查找浮窗共用官方文本输入和滚动行池；对象身份由场景树的数据源确认。

use super::{EditorNavigatorTab, SceneEditorSidebarState, scene_config::*};
use crate::{authoring::EditorAuthoringSession, resources::{SceneEditorLayoutState, SceneEditorState},
    ui::list_layout::SCENE_OBJECT_ROW_PITCH, SceneEditorSystemSet};
use bevy::{ecs::system::SystemParam, input::mouse::{MouseScrollUnit, MouseWheel},
    input_focus::{FocusCause, InputFocus}, prelude::*, text::{EditableText, TextEdit},
    ui::RelativeCursorPosition};
use feathrise_editor_ui::EditorButtonClick;
use feathrise_scene_content::SceneId;
pub(crate) use feathrise_editor_scene_model::tree::search::{
    OpenSceneTreeSearch, SceneTreeSearchRow, SceneTreeSearchUi, popup,
};
use feathrise_editor_scene_model::tree::search::{ResultSlot, ResultsView, SearchClose, SearchField, SearchScope};

#[derive(Clone, Copy)]
enum SearchSubject<'a> { Scene(&'a SceneId), Glb(&'a str) }

#[derive(SystemParam)]
struct SearchContext<'w> {
    editor: Res<'w, SceneEditorState>,
    authoring: Res<'w, EditorAuthoringSession>,
    workspace: Option<Res<'w, feathrise_editor_core::PresetWorkspaceState>>,
    media: Option<Res<'w, crate::ui::asset_preview::AssetPreviewWorkspace>>,
    launch: Option<Res<'w, feathrise_editor_core::ProjectLaunchSettings>>,
    settings: Option<Res<'w, crate::resources::SceneEditorSettingsState>>,
    browser: Option<Res<'w, crate::resources::SceneBrowserState>>,
    files: Option<Res<'w, crate::ui::file_manager::FileManagerState>>,
    host: Option<Res<'w, feathrise_editor_core::EditorHostOverlay>>,
    text_guard: Option<Res<'w, feathrise_editor_core::EditorTextInputGuard>>,
}

impl SearchContext<'_> {
    fn subject(&self) -> Option<SearchSubject<'_>> {
        if !self.editor.open || self.editor.close_requested || self.editor.new_scene_dialog_open
            || self.editor.unsaved_changes_confirmation_open() || self.editor.scene_transition_in_progress
            || self.editor.pending_scene_transition.is_some() || self.settings.as_ref().is_some_and(|state| state.open)
            || self.browser.as_ref().is_some_and(|state| state.dialog.is_some())
            || self.host.as_ref().is_some_and(|host| host.active)
            || !scene_tree_tools_available(&self.editor, &self.authoring, self.media.as_deref(), self.workspace.as_deref(), self.launch.as_deref())
        { return None; }
        current_glb(self.media.as_deref(), self.workspace.as_deref()).map(SearchSubject::Glb)
            .or_else(|| current_scene_config_id(&self.editor, &self.authoring).map(SearchSubject::Scene))
    }
}

pub(crate) fn install(app: &mut App) {
    app.add_systems(Update, input.in_set(SceneEditorSystemSet::Input)
            .after(super::handle_scene_config_input).before(crate::ui::actions::handle_editor_shortcuts));
}

fn clicked<T: Component>(buttons: &Query<&EditorButtonClick, (Changed<EditorButtonClick>, With<T>)>) -> bool {
    buttons.iter().any(EditorButtonClick::is_clicked)
}

fn input(
    context: SearchContext, gate: crate::ui::terrain_objects::PanelWorkspaceGate,
    mut state: ResMut<SceneTreeSearchUi>, mut sidebar: ResMut<SceneEditorSidebarState>,
    mut layout: Option<ResMut<SceneEditorLayoutState>>, mut keys: ResMut<ButtonInput<KeyCode>>,
    mut focus: ResMut<InputFocus>, editable: Query<(), With<EditableText>>,
    mut fields: Query<(Entity, &mut EditableText), With<SearchField>>,
    open: Query<&EditorButtonClick, (Changed<EditorButtonClick>, With<OpenSceneTreeSearch>)>,
    close: Query<&EditorButtonClick, (Changed<EditorButtonClick>, With<SearchClose>)>,
    rows: Query<(&ResultSlot, &EditorButtonClick), Changed<EditorButtonClick>>,
    mut wheels: MessageReader<MouseWheel>, mut views: Query<(&RelativeCursorPosition, &mut ScrollPosition), With<ResultsView>>,
) {
    let Ok((entity, mut field)) = fields.single_mut() else { return; };
    let subject = context.subject();
    if let Some(scope) = &state.scope && !match (scope, subject) {
        (SearchScope::Scene(current), Some(SearchSubject::Scene(id))) => current == id,
        (SearchScope::Glb(current), Some(SearchSubject::Glb(path))) => current == path,
        _ => false,
    } {
        state.close(&mut focus, entity);
        return;
    }
    let Some(subject) = subject else { return; };
    let shortcut = keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight])
        && !keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight, KeyCode::AltLeft, KeyCode::AltRight])
        && keys.just_pressed(KeyCode::KeyF)
        && !context.files.as_ref().is_some_and(|files| files.owns_keyboard())
        && (state.is_open() || !focus.get().is_some_and(|entity| editable.contains(entity)));
    if !state.is_open() {
        wheels.clear();
        if !gate.creation_buttons_allowed() || !(shortcut || sidebar.scene_tree_visible() && clicked(&open)) { return; }
        if shortcut { keys.clear_just_pressed(KeyCode::KeyF); }
        state.scope = Some(match subject {
            SearchSubject::Scene(scene) => SearchScope::Scene(scene.clone()),
            SearchSubject::Glb(path) => SearchScope::Glb(path.to_owned()),
        });
        state.query.clear();
        state.choice = None;
        state.invalidate();
        field.clear();
        sidebar.navigator = EditorNavigatorTab::SceneTree;
        if let Some(layout) = layout.as_mut() {
            if let Some((_, inspector)) = layout.focus_restore.take() { layout.inspector_visible = inspector; }
            layout.content_visible = true;
        }
        focus.set(entity, FocusCause::Navigated);
        return;
    }
    if focus.get().is_none() { focus.set(entity, FocusCause::Navigated); }
    // 当前中文候选留给官方输入；Enter/Esc 仅处理已确认的文本和结果。
    if context.text_guard.as_ref().is_some_and(|guard| guard.block_shortcuts) || field.is_composing() { return; }
    if shortcut {
        keys.clear_just_pressed(KeyCode::KeyF);
        field.queue_edit(TextEdit::SelectAll);
        focus.set(entity, FocusCause::Navigated);
    }
    if clicked(&close) || keys.clear_just_pressed(KeyCode::Escape) {
        keys.clear_just_pressed(KeyCode::Escape);
        state.close(&mut focus, entity);
        return;
    }
    if field.is_changed() {
        let value = field.value().to_string();
        if state.query != value { state.query = value; state.invalidate(); }
    }
    let count = state.rows.as_deref().map_or(0, Vec::len);
    let step = i32::from(keys.clear_just_pressed(KeyCode::ArrowDown)) - i32::from(keys.clear_just_pressed(KeyCode::ArrowUp));
    if step != 0 && count > 0 {
        state.selected = state.selected.saturating_add_signed(step as isize).min(count - 1);
        state.reveal_selected = true;
    }
    let selected = rows.iter().find_map(|(row, click)| {
        let (epoch, index) = row.bound?;
        (click.is_clicked() && epoch == state.rows_epoch).then_some(index)
    });
    let enter = keys.clear_just_pressed(KeyCode::Enter) | keys.clear_just_pressed(KeyCode::NumpadEnter);
    if let Some(index) = selected.or_else(|| enter.then_some(state.selected)).filter(|&index| index < count) {
        // UI 发布自己刚展示的完整结果版本，数据源再验证场景、GLB 或变更中的节点身份。
        state.choice = Some((state.revision, index));
        state.close(&mut focus, entity);
        return;
    }
    if let Ok((cursor, mut scroll)) = views.single_mut() && cursor.cursor_over() {
        let delta: f32 = wheels.read().map(|wheel| match wheel.unit { MouseScrollUnit::Line => wheel.y * SCENE_OBJECT_ROW_PITCH, MouseScrollUnit::Pixel => wheel.y }).sum();
        if delta != 0. { scroll.y -= delta; }
    } else { wheels.clear(); }
}
