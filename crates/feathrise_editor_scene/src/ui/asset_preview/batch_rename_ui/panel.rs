//! 复用公共对话框、数据表列宽、滚动条和单行文本控件。用户名称与编辑器文案分开呈现。
use super::*;
use bevy::{input_focus::tab_navigation::TabIndex, text::TextCursorStyle};
use data_table::{Column, Table};
use feathrise_editor_animation_model::data::ContentRename;

fn typography(font: &Handle<Font>) -> TextFont {
    TextFont { font: font.clone().into(), font_size: px(ui::metrics::FONT_CONTROL).into(), ..default() }
}

fn label(font: &Handle<Font>, text: &str, color: Color) -> impl Bundle {
    (Text::new(text.to_owned()), typography(font), TextColor(color), TextLayout::no_wrap(), Pickable::IGNORE)
}

fn field(font: &Handle<Font>, key: BatchRenameField, value: &str) -> impl Bundle {
    (key, EditorTextInput, TabIndex(0), TextCursorStyle::default(), FocusPolicy::Block,
        EditableText { allow_newlines: false, ..EditableText::new(value) },
        typography(font), TextColor(colors::TEXT_PRIMARY), TextLayout::no_wrap(),
        Node {
            width: if matches!(key, BatchRenameField::Name(_)) { percent(100) } else { px(128) },
            min_width: px(0), height: px(26), padding: UiRect::horizontal(px(5)), border: UiRect::all(px(1)),
            overflow: Overflow::clip(), ..default()
        },
        BackgroundColor(colors::INPUT_BG), BorderColor::all(colors::INPUT_BORDER))
}

pub(super) fn spawn(commands: &mut Commands, root: Entity, font: Handle<Font>, ticket: u64, locale: EditorLocale) {
    let text = |s: &'static str| locale.editor_label(s);
    let button = |parent: &mut ChildSpawnerCommands, key, title| {
        ui::spawn_custom_text_button(parent, key, font.clone(), text(title), ui::dialog_button_style(key == BatchRenameAction::Apply));
    };
    // 只拦截面板范围的鼠标。切标签或更改选区仍由同一身份校验撤销预览。
    let overlay = commands.spawn((Panel { ticket, locale, font: font.clone() }, ChildOf(root), Pickable::IGNORE,
        Node { position_type: PositionType::Absolute, left: px(0), top: px(0), width: percent(100), height: percent(100),
            align_items: AlignItems::Center, justify_content: JustifyContent::Center, ..default() })).id();
    let frame = commands.spawn((ChildOf(overlay), WorkbenchFloatingPanel, RelativeCursorPosition::default(),
        GlobalZIndex(430), FocusPolicy::Block, ui::UiInteraction::default(),
        Node { width: px(910), height: px(540), max_width: percent(96), max_height: percent(95), ..ui::dialog_panel_node() },
        BackgroundColor(colors::DIALOG_BG), BorderColor::all(colors::DIALOG_BORDER))).id();
    commands.spawn((ChildOf(frame), ui::dialog_header_node(), BackgroundColor(colors::DIALOG_HEADER_BG),
        BorderColor::all(colors::DIALOG_BORDER))).with_child(label(&font, text("批量重命名"), colors::TEXT_PRIMARY));
    let body = commands.spawn((ChildOf(frame), Node { flex_grow: 1., ..ui::dialog_body_node() })).id();
    commands.spawn((ChildOf(body), Node { width: percent(100), flex_wrap: FlexWrap::Wrap, column_gap: px(8),
        row_gap: px(4), flex_shrink: 0., align_items: AlignItems::Center, ..default() })).with_children(|p| {
        p.spawn(label(&font, text("前缀"), colors::TEXT_MUTED));
        p.spawn(field(&font, BatchRenameField::Prefix, ""));
        p.spawn(label(&font, text("后缀"), colors::TEXT_MUTED));
        p.spawn(field(&font, BatchRenameField::Suffix, ""));
        button(p, BatchRenameAction::Affix, "按原名生成并预检");
    });
    commands.spawn((ChildOf(body), Text::new(text("改名后请复核按名称查找骨骼或挂点的外部引用。")),
        typography(&font), TextColor(colors::TEXT_MUTED)));
    let table = commands.spawn((ChildOf(body), Table::new([
        Column::flex(86., 1.), Column::flex(108., 1.7), Column::flex(130., 2.), Column::flex(150., 2.1),
    ]), Node { flex_direction: FlexDirection::Column, width: percent(100), min_height: px(0),
        flex_grow: 1., ..default() })).id();
    let header = commands.spawn((ChildOf(table), data_table::row(None))).id();
    for (i, title) in ["原始编号", "原名称", "新名称", "冲突原因"].into_iter().enumerate() {
        let mut cell = commands.spawn((ChildOf(header), data_table::cell(table, i)));
        cell.with_child(label(&font, text(title), colors::TEXT_MUTED));
        if i < 3 { cell.with_child(data_table::resize_handle(table, i)); }
    }
    let viewport = commands.spawn((ChildOf(table), Viewport, RelativeCursorPosition::default(), ui::EditorScrollArea,
        Node { width: percent(100), min_height: px(0), flex_grow: 1., overflow: Overflow::scroll_y(),
            flex_direction: FlexDirection::Column, ..default() })).id();
    commands.spawn((ChildOf(viewport), List { table }, Node { width: percent(100), height: px(0),
        flex_shrink: 0., ..default() }));
    commands.spawn((ChildOf(frame), ui::dialog_footer_node(), BorderColor::all(colors::DIALOG_BORDER)))
        .with_children(|p| {
            p.spawn((Status, Text::new(""), typography(&font), TextColor(colors::TEXT_ACCENT),
                Node { flex_grow: 1., min_width: px(0), ..default() }));
            button(p, BatchRenameAction::Check, "预检");
            button(p, BatchRenameAction::Cancel, "取消");
            button(p, BatchRenameAction::Apply, "确认改名");
        });
}

pub(super) fn row(
    commands: &mut Commands, list: Entity, table: Entity, panel: &Panel,
    index: usize, row: &ContentRename, checked: bool,
) {
    let (font, locale) = (&panel.font, panel.locale);
    let (mut node, fill, border, pick) = data_table::row(Some(index));
    node.position_type = PositionType::Absolute;
    node.top = px(index as f32 * PITCH);
    node.height = px(PITCH);
    let line = commands.spawn((Slot(index), ChildOf(list), node, fill, border, pick)).id();
    let cell = |i| (ChildOf(line), data_table::cell(table, i));
    let id = format!("{}[{}]", row.item.kind.key(), row.item.id);
    commands.spawn(cell(0)).with_child(label(font, &id, colors::TEXT_MUTED));
    let old = if row.old_name.is_empty() { locale.editor_label("未命名") } else { row.old_name.as_str() };
    commands.spawn(cell(1)).with_child((
        #[cfg(feature = "validation")]
        RenameOriginal(row.item),
        label(font, old, colors::TEXT_PRIMARY),
    ));
    commands.spawn(cell(2)).with_child((
        #[cfg(any(test, feature = "validation"))]
        RenameRow(row.item),
        field(font, BatchRenameField::Name(index), &row.new_name),
    ));
    let reason = if checked { row.conflict.as_deref().unwrap_or("") } else { "" };
    commands.spawn(cell(3)).with_child((
        RenameConflict(#[cfg(feature = "validation")] row.item),
        label(font, &locale.editor_notice(reason), colors::DANGER_TEXT),
    ));
}
