//! 交互目录和当前工具正文共用一个侧栏，只有正文随作者操作滚动。

use feathrise_editor_ui::metrics as ui_metrics;
use super::{components::*, types::*};
use crate::authoring::boundary::objects::creation_controls;
use crate::components::SceneEditorRightPanelScroll;
use crate::ui::portal_scene::portal_authoring_panel;
use crate::ui::scene::FONT_PATH;
use crate::ui::theme as colors;
use bevy::prelude::*;
use bevy::text::FontSourceTemplate;
use bevy::ui::RelativeCursorPosition;

fn heading(label: &str) -> impl Scene {
    bsn! {
        Text(label) @feathrise_editor_ui::localization::label_scene(label)
        TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_CONTROL) }
        TextColor(colors::TEXT_ACCENT)
        TextLayout { linebreak: LineBreak::AnyCharacter }
        Node { width: percent(100), min_width: px(0), flex_shrink: 0.0 }
    }
}

fn feedback(kind: GameplaySidebarFeedbackKind) -> impl Scene {
    let node = bsn! {
        GameplaySidebarFeedbackText(kind) Text("")
        TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_HINT) }
        TextColor(colors::TEXT_MUTED)
        TextLayout { linebreak: LineBreak::AnyCharacter }
        Node { width: percent(100), min_width: px(0), flex_shrink: 0.0 }
    };
    let source = match kind {
        GameplaySidebarFeedbackKind::Availability => Some("交互工具"),
        GameplaySidebarFeedbackKind::Message => Some("交互最近操作"),
        _ => None,
    };
    (node, source.map(|source| bsn! { ~{crate::ui::status_bar::PanelStatusText(source)} }))
}

fn boundary_panel() -> impl Scene {
    bsn! {
        GameplaySidebarPanel(GameplaySidebarPage::Boundary)
        Node { display: Display::None, width: percent(100), min_width: px(0), flex_direction: FlexDirection::Column, row_gap: px(4), flex_shrink: 0.0 }
        Children [
            @heading("空气墙")--
            @creation_controls()
        ]
    }
}

pub(crate) fn gameplay_tools_panel() -> impl Scene {
    bsn! {
        GameplaySidebarRoot
        Node { width: percent(100), min_width: px(0), min_height: px(0), flex_grow: 1.0, flex_direction: FlexDirection::Column, row_gap: px(5) }
        Children [

                @super::directory::directory()--

                ~{Name::new("交互当前工具内容")} GameplaySidebarScroll SceneEditorRightPanelScroll RelativeCursorPosition::default() ScrollPosition::default() feathrise_editor_ui::EditorScrollArea
                Node { min_width: px(0), min_height: px(0), flex_grow: 1.0, flex_basis: px(0), flex_direction: FlexDirection::Column, row_gap: px(4), overflow: Overflow::scroll_y() }
                Children [
                        GameplaySidebarPanel(GameplaySidebarPage::Portal)
                        Node { display: Display::None, width: percent(100), min_width: px(0), flex_direction: FlexDirection::Column, flex_shrink: 0.0 }
                        Children [
                            @crate::ui::context_help::help_button("传送点工具", "当前源点用于查看、改名或删除；目标落点只用于新建传送点，不修改已有连接或自动生成回程。")--
                            @portal_authoring_panel()
                        ] // 双完整列表及名称输入原位保留，不新增第二套作者状态。
                    --
                    @boundary_panel()--
                    @super::motion_triggers::panel()--
                    ~{Name::new("交互工具表单")} InteractionRulesHost ~{Visibility::Hidden}
                    Node { display: Display::None, width: percent(100), min_width: px(0), flex_direction: FlexDirection::Column, flex_shrink: 0.0 }--
                    ViewportFeedback Node { width: percent(100), min_width: px(0), flex_shrink: 0.0, flex_direction: FlexDirection::Column, row_gap: px(2) }
                    Children [@feedback(GameplaySidebarFeedbackKind::Mode)-- @feedback(GameplaySidebarFeedbackKind::Availability)-- @feedback(GameplaySidebarFeedbackKind::Message)]
                ]

        ]
    }
}
