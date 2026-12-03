//! 场景树查找浮窗共用官方文本输入和滚动行池；对象身份由场景树的数据源确认。

use super::{EditorNavigatorTab, SceneEditorSidebarState, scene_config::*};
use crate::{authoring::EditorAuthoringSession, resources::{SceneEditorLayoutState, SceneEditorState},
    ui::{list_layout::*, scene::FONT_PATH, theme as colors},
    workbench::WorkbenchFloatingPanel, SceneEditorSystemSet};
use bevy::{ecs::system::SystemParam, input::mouse::{MouseScrollUnit, MouseWheel},
    input_focus::{FocusCause, InputFocus}, prelude::*, text::{EditableText, FontSourceTemplate, TextEdit},
    ui::{FocusPolicy, RelativeCursorPosition}};
use feathrise_editor_ui::{EditorButtonClick, InteractionButton, UiInteraction, localization::{EditorLocale, label_scene}, metrics::FONT_CONTROL};
use feathrise_scene_content::SceneId;
use std::sync::Arc;

#[derive(Clone, Component, Default)]
pub(crate) struct OpenSceneTreeSearch;

#[derive(Clone, Component, Default)]
struct SearchPopup;
#[derive(Clone, Component, Default)]
struct SearchField;
#[derive(Clone, Component, Default)]
struct SearchClose;
#[derive(Clone, Component, Default)]
struct SearchHint;
#[derive(Clone, Component, Default)]
struct ResultsView;
#[derive(Clone, Component, Default)]
struct ResultsContent;

#[derive(Clone, Component)]
struct ResultSlot { slot: usize, bound: Option<(u64, usize)> }

#[derive(Clone, PartialEq, Eq)]
enum SearchScope { Scene(SceneId), Glb(String) }

#[derive(Clone, Copy)]
enum SearchSubject<'a> { Scene(&'a SceneId), Glb(&'a str) }

pub(crate) struct SceneTreeSearchRow { pub(crate) label: String, pub(crate) path: String }

#[derive(Resource, Default)]
pub(crate) struct SceneTreeSearchUi {
    scope: Option<SearchScope>,
    pub(crate) query: String,
    pub(crate) revision: u64,
    rows: Option<Arc<Vec<SceneTreeSearchRow>>>,
    rows_epoch: u64,
    selected: usize,
    reveal_selected: bool,
    choice: Option<(u64, usize)>,
}

impl SceneTreeSearchUi {
    pub(crate) fn is_open(&self) -> bool { self.scope.is_some() }

    pub(crate) fn take_choice(&mut self) -> Option<(u64, usize)> { self.choice.take() }

    pub(crate) fn present(&mut self, revision: u64, rows: Option<Arc<Vec<SceneTreeSearchRow>>>) {
        if !self.is_open() || self.revision != revision { return; }
        if match (&self.rows, &rows) {
            (Some(old), Some(new)) => Arc::ptr_eq(old, new),
            (None, None) => true,
            _ => false,
        } { return; }
        self.rows = rows;
        self.rows_epoch = self.rows_epoch.wrapping_add(1);
        self.selected = 0;
        self.reveal_selected = true;
    }

    fn invalidate(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.rows_epoch = self.rows_epoch.wrapping_add(1);
        self.rows = None;
        self.selected = 0;
        self.reveal_selected = true;
    }

    fn close(&mut self, focus: &mut InputFocus, field: Entity) {
        self.scope = None;
        self.invalidate();
        if focus.get() == Some(field) { focus.clear(); }
    }
}

#[derive(SystemParam)]
struct SearchContext<'w> {
    editor: Res<'w, SceneEditorState>,
    authoring: Res<'w, EditorAuthoringSession>,
    workspace: Option<Res<'w, crate::ui::vegetation_preset_editor::VegetationPresetEditorState>>,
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
            || self.editor.scene_switch_confirmation.is_some() || self.editor.scene_transition_in_progress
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
    app.init_resource::<SceneTreeSearchUi>()
        .add_systems(Update, input.in_set(SceneEditorSystemSet::Input)
            .after(super::handle_scene_config_input).before(crate::ui::actions::handle_editor_shortcuts))
        .add_systems(Update, present.in_set(SceneEditorSystemSet::Presentation));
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

fn present(
    mut state: ResMut<SceneTreeSearchUi>, locale: Option<Res<EditorLocale>>,
    mut popup: Query<(&mut Node, &ComputedNode), With<SearchPopup>>,
    mut list: Query<(&mut Node, &mut ScrollPosition), (With<ResultsView>, Without<SearchPopup>)>,
    mut content: Query<&mut Node, (With<ResultsContent>, Without<SearchPopup>, Without<ResultsView>)>,
    mut rows: Query<(&mut ResultSlot, &mut Node, &mut EditorButtonClick, &UiInteraction, &mut BackgroundColor, &Children), (Without<SearchPopup>, Without<ResultsView>, Without<ResultsContent>)>,
    (mut hints, mut captions): (Query<&mut Text, With<SearchHint>>, Query<&mut Text, Without<SearchHint>>),
    mut rendered: Local<u64>,
) {
    let Ok((mut popup, computed)) = popup.single_mut() else { return; };
    let display = if state.is_open() { Display::Flex } else { Display::None };
    if popup.display != display { popup.display = display; }
    if !state.is_open() { return; }
    let count = state.rows.as_deref().map_or(0, Vec::len);
    if let Ok(mut hint) = hints.single_mut() {
        let hint_label = if state.query.trim().is_empty() { "输入对象名称或 GLB 文件名" }
            else if state.rows.is_none() { "正在查找…" } else if count == 0 { "未找到匹配对象" } else { "" };
        let locale = locale.as_deref().copied().unwrap_or_default();
        let label = locale.editor_label(hint_label);
        if hint.0 != label { hint.0 = label.to_owned(); }
    }
    let (Ok((mut list, mut scroll)), Ok(mut content)) = (list.single_mut(), content.single_mut()) else { return; };
    let reveal = std::mem::take(&mut state.reveal_selected).then_some(state.selected);
    let height = (computed.size().y * computed.inverse_scale_factor() * 0.9 - 102.).clamp(24., SCENE_OBJECT_DEFAULT_VIEWPORT_HEIGHT);
    let start = fit_scene_object_list_in_height(count, height, *rendered != state.rows_epoch, reveal, &mut list, &mut content, &mut scroll);
    *rendered = state.rows_epoch;
    for (mut row, mut node, mut click, interaction, mut fill, children) in &mut rows {
        let index = start + row.slot;
        let result = state.rows.as_ref().and_then(|rows| rows.get(index));
        let binding = result.map(|_| (state.rows_epoch, index));
        if row.bound != binding {
            click.invalidate(); // 行池滚动或查询换代时不能把旧按压交给新结果。
            row.bound = binding;
            if let Some(result) = result {
                for (child, value) in children.iter().zip([&result.label, &result.path]) {
                    if let Ok(mut text) = captions.get_mut(child) { text.0.clone_from(value); }
                }
            }
        }
        let shown = if binding.is_some() { Display::Flex } else { Display::None };
        if node.display != shown { node.display = shown; }
        if shown == Display::None { continue; }
        let top = px(index as f32 * SCENE_OBJECT_ROW_PITCH);
        if node.top != top { node.top = top; }
        fill.set_if_neq(BackgroundColor(super::sidebar_tab_background(*interaction, index == state.selected)));
    }
}

fn text(value: &'static str, color: Color) -> impl Scene {
    bsn! { Text(value) TextLayout::no_wrap() TextColor(color) Pickable::IGNORE
        TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(FONT_CONTROL) } }
}

fn result_row(slot: usize) -> impl Scene {
    bsn! {
        InteractionButton ~{ResultSlot { slot, bound: None }} ~{Name::new("场景树查找结果")}
        Node { display: Display::None, position_type: PositionType::Absolute, left: px(0), width: percent(100), height: px(24),
            padding: UiRect::horizontal(px(5)), column_gap: px(8), align_items: AlignItems::Center, border_radius: BorderRadius::all(px(3)), overflow: Overflow::clip_x() }
        BackgroundColor(colors::PANEL_BG_STRONG)
        Children [@text("", colors::TEXT_PRIMARY) Node { min_width: px(0), overflow: Overflow::clip_x() }--
            @text("", colors::TEXT_MUTED) Node { min_width: px(0), overflow: Overflow::clip_x() }]
    }
}

pub(crate) fn popup() -> impl Scene {
    let rows: Vec<_> = (0..SCENE_OBJECT_LIST_ROWS).map(result_row).collect();
    let close = feathrise_editor_ui::dialog_close_button_style();
    bsn! {
        SearchPopup WorkbenchFloatingPanel ~{Name::new("查找场景对象浮窗")} ~{FocusPolicy::Block}
        Node { display: Display::None, position_type: PositionType::Absolute, width: percent(100), height: percent(100),
            left: px(0), top: px(0), align_items: AlignItems::Center, justify_content: JustifyContent::Center }
        GlobalZIndex(955) BackgroundColor(colors::SCENE_OVERLAY_BG)
        Children [
            ~{Node { width: percent(90), max_width: px(480), max_height: percent(90), ..feathrise_editor_ui::dialog_panel_node() }}
            BackgroundColor(feathrise_editor_ui::colors::DIALOG_BG) BorderColor::all(feathrise_editor_ui::colors::DIALOG_BORDER)
            Children [
                ~{feathrise_editor_ui::dialog_header_node()}
                BackgroundColor(feathrise_editor_ui::colors::DIALOG_HEADER_BG) BorderColor::all(feathrise_editor_ui::colors::DIALOG_BORDER)
                Children [@text("查找场景对象", colors::TEXT_PRIMARY) @label_scene("查找场景对象")
                    Node { min_width: px(0), flex_grow: 1., overflow: Overflow::clip_x() }--
                    InteractionButton SearchClose ~{Name::new("关闭场景树查找")} ~{close.node}
                    @feathrise_editor_ui::dialog_button_colors_scene(false) ~{BackgroundColor(close.colors.normal)}
                    BorderColor::all(feathrise_editor_ui::colors::DIALOG_BORDER) Children [@text("×", colors::TEXT_PRIMARY)]]--
                ~{feathrise_editor_ui::dialog_body_node()}
                Children [
                    SearchField crate::ui::text_input::EditorTextInput ~{Name::new("场景树查找输入")}
                    ~{EditableText { allow_newlines: false, ..EditableText::new("") }}
                    ~{bevy::text::EditableTextFilter::new(|character| !character.is_control())}
                    bevy::text::TextCursorStyle::default() ~{FocusPolicy::Block} TextLayout::no_wrap()
                    TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(FONT_CONTROL) }
                    TextColor(colors::TEXT_VALUE) BackgroundColor(colors::INPUT_BG) BorderColor::all(colors::COPPER_BORDER_WEAK)
                    Node { width: percent(100), height: px(28), min_width: px(0), flex_shrink: 0., padding: UiRect::horizontal(px(6)), border: px(1), overflow: Overflow::clip() }--
                    SearchHint @text("输入对象名称或 GLB 文件名", colors::TEXT_MUTED)--
                    ResultsView RelativeCursorPosition::default() ScrollPosition::default() feathrise_editor_ui::EditorScrollArea ~{FocusPolicy::Block}
                    Node { display: Display::None, width: percent(100), overflow: Overflow::scroll_y() }
                    Children [ResultsContent Node { width: percent(100), flex_shrink: 0. } Children [{rows}]]
                ]
            ]
        ]
    }
}
