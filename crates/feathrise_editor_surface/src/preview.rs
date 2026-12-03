//! 地表工作台右栏只提供公共画布的挂载点、平铺开关和世界尺度回显。

use bevy::prelude::*;
use feathrise_editor_core::EmbeddedPreviewHost;
use feathrise_editor_ui::colors;

use super::{
    components::SurfaceButtonKind,
    types::{SurfacePresetAction, SurfaceTab},
    widgets::{action_button, row, text_font},
};

/// 正文窄窗换行和实际预览位置的验收定位点。
#[derive(Component)]
pub struct SurfaceTexturePreview;

#[derive(Component)]
pub(super) struct PreviewCanvas(pub u64);

#[derive(Component, Default)]
pub(super) struct PreviewCaption {
    pub repeats: f32,
    pub phase: String,
}

pub(crate) fn spawn(parent: &mut ChildSpawnerCommands, font: &Handle<Font>, tab: &SurfaceTab) {
    parent
        .spawn((
            SurfaceTexturePreview,
            Node {
                flex_basis: Val::Px(270.0),
                flex_grow: 1.0,
                min_width: Val::Px(0.0),
                max_width: Val::Percent(100.0),
                align_self: AlignSelf::FlexStart,
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(7.0),
                ..default()
            },
        ))
        .with_children(|panel| {
            row(panel, |header| {
                header.spawn((
                    Text::new("坡面材质预览"),
                    text_font(font, 13.0),
                    TextColor(colors::TEXT_PRIMARY),
                    Node {
                        flex_grow: 1.0,
                        ..default()
                    },
                ));
                action_button(
                    header,
                    font,
                    "平铺边界",
                    SurfacePresetAction::TogglePreviewGrid,
                    SurfaceButtonKind::Ordinary,
                    tab.preview_grid_visible,
                );
            });
            panel.spawn((
                EmbeddedPreviewHost,
                PreviewCanvas(tab.id),
                Node {
                    width: Val::Percent(100.0),
                    min_width: Val::Px(0.0),
                    flex_direction: FlexDirection::Column,
                    ..default()
                },
            ));
            panel.spawn((
                PreviewCaption::default(),
                Text::new("8 m × 8 m"),
                text_font(font, 11.0),
                TextColor(colors::TEXT_MUTED),
                TextLayout::new(Justify::Left, LineBreak::AnyCharacter),
            ));
        });
}
