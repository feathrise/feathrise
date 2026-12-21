//! 固定栏与浮动文件窗借用同一个收藏、最近访问面板和可见行池。
use bevy::{prelude::*, ui::FocusPolicy};
use feathrise_editor_core::FONT_PATH;
use feathrise_editor_file_manager_model::{
    browser::BrowserSessions, shortcuts::{components::*, constants::*, resources::AssetShortcuts, types::*},
};
use feathrise_editor_scene_model::workbench::EditorTooltipTarget;
use feathrise_editor_ui::{InteractionButton, UiInteraction, colors, localization::EditorLocale, metrics as ui_metrics};

pub(super) fn setup_rows(
    mut commands: Commands,
    lists: Query<(Entity, &ShortcutList), Added<ShortcutList>>,
    assets: Res<AssetServer>,
) {
    if lists.is_empty() {
        return;
    }
    let font: bevy::text::FontSource = feathrise_editor_core::editor_font(&assets, FONT_PATH).into();
    for (entity, list) in &lists {
        let section = list.0;
        let count = if section == Section::Favorites {
            FAVORITES
        } else {
            RECENT
        };
        commands.entity(entity).with_children(|parent| {
            for slot in 0..count {
                parent
                    .spawn((
                        ShortcutRow { section, slot },
                        Node {
                            display: Display::None,
                            width: percent(100),
                            height: px(ROW_HEIGHT),
                            min_width: px(0),
                            flex_shrink: 0.0,
                            column_gap: px(2),
                            ..default()
                        },
                    ))
                    .with_children(|row| {
                        row.spawn((
                            InteractionButton,
                            ShortcutAction::Locate(section),
                            ShortcutBinding::default(),
                            Node {
                                height: px(ROW_HEIGHT),
                                flex_grow: 1.0,
                                flex_basis: px(0),
                                min_width: px(0),
                                align_items: AlignItems::Center,
                                padding: UiRect::horizontal(px(5)),
                                overflow: Overflow::clip(),
                                ..default()
                            },
                            BackgroundColor(colors::SLOT_BG),
                            FocusPolicy::Block,
                        ))
                        .with_child((
                            ShortcutLabel,
                            Text::new(""),
                            TextLayout::no_wrap(),
                            TextFont {
                                font: font.clone(),
                                font_size: ui_metrics::FONT_CONTROL.into(),
                                ..default()
                            },
                            TextColor(colors::TEXT_PRIMARY),
                            FocusPolicy::Pass,
                        ));
                        row.spawn((
                            InteractionButton,
                            ShortcutAction::Remove(section),
                            ShortcutBinding::default(),
                            Node {
                                width: px(24),
                                height: px(ROW_HEIGHT),
                                flex_shrink: 0.0,
                                align_items: AlignItems::Center,
                                justify_content: JustifyContent::Center,
                                ..default()
                            },
                            BackgroundColor(colors::BUTTON_DEV_SMALL_NORMAL),
                            FocusPolicy::Block,
                        ))
                        .with_child((
                            Text::new("×"),
                            TextLayout::no_wrap(),
                            TextFont {
                                font: font.clone(),
                                font_size: 12.0.into(),
                                ..default()
                            },
                            TextColor(colors::TEXT_MUTED),
                            FocusPolicy::Pass,
                        ));
                    });
            }
        });
    }
}

pub fn list_height(count: usize) -> f32 {
    (count as f32 * ROW_HEIGHT + count.saturating_sub(1) as f32 * ROW_GAP).min(LIST_HEIGHT)
}

pub(super) fn sync(
    state: Res<AssetShortcuts>,
    locale: Option<Res<EditorLocale>>,
    (floating, mut previous_floating): (Option<Res<BrowserSessions>>, Local<Option<bool>>),
    new_rows: Query<(), Added<ShortcutRow>>,
    mut lists: Query<
        (&ShortcutList, &mut Node, &mut ScrollPosition),
        (
            Without<ShortcutRow>,
            Without<ShortcutEmpty>,
            Without<ShortcutFeedback>,
        ),
    >,
    mut rows: Query<
        (&ShortcutRow, &mut Node, &Children),
        (
            Without<ShortcutList>,
            Without<ShortcutEmpty>,
            Without<ShortcutFeedback>,
        ),
    >,
    mut bindings: Query<(&mut ShortcutBinding, &Children, Option<&mut feathrise_editor_ui::EditorButtonClick>)>,
    mut text: Query<&mut Text>,
    counts: Query<(Entity, &ShortcutCount)>,
    mut panels: Query<
        (&ShortcutPanel, &mut Node),
        (Without<ShortcutList>, Without<ShortcutRow>, Without<ShortcutEmpty>, Without<ShortcutFeedback>),
    >,
    mut empty: Query<
        (Entity, &ShortcutEmpty, &mut Node),
        (
            Without<ShortcutList>,
            Without<ShortcutRow>,
            Without<ShortcutFeedback>,
        ),
    >,
    mut feedback: Query<
        (Entity, &mut Node),
        (
            With<ShortcutFeedback>,
            Without<ShortcutList>,
            Without<ShortcutRow>,
            Without<ShortcutEmpty>,
        ),
    >,
    labels: Query<(), With<ShortcutLabel>>,
    mut colors_query: Query<&mut TextColor, With<ShortcutLabel>>,
    mut toggles: Query<(&ShortcutAction, &UiInteraction, &mut BackgroundColor, &mut BorderColor), With<EditorTooltipTarget>>,
    mut buttons: Query<
        (&UiInteraction, &mut BackgroundColor),
        (With<ShortcutAction>, Without<EditorTooltipTarget>, Changed<UiInteraction>),
    >,
) {
    // 交互回显不依赖记录变更；稳定帧不重写文字或整个行池。
    for (interaction, mut color) in &mut buttons {
        color.0 = match interaction {
            UiInteraction::Pressed => colors::BUTTON_DEV_SMALL_PRESSED,
            UiInteraction::Hovered => colors::BUTTON_DEV_SMALL_HOVERED,
            _ => colors::BUTTON_DEV_SMALL_NORMAL,
        };
    }
    for (action, interaction, mut background, mut border) in &mut toggles {
        let ShortcutAction::Collapse(section) = action else { continue; };
        let expanded = state.expanded(*section);
        background.set_if_neq(BackgroundColor(match (*interaction, expanded) {
            (UiInteraction::Pressed, _) => colors::SELECT_BG_PRESSED,
            (UiInteraction::Hovered, _) => colors::SELECT_BG_HOVER,
            (UiInteraction::None, true) => colors::SELECT_BG,
            _ => colors::BUTTON_DEV_SMALL_NORMAL,
        }));
        border.set_if_neq(BorderColor::all(if expanded { colors::INPUT_ACTIVE_BORDER } else { colors::COPPER_BORDER_WEAK }));
    }
    // 正文挂到活动窗时只展开该窗所选分区，固定栏图标继续读取自己的展开偏好。
    let recent = floating.as_ref().and_then(|browser| browser.shortcut_recent());
    let host_changed = *previous_floating != recent;
    *previous_floating = recent;
    let expanded = |section: Section| recent.map_or_else(|| state.expanded(section), |recent| recent == (section == Section::Recent));
    if !host_changed && !state.is_changed() && new_rows.is_empty()
        && !locale.as_ref().is_some_and(|locale| locale.is_changed()) {
        return;
    }
    let locale = locale.as_deref().copied().unwrap_or_default();
    for (section, mut node) in &mut panels {
        // 正文整体随图标展开，折叠后释放标题、管理动作和列表所占的高度。
        let display = if expanded(section.0) { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
    }
    for (list, mut node, mut scroll) in &mut lists {
        let count = state.entries(list.0).len();
        node.display = if expanded(list.0) && count > 0 {
            Display::Flex
        } else {
            Display::None
        };
        node.height = px(list_height(count));
        let maximum = (count as f32 * ROW_HEIGHT + count.saturating_sub(1) as f32 * ROW_GAP
            - LIST_HEIGHT)
            .max(0.0);
        scroll.y = scroll.y.clamp(0.0, maximum); // 删除或收缩后不能留下只有底部空白的旧滚动偏移。
    }
    for (row, mut node, children) in &mut rows {
        let entry = state.entries(row.section).get(row.slot);
        node.display = if entry.is_some() {
            Display::Flex
        } else {
            Display::None
        };
        for child in children {
            let Ok((mut binding, descendants, click)) = bindings.get_mut(*child) else {
                continue;
            };
            let target = entry.map(|entry| entry.target.clone());
            if binding.0 != target {
                if let Some(mut click) = click { click.invalidate(); } // 收藏/最近条目重排不能改派仍按住的按钮。
                binding.0 = target;
            }
            for label in descendants {
                if !labels.contains(*label) {
                    continue;
                }
                let value = entry.map_or(String::new(), |entry| {
                    format!(
                        "{}{}{} {}",
                        if entry.available { "" } else { locale.text("asset.shortcuts.invalid") },
                        if entry.available { "" } else { " " },
                        if entry.target.is_directory {
                            locale.text("asset.shortcuts.folder")
                        } else {
                            locale.text("asset.shortcuts.file")
                        },
                        entry
                            .target
                            .path
                            .strip_prefix("assets/")
                            .unwrap_or(&entry.target.path)
                    )
                });
                if let Ok(mut label_text) = text.get_mut(*label)
                    && label_text.0 != value
                {
                    label_text.0 = value;
                }
                if let Ok(mut color) = colors_query.get_mut(*label) {
                    let value = if entry.is_some_and(|entry| entry.available) {
                        colors::TEXT_PRIMARY
                    } else {
                        colors::TEXT_MUTED
                    };
                    if color.0 != value {
                        color.0 = value;
                    }
                }
            }
        }
    }
    for (entity, count) in &counts {
        let value = state.entries(count.0).len().to_string();
        if let Ok(mut label) = text.get_mut(entity)
            && label.0 != value
        {
            label.0 = value;
        }
    }
    for (entity, section, mut node) in &mut empty {
        node.display = if state.loaded && expanded(section.0) && state.entries(section.0).is_empty() {
            Display::Flex
        } else {
            Display::None
        };
        let value = if section.0 == Section::Favorites {
            locale.text("asset.shortcuts.favorites.empty")
        } else {
            locale.text("asset.shortcuts.recent.empty")
        };
        if let Ok(mut label) = text.get_mut(entity)
            && label.0 != value
        {
            label.0 = value.into();
        }
    }
    for (entity, mut node) in &mut feedback {
        // 操作说明放标题问号；原唯一反馈源承接加载或故障，由底栏统一收集。
        let source = if state.feedback.is_empty() && !state.loaded {
            "正在载入导航记录…"
        } else {
            state.feedback.as_str()
        };
        let value = locale.editor_notice(source);
        node.display = if value.is_empty() {
            Display::None
        } else {
            Display::Flex
        };
        if let Ok(mut label) = text.get_mut(entity)
            && label.as_str() != value.as_ref()
        {
            label.0 = value.into_owned();
        }
    }
}
