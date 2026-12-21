//! 紧凑可折叠收藏/最近访问区；固定84行池，内容少时按真实行数收缩。

use feathrise_editor_ui::InteractionButton;
use feathrise_editor_ui::metrics as ui_metrics;
use super::{components::*, types::*};
use crate::ui::{
    scene::{FONT_PATH, tree_icon},
    theme as colors,
    tooltips::{EditorTooltipTarget, TooltipAction},
};
use bevy::{
    prelude::*,
    text::FontSourceTemplate,
    ui::{FocusPolicy, RelativeCursorPosition},
};

fn toggle(section: Section, icon: &'static str, tooltip: TooltipAction) -> impl Scene {
    bsn! {
        InteractionButton ~{ShortcutAction::Collapse(section)} ~{EditorTooltipTarget(tooltip)}
        // 两位数字留出固定空间，访问次数增长时不挪动同行按钮。
        Node { width: px(34), height: px(24), flex_shrink: 0.0, column_gap: px(2), border: px(1),
            align_items: AlignItems::Center, justify_content: JustifyContent::Center, border_radius: BorderRadius::all(px(3)) }
        BackgroundColor(colors::BUTTON_DEV_SMALL_NORMAL) BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [
            @tree_icon(icon)--
            ~{ShortcutCount(section)} Text("0") ~{FocusPolicy::Pass} Pickable::IGNORE TextLayout::no_wrap()
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_HINT) }
            TextColor(colors::TEXT_VALUE)
        ]
    }
}

pub(crate) fn toolbar_buttons() -> impl Scene {
    bsn! {
        Node { column_gap: px(2), flex_shrink: 0.0 }
        Children [
            @toggle(Section::Favorites, "icons/editor/tool_favorite.png", TooltipAction::AssetFavorites)--
            @toggle(Section::Recent, "icons/editor/tool_recent.png", TooltipAction::AssetRecent)
        ]
    }
}

fn button(label: &str, action: ShortcutAction) -> impl Scene {
    bsn! {
        InteractionButton ~{action}
        Node { padding: UiRect::horizontal(px(5)), align_items: AlignItems::Center,
            flex_shrink: 0.0, border_radius: BorderRadius::all(px(2)) }
        BackgroundColor(colors::BUTTON_DEV_SMALL_NORMAL)
        Children [
            Text(label) @feathrise_editor_ui::localization::label_scene(label) ~{FocusPolicy::Pass} Pickable::IGNORE TextLayout::no_wrap()
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_CONTROL) }
            TextColor(colors::TEXT_PRIMARY)
        ]
    }
}

fn section(section: Section, title: &str, action: ShortcutAction, label: &str) -> impl Scene {
    bsn! {
        ~{ShortcutPanel(section)}
        Node { display: Display::None, width: percent(100), min_width: px(0),
            flex_direction: FlexDirection::Column, flex_shrink: 0.0, row_gap: px(2) }
        Children [
            Node { width: percent(100), min_width: px(0), height: px(22), column_gap: px(3),
                flex_shrink: 0.0, justify_content: JustifyContent::SpaceBetween, align_items: AlignItems::Stretch }
            Children [
                Text(title) @feathrise_editor_ui::localization::label_scene(title) ~{FocusPolicy::Pass}
                    Pickable::IGNORE TextLayout::no_wrap()
                Node { align_self: AlignSelf::Center, min_width: px(0) }
                TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_HINT) }
                TextColor(colors::TEXT_MUTED)--
                @button(label, action)
            ]
        --
            ~{ShortcutEmpty(section)} Text("") ~{FocusPolicy::Pass} TextLayout::no_wrap()
            Node { display: Display::None, width: percent(100), height: px(20), flex_shrink: 0.0, overflow: Overflow::clip() }
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_HINT) } TextColor(colors::TEXT_MUTED)
        --
            ~{ShortcutList(section)} RelativeCursorPosition::default() ScrollPosition::default() feathrise_editor_ui::EditorScrollArea
            Node { display: Display::None, width: percent(100), min_width: px(0), height: px(0), flex_shrink: 0.0,
                flex_direction: FlexDirection::Column, row_gap: px(2), overflow: Overflow::scroll_y() }
        ]
    }
}

pub(crate) fn panel() -> impl Scene {
    bsn! {
        ShortcutRoot
        Node { width: percent(100), min_width: px(0), flex_direction: FlexDirection::Column, flex_shrink: 0.0, row_gap: px(2) }
        Children [
            @section(Section::Favorites, "收藏", ShortcutAction::Refresh, "检查路径")--
            @section(Section::Recent, "最近访问", ShortcutAction::ClearRecent, "清空")--

                ShortcutFeedback Text("") ~{FocusPolicy::Pass}
                ~{crate::ui::status_bar::PanelStatusText("资产导航记录")} feathrise_editor_ui::feedback::GlobalPanelStatus
                Node { display: Display::None, width: percent(100), min_width: px(0), flex_shrink: 0.0 }
                TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_HINT) } TextColor(colors::TEXT_MUTED)

        ]
    }
}
