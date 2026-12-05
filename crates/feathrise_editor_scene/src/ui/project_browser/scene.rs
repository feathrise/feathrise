//! 单一工程目录的文件正文；进入资产子目录时由内部来源路由复用原资产行池及预览。

use feathrise_editor_ui::InteractionButton;
use super::{components::*, types::*};
use crate::{
    components::{SceneEditorActionButton, SceneEditorAssetFolderText, SceneEditorCustomActionStyle, SceneEditorLeftPanelScroll},
    types::EditorAction,
    ui::{
        scene::{FONT_PATH, tree_icon},
        theme as colors,
        tooltips::{EditorTooltipTarget, TooltipAction},
    },
};
use bevy::{prelude::*, text::FontSourceTemplate, ui::{FocusPolicy, RelativeCursorPosition}};
use feathrise_editor_ui::metrics as ui_metrics;

fn directory_action(action: ProjectFileAction) -> impl Scene {
    let editor_action = match action {
        ProjectFileAction::Up => EditorAction::AssetFolderUp,
        ProjectFileAction::Refresh => EditorAction::RefreshAssets,
    };
    bsn! {
        // 两个目录来源共用按钮，当前来源的输入系统才消费这次点击。
        ~{DirectoryActionButton(action)} ~{ProjectFileActionButton(action)}
        ~{SceneEditorActionButton(editor_action)} SceneEditorCustomActionStyle
        ~{EditorTooltipTarget(TooltipAction::Editor(editor_action))}
    }
}

pub(in crate::ui) fn toolbar_button(icon: &'static str, width: f32) -> impl Scene {
    bsn! {
        InteractionButton
        Node { width: px(width), height: px(24), flex_shrink: 0.0,
            align_items: AlignItems::Center, justify_content: JustifyContent::Center,
            border: px(1), border_radius: BorderRadius::all(px(3)) }
        BackgroundColor(colors::BUTTON_DEV_SMALL_NORMAL) BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [@tree_icon(icon)]
    }
}

pub(in crate::ui) fn refresh_button(width: f32) -> impl Scene {
    bsn! { @toolbar_button(crate::ui::asset_icons::REFRESH, width) @directory_action(ProjectFileAction::Refresh) }
}

fn folder_text(path: &'static str) -> impl Scene {
    bsn! {
        Text(path) ~{FocusPolicy::Pass}
        TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_CONTROL) }
        TextColor(colors::TEXT_VALUE) TextLayout::linebreak(bevy::text::LineBreak::AnyCharacter)
    }
}

pub(in crate::ui) fn directory_toolbar() -> impl Scene {
    bsn! {
        Node { width: percent(100), min_width: px(0), flex_shrink: 0.0, column_gap: px(4),
            align_items: AlignItems::Center }
        Children [
            @parent_directory_button()--
            Node { flex_grow: 1.0, flex_basis: px(0), min_width: px(0), flex_direction: FlexDirection::Column }
            Children [
                ProjectFileFolderText DirectoryPath(ProjectBrowserView::ProjectFiles) @folder_text("工程/")--
                SceneEditorAssetFolderText DirectoryPath(ProjectBrowserView::Assets) @folder_text("assets/")
                    Node { display: Display::None }
            ]--
            @super::popup::activation_button()
        ]
    }
}

fn parent_directory_button() -> impl Scene {
    let glyph = crate::ui::asset_icons::PARENT_DIRECTORY_GLYPH;
    bsn! {
        InteractionButton @directory_action(ProjectFileAction::Up)
        Node { width: px(24), height: px(24), flex_shrink: 0.0, align_items: AlignItems::Center,
            justify_content: JustifyContent::Center, border: px(1), border_radius: BorderRadius::all(px(3)) }
        BackgroundColor(colors::BUTTON_DEV_SMALL_NORMAL) BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [
            Text(glyph) ~{FocusPolicy::Pass} Pickable::IGNORE TextLayout::no_wrap()
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_CONTROL) }
            TextColor(colors::TEXT_PRIMARY)
        ]
    }
}

pub(crate) fn files_panel() -> impl Scene {
    bsn! {
        ProjectBrowserContent(ProjectBrowserView::ProjectFiles)
        SceneEditorLeftPanelScroll RelativeCursorPosition::default() ScrollPosition::default() feathrise_editor_ui::EditorScrollArea
        Node { display: Display::Flex, width: percent(100), min_width: px(0), min_height: px(0),
            flex_grow: 1.0, flex_direction: FlexDirection::Column, row_gap: px(4),
            padding: UiRect::top(px(3)), overflow: Overflow::scroll_y() }
        Children [
            ProjectFileSummaryText Text("") ~{FocusPolicy::Pass}
                TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_HINT) }
                TextColor(colors::TEXT_MUTED) Node { width: percent(100), min_width: px(0), flex_shrink: 0.0 }--
            ProjectFileStatusText Text("尚未打开工程") ~{FocusPolicy::Pass}
                ~{crate::ui::status_bar::PanelStatusText("工程目录")} feathrise_editor_ui::feedback::GlobalPanelStatus
                TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_HINT) }
                TextColor(colors::TEXT_MUTED) TextLayout::linebreak(bevy::text::LineBreak::AnyCharacter)
                Node { width: percent(100), min_width: px(0), flex_shrink: 0.0 }--
            ProjectFileList::default() Node { width: percent(100), min_width: px(0), height: px(0), flex_shrink: 0.0,
                position_type: PositionType::Relative, overflow: Overflow::clip() }--
            ProjectFileSelectionText Text("Enter 打开选中的条目") ~{FocusPolicy::Pass}
                TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_HINT) }
                TextColor(colors::TEXT_VALUE) TextLayout::linebreak(bevy::text::LineBreak::AnyCharacter)
                Node { width: percent(100), min_width: px(0), flex_shrink: 0.0 }
        ]
    }
}
