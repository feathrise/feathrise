//! 删除目标在打开弹框时冻结，两个提交动作沿用同一份保护校验。
use bevy::{prelude::*, text::FontSourceTemplate, ui::RelativeCursorPosition};
use feathrise_editor_core::FONT_PATH;
use feathrise_editor_scene_model::{
    browser::components::{SceneDeletionDialog, SceneDeletionDialogText},
    input::EditorAction, workbench::{DialogKind, ManagementPanel, ManagementScroll,
        ManagementFeedback, ManagementFooter, management_dialogs as modal},
};
use feathrise_editor_ui::{UiInteraction, colors, metrics as ui_metrics};

/// 构造阻止点透的删除确认遮罩；真正文件事务只由确认动作启动。
pub fn delete_scene_dialog() -> impl Scene {
    bsn! {
        SceneDeletionDialog
        UiInteraction::default()
        Node {
            display: Display::None, position_type: PositionType::Absolute,
            left: px(0), top: px(0), width: percent(100), height: percent(100),
            align_items: AlignItems::Center, justify_content: JustifyContent::Center,
            padding: UiRect::all(px(8)),
        }
        GlobalZIndex(440)
        BackgroundColor(colors::OVERLAY_BG)
        Children [
            ManagementPanel(DialogKind::SceneDeletion)
            ~{modal::panel_node()}
            BackgroundColor(colors::PANEL_BG_STRONG)
            BorderColor::all(colors::COPPER_BORDER_WEAK)
            Children [
                @modal::heading("删除场景")--

                    ManagementScroll(DialogKind::SceneDeletion)
                    ScrollPosition::default() RelativeCursorPosition::default() feathrise_editor_ui::EditorScrollArea
                    ~{modal::body_node()}
                    Children [
                        @modal::caption("删除目标 · 请核对身份")--

                            SceneDeletionDialogText Text("等待删除目标") @feathrise_editor_ui::localization::label_scene("等待删除目标")
                            TextLayout::linebreak(bevy::text::LineBreak::AnyCharacter)
                            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_CONTROL) }
                            TextColor(colors::TEXT_PRIMARY)
                            Node { width: percent(100), min_width: px(0), flex_shrink: 0.0 }
                        --
                        @modal::caption("删除后果与保护")--
                        @modal::caption("直接删除：永久删除场景文件，不可恢复。放入回收站：将文件移到工程的 assets/scenes/.trash/，可人工恢复。")--
                        @modal::caption("两种方式都会移除场景目录入口；文件夹已不存在时只清理记录。其他场景仍引用它时拒绝删除，必须先关闭该场景标签并等待场景卸载。")
                    ]
                --

                    ManagementScroll(DialogKind::SceneDeletion) ManagementFeedback(DialogKind::SceneDeletion)
                    ScrollPosition::default() RelativeCursorPosition::default() feathrise_editor_ui::EditorScrollArea
                    ~{modal::feedback_node()}
                    BackgroundColor(colors::PANEL_BG_SECTION)
                    Children [@modal::caption("待确认 · 尚未启动删除；确认后仍须通过引用与文件校验。")]
                --

                    ManagementFooter(DialogKind::SceneDeletion)
                    ~{modal::footer_node()}
                    Children [
                        @modal::button("取消", EditorAction::CancelDeleteScene)--
                        @modal::button("直接删除", EditorAction::ConfirmDeleteScenePermanently)--
                        @modal::button("放入回收站", EditorAction::ConfirmDeleteScene)
                    ]

            ]
        ]
    }
}
