//! 草本与模型共用的响应式正文和画布挂载点。相机、导航、渲染和裁剪归公共视口所有。

use super::super::widgets::text_font;
use crate::ui::{
    asset_preview::{EmbeddedPreviewHost, EmbeddedPreviewIdle},
    theme as colors,
};
use bevy::{prelude::*, text::LineBreak};

pub(super) fn columns(
    parent: &mut ChildSpawnerCommands,
    preview: impl FnOnce(&mut ChildSpawnerCommands),
    fields: impl FnOnce(&mut ChildSpawnerCommands),
) {
    parent
        .spawn(Node {
            width: percent(100),
            min_width: px(0),
            flex_wrap: FlexWrap::Wrap,
            align_items: AlignItems::Start,
            column_gap: px(12),
            row_gap: px(12),
            margin: UiRect::top(px(6)),
            ..default()
        })
        .with_children(|row| {
            column(row, preview);
            column(row, fields);
        });
}

fn column(parent: &mut ChildSpawnerCommands, body: impl FnOnce(&mut ChildSpawnerCommands)) {
    parent
        .spawn((
            Node {
                flex_grow: 1.0,
                flex_basis: px(310),
                min_width: px(0),
                max_width: percent(100),
                flex_direction: FlexDirection::Column,
                padding: UiRect::all(px(10)),
                border: UiRect::all(px(1)),
                border_radius: BorderRadius::all(px(4)),
                row_gap: px(8),
                ..default()
            },
            BackgroundColor(colors::PANEL_BG_SECTION),
            BorderColor::all(colors::COPPER_BORDER_WEAK),
        ))
        .with_children(body);
}

pub(super) fn title(parent: &mut ChildSpawnerCommands, font: &Handle<Font>, label: &str) {
    parent.spawn((
        Text::new(label),
        text_font(font, 13.0),
        TextColor(colors::TEXT_PRIMARY),
        TextLayout::new(Justify::Left, LineBreak::AnyCharacter),
        Node { flex_grow: 1.0, min_width: px(0), ..default() },
    ));
}

pub(super) fn host(parent: &mut ChildSpawnerCommands, font: &Handle<Font>, hint: &str) {
    parent
        .spawn((
            EmbeddedPreviewHost,
            Node { width: percent(100), min_width: px(0), flex_direction: FlexDirection::Column, ..default() },
        ))
        .with_child((
            EmbeddedPreviewIdle,
            Text::new(hint),
            text_font(font, 11.0),
            TextColor(colors::TEXT_MUTED),
            TextLayout::new(Justify::Left, LineBreak::AnyCharacter),
            Node { display: Display::None, width: percent(100), ..default() },
        ));
}
