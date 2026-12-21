//! 预设正文和标签条各有滚动区域。表单重建只替换动态内容，保留滚动宿主。
use crate::PresetWorkspaceTabBar;
use bevy::{prelude::*, ui::RelativeCursorPosition};
use feathrise_editor_core::{SceneEditorPresetTabScroll, SceneEditorPresetWorkspaceScroll};
use feathrise_editor_domain_api::mounts::{PresetWorkspaceEditorHost, PresetWorkspaceTabHost};
use feathrise_editor_scene_model::workbench::WorkbenchDocumentTabs;
use feathrise_editor_thumbnails_model::PresetWorkspaceEditorPage;
use feathrise_editor_ui::colors;

/// 场景与预设文档共用同一横向滚动标签条，空世界不生成伪场景标签。
pub fn tab_bar() -> impl Scene {
    bsn! {
        PresetWorkspaceTabBar
        WorkbenchDocumentTabs
        Node {
            width: percent(100),
            min_height: px(28), // 保留标签完整高度，横条出现时由同一行让出原生槽。
            flex_shrink: 0.0,
            align_items: AlignItems::Center,
            column_gap: px(3),
            padding: UiRect::horizontal(px(4)),
            overflow: Overflow::clip_x(),
        }
        BackgroundColor(colors::PANEL_BG_STRONG)
        BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [

                SceneEditorPresetTabScroll
                feathrise_editor_ui::EditorScrollArea
                PresetWorkspaceTabHost
                RelativeCursorPosition::default()
                ScrollPosition::default()
                Node {
                    min_height: px(28),
                    flex_grow: 1.0,
                    min_width: px(0),
                    align_items: AlignItems::Center,
                    column_gap: px(3),
                    overflow: Overflow::scroll_x(),
                }

        ]
    }
}

/// 返回中央详细编辑页；活动草稿内容由 presentation 系统动态生成。
pub fn editor_page() -> impl Scene {
    bsn! {
        PresetWorkspaceEditorPage
        SceneEditorPresetWorkspaceScroll
        feathrise_editor_ui::EditorScrollArea
        RelativeCursorPosition::default()
        ScrollPosition::default()
        Node {
            display: Display::None,
            width: percent(100),
            flex_grow: 1.0,
            min_height: px(0),
            flex_direction: FlexDirection::Column,
            overflow: Overflow::scroll_y(),
            padding: UiRect::all(px(5)),
        }
        BackgroundColor(colors::MODEL_PREVIEW_BG)
        Children [

            PresetWorkspaceEditorHost
            Node {
                width: percent(100),
                flex_direction: FlexDirection::Column,
                row_gap: px(5),
                flex_shrink: 0.0,
            }
        ] // 正文统一接管滚动，草簇预览按当前档借用右侧的公共资产画布。
    }
}
