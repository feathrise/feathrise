//! 场景和独立文件共用查找浮窗、当前查询代次与可见结果槽。点击只绑定已发布的结果代次。

use super::style::SCENE_OBJECT_LIST_ROWS;
use crate::workbench::WorkbenchFloatingPanel;
use bevy::{input_focus::InputFocus, prelude::*, text::{EditableText, FontSourceTemplate}, ui::{FocusPolicy, RelativeCursorPosition}};
use feathrise_editor_core::{EditorTextInput, FONT_PATH};
use feathrise_editor_ui::{InteractionButton, colors, localization::label_scene, metrics::FONT_CONTROL};
use feathrise_scene_content::SceneId;
use std::sync::Arc;

#[derive(Clone, Component, Default)]
pub struct OpenSceneTreeSearch;

#[derive(Clone, Component, Default)]
pub struct SearchPopup;
#[derive(Clone, Component, Default)]
pub struct SearchField;
#[derive(Clone, Component, Default)]
pub struct SearchClose;
#[derive(Clone, Component, Default)]
pub struct SearchHint;
#[derive(Clone, Component, Default)]
pub struct ResultsView;
#[derive(Clone, Component, Default)]
pub struct ResultsContent;

#[derive(Clone, Component)]
pub struct ResultSlot { pub slot: usize, pub bound: Option<(u64, usize)> }

#[derive(Clone, PartialEq, Eq)]
pub enum SearchScope { Scene(SceneId), Glb(String) }

pub struct SceneTreeSearchRow { pub label: String, pub path: String }

#[derive(Resource, Default)]
pub struct SceneTreeSearchUi {
    pub scope: Option<SearchScope>,
    pub query: String,
    pub revision: u64,
    pub rows: Option<Arc<Vec<SceneTreeSearchRow>>>,
    pub rows_epoch: u64,
    pub selected: usize,
    pub reveal_selected: bool,
    pub choice: Option<(u64, usize)>,
}

impl SceneTreeSearchUi {
    pub fn is_open(&self) -> bool { self.scope.is_some() }

    pub fn take_choice(&mut self) -> Option<(u64, usize)> { self.choice.take() }

    pub fn present(&mut self, revision: u64, rows: Option<Arc<Vec<SceneTreeSearchRow>>>) {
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

    pub fn invalidate(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.rows_epoch = self.rows_epoch.wrapping_add(1);
        self.rows = None;
        self.selected = 0;
        self.reveal_selected = true;
    }

    pub fn close(&mut self, focus: &mut InputFocus, field: Entity) {
        self.scope = None;
        self.invalidate();
        if focus.get() == Some(field) { focus.clear(); }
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

pub fn popup() -> impl Scene {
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
                    SearchField EditorTextInput ~{Name::new("场景树查找输入")}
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
