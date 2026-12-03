//! 地表文档的弹性表单，接入官方名称输入及公共数值控件。

use feathrise_editor_ui::{
    InteractionButton, NumericInputDisabled, NumericInputScrubConfig, NumericInputScrubSettingsKey,
    NumericInputSpec, NumericScrubFieldOptions, NumericScrubFieldStyle, NumericValue,
    metrics as ui_metrics, spawn_localized_numeric_scrub_field,
};
use bevy::prelude::*;
use bevy::text::{EditableText, EditableTextFilter};
use bevy::ui::FocusPolicy;
use feathrise_editor_surface_model::components::SurfaceTextureThumbnail;

use super::components::{SurfaceButtonKind, SurfaceNumericInput};
use super::types::{
    SurfacePresetAction, SurfacePresetButton, SurfacePresetEditorState, SurfacePresetField,
    SurfaceTextureField,
};
use feathrise_editor_core::EditorTextInput;
use feathrise_editor_ui::colors;

pub(super) fn text_font(face: &Handle<Font>, size: f32) -> TextFont {
    TextFont {
        font: face.clone().into(),
        font_size: ui_metrics::font_size(size).into(),
        ..default()
    }
}

pub(super) fn readonly(parent: &mut ChildSpawnerCommands, face: &Handle<Font>, value: &str) {
    parent.spawn((
        Text::new(value),
        text_font(face, 11.0),
        TextColor(colors::TEXT_MUTED),
        TextLayout::new(Justify::Left, LineBreak::AnyCharacter),
        Node {
            width: Val::Percent(100.0),
            min_width: Val::Px(0.0),
            ..default()
        },
    ));
}

pub(super) fn row(parent: &mut ChildSpawnerCommands, body: impl FnOnce(&mut ChildSpawnerCommands)) {
    parent
        .spawn(Node {
            width: Val::Percent(100.0),
            min_width: Val::Px(0.0),
            flex_wrap: FlexWrap::Wrap,
            column_gap: Val::Px(7.0),
            row_gap: Val::Px(6.0),
            align_items: AlignItems::Center,
            ..default()
        })
        .with_children(body);
}

pub(super) fn action_button(
    parent: &mut ChildSpawnerCommands,
    face: &Handle<Font>,
    label: &str,
    action: SurfacePresetAction,
    kind: SurfaceButtonKind,
    selected: bool,
) {
    let navigation = kind == SurfaceButtonKind::Navigation;
    parent
        .spawn((
            InteractionButton,
            SurfacePresetButton(action),
            kind,
            FocusPolicy::Block,
            Node {
                min_height: Val::Px(if navigation { ui_metrics::ROW_HEIGHT } else { ui_metrics::CONTROL_HEIGHT }),
                max_width: Val::Percent(100.0),
                flex_shrink: 0.0,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                padding: UiRect::axes(Val::Px(6.0), Val::Px(3.0)),
                border: if navigation {
                    UiRect::bottom(Val::Px(2.0))
                } else {
                    UiRect::all(Val::Px(1.0))
                },
                border_radius: BorderRadius::all(Val::Px(if navigation { 0.0 } else { 3.0 })),
                ..default()
            }, // 顶部页签只用底线；按钮按文字自然测宽，窄窗口整枚换行。
            BackgroundColor(if selected {
                colors::SELECT_BG
            } else if navigation {
                Color::NONE
            } else {
                colors::BUTTON_DEV_SMALL_NORMAL
            }),
            BorderColor::all(if selected {
                colors::COPPER_BORDER
            } else if navigation {
                Color::NONE
            } else {
                colors::COPPER_BORDER_WEAK
            }),
        ))
        .with_child((
            feathrise_editor_ui::localization::editor_label(label),
            text_font(face, 11.0),
            TextColor(colors::TEXT_PRIMARY),
            TextLayout::no_wrap(),
            FocusPolicy::Pass,
        ));
}

/// 分组仅有标题与一条弱分隔线，不嵌套游戏菜单面板。
pub(super) fn group(
    parent: &mut ChildSpawnerCommands,
    face: &Handle<Font>,
    heading: &str,
    help: &str,
    body: impl FnOnce(&mut ChildSpawnerCommands),
) {
    parent
        .spawn((
            Node {
                width: Val::Percent(100.0),
                min_width: Val::Px(0.0),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(7.0),
                padding: UiRect::top(Val::Px(8.0)),
                border: UiRect::top(Val::Px(1.0)),
                flex_shrink: 0.0,
                ..default()
            },
            BorderColor::all(colors::COPPER_BORDER_WEAK),
        ))
        .with_children(|section| {
            section.spawn((
                Text::new(heading),
                text_font(face, 13.0),
                TextColor(colors::TEXT_PRIMARY),
                Node { max_width: Val::Percent(100.0), padding: UiRect::right(Val::Px(22.0)), ..default() },
            ));
            if !help.is_empty() { feathrise_editor_ui::context_help::spawn_help_button(section, face, heading, help); }
            body(section);
        });
}

pub(super) fn label_field(
    parent: &mut ChildSpawnerCommands,
    face: &Handle<Font>,
    state: &SurfacePresetEditorState,
    label: &str,
) {
    let active = state.active_field == Some(SurfacePresetField::Label);
    let value = if active {
        state.input_buffer.as_str()
    } else {
        label
    };
    parent
        .spawn(Node {
            min_width: Val::Px(0.0),
            max_width: Val::Percent(100.0),
            flex_basis: Val::Px(180.0),
            flex_grow: 1.0,
            flex_shrink: 1.0,
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            column_gap: Val::Px(ui_metrics::GAP),
            ..default()
        })
        .with_children(|column| {
            column.spawn((feathrise_editor_ui::localization::editor_label("显示名称"), text_font(face, ui_metrics::FONT_CONTROL), TextColor(colors::TEXT_MUTED),
                TextLayout::new(Justify::Left, LineBreak::AnyCharacter),
                Node { width: Val::Px(96.0), height: Val::Px(ui_metrics::label_height("显示名称", 96.0)), min_width: Val::Px(0.0), flex_shrink: 0.0, ..default() }));
            column.spawn((
                InteractionButton,
                SurfacePresetButton(SurfacePresetAction::Focus(SurfacePresetField::Label)),
                EditorTextInput,
                EditableText {
                    max_characters: Some(96),
                    allow_newlines: false,
                    ..EditableText::new(value)
                },
                EditableTextFilter::new(|character| !character.is_control()),
                TextLayout::no_wrap(),
                text_font(face, 11.0),
                TextColor(colors::TEXT_VALUE),
                Node {
                    width: Val::Px(0.0),
                    flex_basis: Val::Px(0.0),
                    flex_grow: 1.0,
                    min_width: Val::Px(0.0),
                    height: Val::Px(ui_metrics::CONTROL_HEIGHT),
                    flex_shrink: 1.0,
                    align_items: AlignItems::Center,
                    padding: UiRect::all(Val::Px(3.0)),
                    border: UiRect::all(Val::Px(1.0)),
                    overflow: Overflow::clip(),
                    ..default()
                },
                BackgroundColor(colors::INPUT_BG),
                BorderColor::all(if active {
                    colors::COPPER_BORDER
                } else {
                    colors::COPPER_BORDER_WEAK
                }),
            )); // 名称输入保留官方选区、光标和中文输入法。
        });
}

pub(super) fn numeric_field(
    parent: &mut ChildSpawnerCommands,
    face: &Handle<Font>,
    marker: SurfaceNumericInput,
    label: &str,
    value: f32,
    busy: bool,
) {
    let field = marker.1;
    let (unit, scrub) = match field {
        // 一倍灵敏度下每 96 个物理像素翻倍，拖动下限与渲染端一致。
        SurfacePresetField::TileMeters => (
            "米",
            NumericInputScrubConfig::exponential(
                std::f32::consts::LN_2 / 96.0, 0.001, 0.01, f32::MAX, 1.0,
            ),
        ),
        SurfacePresetField::NormalStrength | SurfacePresetField::HeightBlendStrength => (
            "",
            NumericInputScrubConfig::linear(0.01, 0.001, 0.0, f32::MAX, 1.0),
        ),
        _ => ("", NumericInputScrubConfig::linear(0.005, 0.001, 0.0, 1.0, 1.0)),
    };
    let width = 152.0;
    let root = spawn_localized_numeric_scrub_field(
        parent,
        marker,
        face.clone(),
        NumericScrubFieldOptions::new(
            label, unit, NumericValue::F32(value),
            // 拖动在字段范围内。文本越界由草稿验证拒绝，避免悄悄钳制精确输入。
            NumericInputSpec::f32_exact().with_replace_on_first_key(true),
            scrub,
        )
        .with_style(NumericScrubFieldStyle {
            width,
            height: ui_metrics::CONTROL_HEIGHT,
            column_gap: 6.0,
            ..default()
        }),
    );
    let mut commands = parent.commands();
    let mut input = commands.entity(root);
    input.entry::<Node>().and_modify(move |mut node| {
        node.flex_basis = px(width);
        node.flex_grow = 1.0;
        node.flex_shrink = 1.0;
        node.min_width = px(0.0);
        node.max_width = percent(100.0);
    }); // 参数区宽时同行均分，窄时跟随表单换行。
    if busy {
        input.insert(NumericInputDisabled);
    }
    if field == SurfacePresetField::TileMeters {
        input.entry::<NumericInputScrubSettingsKey>().and_modify(|mut key| {
            // 延用已落盘的平铺灵敏度键，不用旧业务组件接收输入。
            key.0 = key.0.replacen("::SurfaceNumericInput/", "::SurfaceTileMetersInput/", 1);
        });
    }
}

// 公开锁仍固定 SDK 0.3.0，旧 SDK 使用原公用控件的六位小数规格。
// 含完整精度的 SDK 优先解析同名固有构造器，更新公开锁后即可移除此兼容入口。
#[allow(dead_code)]
trait PublishedNumericInputSpec {
    fn f32_exact() -> Self;
}

impl PublishedNumericInputSpec for NumericInputSpec {
    fn f32_exact() -> Self {
        Self::f32(6)
    }
}

/// 预览和路径绑定同一草稿槽位；异步加载时保留缩略图位置，避免按钮移动。
pub(super) fn texture_row(
    parent: &mut ChildSpawnerCommands,
    face: &Handle<Font>,
    label: &str,
    path: Option<&str>,
    kind: SurfaceTextureField,
) {
    readonly(parent, face, label);
    row(parent, |assets| {
        if let Some(path) = path {
            let size = Val::Px(SurfaceTextureThumbnail::SIZE);
            assets.spawn((
                Node {
                    width: size, height: size, flex_shrink: 0.0,
                    align_items: AlignItems::Center, justify_content: JustifyContent::Center,
                    ..default()
                },
                BackgroundColor(colors::SLOT_BG_DISABLED),
                Pickable::IGNORE,
            )).with_children(|preview| {
                let placeholder = preview.spawn((
                    Text::new("载入中"),
                    text_font(face, 10.0),
                    TextColor(colors::TEXT_MUTED),
                    Pickable::IGNORE,
                )).id();
                preview.spawn((
                    SurfaceTextureThumbnail { path: path.to_owned(), placeholder },
                    ImageNode::default(),
                    Node { display: Display::None, ..default() },
                    Pickable::IGNORE,
                ));
            });
        }
        assets.spawn((
            Text::new(path.unwrap_or("未指定 · 使用内部中性回退")),
            text_font(face, 11.0),
            TextColor(colors::TEXT_VALUE),
            TextLayout::new(Justify::Left, LineBreak::AnyCharacter),
            Node {
                min_width: Val::Px(0.0),
                flex_basis: Val::Px(200.0),
                flex_grow: 1.0,
                flex_shrink: 1.0,
                max_width: Val::Percent(100.0),
                ..default()
            }, // 长路径自然换行；窄正文把操作换到下一行，不压住路径。
        ));
        // 两个操作随路径共同排版，窄窗一起换行，避免清空按钮落到另一处。
        assets.spawn(Node {
            column_gap: Val::Px(7.0),
            row_gap: Val::Px(6.0),
            max_width: Val::Percent(100.0),
            flex_wrap: FlexWrap::Wrap,
            ..default()
        }).with_children(|actions| {
            action_button(actions, face, "选择图片", SurfacePresetAction::ChooseTexture(kind), SurfaceButtonKind::Ordinary, false);
            action_button(actions, face, "清空", SurfacePresetAction::ClearTexture(kind), SurfaceButtonKind::Ordinary, false);
        });
    });
}
