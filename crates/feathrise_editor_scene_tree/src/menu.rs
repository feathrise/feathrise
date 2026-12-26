//! 两种文件树共用同一个对象菜单、创建子菜单和重命名输入区。

use bevy::{prelude::*, ui::{FocusPolicy, RelativeCursorPosition}};
use feathrise_editor_core::{EditorTextInput, FONT_PATH, SceneEditorSystemSet};
use feathrise_editor_scene_model::{
    tree::{SceneMenuAction, menu::*},
    workbench::SceneEditorRoot,
};
use feathrise_editor_ui::{InteractionButton, colors, menu_style, single_line_input};

pub(super) fn install(app: &mut App) {
    app.add_systems(Update, setup.in_set(SceneEditorSystemSet::Tasks));
}

fn label(parent: &mut ChildSpawnerCommands, font: &Handle<Font>, text: &str, color: Color) {
    parent.spawn(menu_style::label(
        feathrise_editor_ui::localization::editor_label(text),
        font,
        color,
    ));
}

fn popup_node(creation: bool) -> Node {
    Node {
        display: if creation { Display::None } else { Display::Flex },
        width: px(if creation { CREATION_WIDTH } else { 184. }),
        ..menu_style::panel()
    }
}

fn spawn_actions(parent: &mut ChildSpawnerCommands, font: &Handle<Font>, creation: bool, arrow: &Handle<Image>) {
    for action in SceneMenuAction::panel_actions(creation) {
        let color = if action == SceneMenuAction::DeleteGlbFile { colors::DANGER_TEXT } else { colors::TEXT_PRIMARY };
        if action == SceneMenuAction::NewSocket {
            for &name in feathrise_scene_content::sockets::NAMES {
                parent.spawn((MenuButton(action), SubmenuItem::Socket(name), menu_style::item()))
                    .with_children(|parent| label(parent, font, "", color));
            }
        }
        let mut item = parent.spawn((MenuButton(action), menu_style::item()));
        if creation { item.insert(SubmenuItem::GlbCreation); }
        item.with_children(|parent| {
            label(parent, font, "", color);
            if action.opens_submenu() {
                parent.spawn(menu_style::arrow(arrow));
            }
        });
    }
}

pub fn setup(
    mut commands: Commands,
    roots: Query<Entity, Added<SceneEditorRoot>>,
    assets: Res<AssetServer>,
) {
    if roots.is_empty() {
        return;
    }
    let font = feathrise_editor_core::editor_font(&assets, FONT_PATH);
    let arrow = assets.load(menu_style::ARROW_ICON);
    for root in &roots {
        commands.entity(root).with_children(|parent| {
            parent
                .spawn((
                    Backdrop,
                    Node {
                        display: Display::None,
                        position_type: PositionType::Absolute,
                        width: percent(100),
                        height: percent(100),
                        ..default()
                    },
                    GlobalZIndex(428),
                    FocusPolicy::Block,
                ))
                .with_children(|overlay| {
                    overlay
                        .spawn((
                            Popup,
                            popup_node(false),
                            feathrise_editor_ui::EditorScrollArea,
                            ScrollPosition::default(),
                            bevy::ui::RelativeCursorPosition::default(),
                            BackgroundColor(colors::PANEL_BG_STRONG),
                            BorderColor::all(colors::COPPER_BORDER_WEAK),
                            FocusPolicy::Block,
                        ))
                        .with_children(|popup| {
                            spawn_actions(popup, &font, false, &arrow);
                            popup
                                .spawn((
                                    RenamePanel,
                                    Node {
                                        display: Display::None,
                                        width: percent(100),
                                        min_width: px(0),
                                        flex_direction: FlexDirection::Column,
                                        row_gap: px(6),
                                        flex_shrink: 0.0,
                                        ..default()
                                    },
                                ))
                                .with_children(|rename| {
                                    rename.spawn((RenameLabel, menu_style::label(Text::new("名称"), &font, colors::TEXT_PRIMARY)));
                                    rename
                                        .spawn((
                                            InteractionButton,
                                            RenameField,
                                            Node {
                                                height: px(30),
                                                width: percent(100),
                                                min_width: px(0),
                                                padding: UiRect::horizontal(px(5)),
                                                align_items: AlignItems::Center,
                                                flex_shrink: 0.0,
                                                border: UiRect::all(px(1)),
                                                overflow: Overflow::clip(),
                                                ..default()
                                            },
                                            BackgroundColor(colors::INPUT_BG),
                                            BorderColor::all(colors::COPPER_BORDER),
                                        ))
                                        .with_child((
                                            RenameInput,
                                            EditorTextInput,
                                            single_line_input("", 128),
                                            TextFont {
                                                font: font.clone().into(),
                                                font_size: 11.0.into(),
                                                ..default()
                                            },
                                            TextColor(colors::TEXT_PRIMARY),
                                            TextLayout::no_wrap(),
                                            bevy::text::LineHeight::Px(20.0),
                                            Node {
                                                width: percent(100),
                                                min_width: px(0),
                                                height: px(20),
                                                overflow: Overflow::clip(),
                                                ..default()
                                            },
                                        ));
                                    rename
                                        .spawn((
                                            RenameConfirm,
                                            menu_style::item(),
                                        ))
                                        .with_children(|parent| label(parent, &font, "确认", colors::TEXT_PRIMARY));
                                    rename
                                        .spawn((
                                            RenameCancel,
                                            menu_style::item(),
                                        ))
                                        .with_children(|parent| label(parent, &font, "取消", colors::TEXT_PRIMARY));
                                });
                        });
                    // 侧面板与主面板为同级，主菜单自身的尺寸与滚动布局不会因展开变化。
                    overlay.spawn((SubmenuPopup { font: font.clone(), ..default() }, popup_node(true),
                        feathrise_editor_ui::EditorScrollArea, ZIndex(1), ScrollPosition::default(),
                        RelativeCursorPosition::default(), BackgroundColor(colors::PANEL_BG_STRONG),
                        BorderColor::all(colors::COPPER_BORDER_WEAK), FocusPolicy::Block))
                        .with_children(|panel| spawn_actions(panel, &font, true, &arrow));
                });
        });
    }
}
