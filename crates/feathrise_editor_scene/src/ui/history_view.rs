//! 只读投影当前命令目标。换标签、撤销和保存回执都刷新同一个面板，行本身没有执行动作。

use super::action_availability::{EditorActionInputs, history::HistoryKey};
use crate::{
    components::SceneEditorRoot,
    resources::{SceneEditorState, SceneEditorViewportState},
    workbench::{WorkbenchFloatingPanel, WorkbenchFloatingPanels},
};
use bevy::{input::mouse::MouseWheel, prelude::*, text::LineBreak, ui::{FocusPolicy, RelativeCursorPosition}};
use feathrise_editor_core::{EditorSettings, editor_scroll_delta};
use feathrise_editor_ui::{
    self as ui, EditorButtonClick, EditorScrollArea, InteractionButton, UiInteraction,
    colors as c, localization::{EditorLocale, LocalizedText},
};

// 记录可换行。每页只取可阅读的一小段，保留原栈全部记录，不在打开时展开整个文档。
const PAGE: usize = 8;

#[cfg(test)]
mod tests;

#[derive(Component, Clone, Default)]
pub(crate) struct HistoryToggle;
#[derive(Component)]
pub(crate) struct HistoryLine(usize);
#[derive(Component)]
struct HistoryPanel;
#[derive(Component)]
struct List;
#[derive(Component, PartialEq)]
enum Control { Close, Previous, Next }
#[derive(Default)]
struct View {
    key: Option<HistoryKey>,
    page: usize,
    locale: EditorLocale,
}

pub(crate) fn install(app: &mut App) {
    app.add_systems(Update, (mount, present).chain().in_set(crate::SceneEditorSystemSet::Presentation));
}

pub(super) fn toggle() -> impl Scene {
    use bevy::text::FontSourceTemplate;
    bsn! {
        InteractionButton HistoryToggle @feathrise_editor_ui::dialog_button_colors_scene(false)
        Node { height: px(26), flex_shrink: 0., align_items: AlignItems::Center,
            justify_content: JustifyContent::Center, padding: UiRect::horizontal(px(6)) }
        BackgroundColor(c::BUTTON_DEV_SMALL_NORMAL)
        Children [
            Text("撤销历史") @feathrise_editor_ui::localization::label_scene("撤销历史") Pickable::IGNORE
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(super::scene::FONT_PATH)),
                font_size: px(feathrise_editor_ui::metrics::FONT_CONTROL) } TextColor(c::TEXT_PRIMARY)
        ]
    }
}

fn mount(mut commands: Commands, roots: Query<Entity, Added<SceneEditorRoot>>, assets: Res<AssetServer>) {
    if roots.is_empty() { return; }
    let font = feathrise_editor_core::editor_font(&assets, super::scene::FONT_PATH);
    let label = |size: f32| (Text::default(), TextFont { font: font.clone().into(), font_size: size.into(), ..default() },
        TextColor(c::TEXT_PRIMARY), Pickable::IGNORE);
    for root in &roots {
        commands.entity(root).with_children(|root| {
            root.spawn((HistoryPanel, WorkbenchFloatingPanel, UiInteraction::None, FocusPolicy::Block, GlobalZIndex(424), ZIndex(1),
                BackgroundColor(c::DIALOG_BG), BorderColor::all(c::DIALOG_BORDER),
                Node { display: Display::None, position_type: PositionType::Absolute, top: px(38), right: px(8),
                    width: px(396), max_width: percent(94), max_height: percent(78), ..ui::dialog_panel_node() },
            )).with_children(|panel| {
                panel.spawn((ui::dialog_header_node(), BackgroundColor(c::DIALOG_HEADER_BG), BorderColor::all(c::DIALOG_BORDER)))
                    .with_children(|header| {
                        header.spawn((label(ui::metrics::FONT_BODY), LocalizedText::new("history.caption")));
                        let style = ui::dialog_close_button_style();
                        header.spawn((Control::Close, InteractionButton, Node { margin: UiRect::left(Val::Auto), ..style.node },
                            style.colors, BackgroundColor(style.colors.normal), BorderColor::all(c::DIALOG_BORDER)))
                            .with_child((Text::new("×"), TextFont { font: font.clone().into(), font_size: style.font_size.into(), ..default() },
                                TextColor(c::TEXT_PRIMARY), Pickable::IGNORE));
                    });
                panel.spawn((List, EditorScrollArea, ScrollPosition::default(), RelativeCursorPosition::default(),
                    Node { overflow: Overflow::scroll_y(), ..ui::dialog_body_node() },
                )).with_children(|body| {
                    for slot in 0..=PAGE {
                        body.spawn((HistoryLine(slot), label(ui::metrics::FONT_CONTROL), TextLayout::linebreak(LineBreak::AnyCharacter),
                            Node { flex_shrink: 0., width: percent(100), min_width: px(0), ..default() }));
                    }
                });
                panel.spawn((Node { min_height: px(0), padding: UiRect::horizontal(px(12)), border: UiRect::ZERO,
                    ..ui::dialog_footer_node() }, BackgroundColor(c::DIALOG_HEADER_BG)))
                    .with_children(|bar| {
                        for (action, key) in [(Control::Previous, "label.previous-page"), (Control::Next, "label.next-page")] {
                            let style = ui::dialog_button_style(false);
                            bar.spawn((action, InteractionButton, Node { margin: UiRect::vertical(px(6)), ..style.node },
                                style.colors, BackgroundColor(style.colors.normal),
                                BorderColor::all(c::DIALOG_BORDER))).with_child((label(ui::metrics::FONT_CONTROL), LocalizedText::new(key)));
                        }
                    });
            });
        });
    }
}

fn present(
    (editor, viewport, settings, locale, files): (Res<SceneEditorState>, Option<Res<SceneEditorViewportState>>,
        Option<Res<EditorSettings>>, Option<Res<EditorLocale>>, Option<Res<super::file_manager::FileManagerState>>),
    inputs: EditorActionInputs, modals: super::input_ownership::EditorModals,
    mut view: Local<View>,
    toggles: Query<&EditorButtonClick, With<HistoryToggle>>,
    mut window: Query<(Entity, &mut Node), (With<HistoryPanel>, Without<Control>, Without<HistoryLine>)>,
    mut controls: Query<(&Control, &EditorButtonClick, &mut Node), Without<HistoryLine>>,
    mut labels: Query<(&HistoryLine, &mut Text, &mut Node, &mut TextColor)>,
    mut list: Query<(&mut ScrollPosition, &ComputedNode, &RelativeCursorPosition), With<List>>,
    panels: WorkbenchFloatingPanels, mut wheels: MessageReader<MouseWheel>,
    keys: Res<ButtonInput<KeyCode>>, focus: Option<Res<bevy::input_focus::InputFocus>>,
    fields: super::input_ownership::FieldFocus, mut numbers: MessageReader<ui::NumericInputCommitted>,
    scrub: Option<Res<ui::ActiveNumericInputScrub>>,
) {
    let Ok((entity, mut panel)) = window.single_mut() else { return };
    let opening = toggles.iter().any(EditorButtonClick::is_clicked);
    let numeric_cancel = numbers.read().any(|event| event.outcome == ui::NumericInputCommitOutcome::Canceled);
    let hidden = panel.display == Display::None;
    if hidden && !opening { wheels.clear(); return; }
    let clicked = controls.iter().find(|(_, click, _)| click.is_clicked()).map(|(action, ..)| action);
    // 打开工程使用文件管理器的模态遮罩，普通文件窗仍可和历史并排浏览。
    if modals.blocks_help(&editor) || files.is_some_and(|s| s.project_picker_id().is_some())
        || !hidden && (opening || clicked == Some(&Control::Close)
        || keys.just_pressed(KeyCode::Escape) && !fields.occupied() && !numeric_cancel
            && !scrub.as_ref().is_some_and(|state| state.owns_mouse())
            && focus.as_ref().is_none_or(|f| f.get().is_none())) {
        panel.display = Display::None;
        view.key = None;
        return;
    }
    if hidden { panel.display = Display::Flex; }
    let Ok((mut scroll, layout, cursor)) = list.single_mut() else { return };
    for event in wheels.read() {
        if cursor.cursor_over() && panels.hovered() == Some(entity) && !modals.captures_pointer() {
            let max = (layout.content_size().y - layout.size().y).max(0.) * layout.inverse_scale_factor();
            scroll.y = (scroll.y + editor_scroll_delta(settings.as_deref(), event.unit, event.y, 54.)).clamp(0., max);
        }
    }
    let locale = locale.as_deref().copied().unwrap_or_default();
    let status = inputs.snapshot(&editor, viewport.as_deref());
    let history = inputs.history(&status);
    let changed = match (&history, &view.key) {
        (Some(history), Some(key)) => !history.matches(key),
        (None, None) => false,
        _ => true,
    };
    if !opening && !changed && clicked.is_none() && view.locale == locale { return; }
    let last = history.as_ref().map_or(0, |h| h.len / PAGE);
    // 先列当前位置附近的操作。换文档、重开或历史分支改变时不沿用旧翻页。
    view.page = if changed || opening {
        history.as_ref().map_or(0, |h| h.cursor / PAGE)
    } else {
        match clicked {
            Some(Control::Previous) => view.page.saturating_sub(1),
            Some(Control::Next) => (view.page + 1).min(last),
            _ => view.page,
        }
    };
    view.key = history.as_ref().map(|h| h.key());
    view.locale = locale;
    scroll.0 = Vec2::ZERO;
    for (action, _, mut node) in &mut controls {
        node.display = if match action {
            Control::Previous => view.page > 0,
            Control::Next => view.page < last,
            Control::Close => true,
        } { Display::Flex } else { Display::None };
    }
    let saved = history.as_ref().and_then(|history| history.saved());
    for (line, mut text, mut node, mut color) in &mut labels {
        let slot = line.0;
        let entry = if let Some(h) = &history {
            if slot == 0 {
                let saved = saved.map_or_else(|| locale.text("history.untracked").to_owned(),
                    |n| format!("{} {n}", locale.text("history.saved")));
                let position = locale.format("history.position", &[("cursor", h.cursor.to_string()),
                    ("total", h.len.to_string()), ("saved", saved)]);
                Some((format!("{}\n{position}", h.title()), c::TEXT_PRIMARY))
            } else {
                let pos = (view.page + 1) * PAGE - slot;
                let summary = if pos == 0 { Some(locale.text("history.initial").to_owned()) } else { h.row(pos, locale) };
                summary.map(|label| {
                    let mut value = format!("{pos}   {label}");
                    if pos == h.cursor { value.push_str(&format!("  ·  {}", locale.text("history.current"))); }
                    if Some(pos) == saved { value.push_str(&format!("  ·  {}", locale.text("history.saved"))); }
                    (value, if pos == h.cursor { c::TEXT_ACCENT } else if pos > h.cursor { c::TEXT_MUTED } else { c::TEXT_PRIMARY })
                })
            }
        } else {
            (slot == 0).then(|| (locale.text("history.absent").to_owned(), c::TEXT_MUTED))
        };
        node.display = if let Some((value, tint)) = entry {
            **text = value;
            color.0 = tint;
            Display::Flex
        } else {
            text.clear();
            Display::None
        };
    }
}
