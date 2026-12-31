//! 工程导出面板复用编辑器公共标题、正文和底栏配方；输入框始终只有一个原生EditableText。

use feathrise_editor_ui::UiInteraction;
use feathrise_editor_ui::InteractionButton;
use super::super::{components::*, resources::ExportState};
use bevy::{input_focus::tab_navigation::TabIndex, prelude::*, text::{EditableTextFilter, TextCursorStyle}, ui::{FocusPolicy, RelativeCursorPosition}};
use feathrise_editor_scene::workbench::WorkbenchHeader;
use feathrise_editor_ui::colors as c;
use feathrise_editor_ui::localization::LocalizedText;

pub(in crate::project_export) fn mount(
    mut commands: Commands,
    headers: Query<Entity, Added<WorkbenchHeader>>,
    assets: Res<AssetServer>,
    state: Res<ExportState>,
) {
    if headers.is_empty() { return; }
    let font = feathrise_editor_core::editor_font(&assets, feathrise_editor_core::FONT_PATH);
    for header in &headers {
        commands.entity(header).with_children(|header| {
            header.spawn((ExportOverlay, GlobalZIndex(4360), FocusPolicy::Block, UiInteraction::None,
                Node { display: Display::None, position_type: PositionType::Absolute, left: px(0), top: px(0),
                    width: Val::Vw(100.), height: Val::Vh(100.), align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center, ..default() }, BackgroundColor(c::DIALOG_BACKDROP),
            )).with_children(|overlay| {
                overlay.spawn((Node { width: Val::Vw(94.), max_width: px(760), height: Val::Vh(88.), max_height: Val::Vh(94.),
                    min_width: px(0), min_height: px(0), overflow: Overflow::clip(), flex_direction: FlexDirection::Column,
                    ..feathrise_editor_ui::dialog_panel_node() }, BackgroundColor(c::DIALOG_BG),
                    BorderColor::all(c::DIALOG_BORDER), FocusPolicy::Block,
                )).with_children(|panel| {
                    panel.spawn((feathrise_editor_ui::dialog_header_node(), BackgroundColor(c::DIALOG_HEADER_BG),
                        BorderColor::all(c::DIALOG_BORDER),
                    )).with_children(|header| {
                        header.spawn(label(&font, "导出工程", 13., c::TEXT_PRIMARY));
                        let style = feathrise_editor_ui::dialog_close_button_style();
                        header.spawn((InteractionButton, ExportAction::Close, Node { margin: UiRect::left(Val::Auto), ..style.node },
                            style.colors, BackgroundColor(style.colors.normal), BorderColor::all(c::DIALOG_BORDER),
                        )).with_child(label(&font, "×", style.font_size, c::TEXT_PRIMARY));
                    });
                    panel.spawn((Node { row_gap: px(9), flex_grow: 1., flex_shrink: 1., overflow: Overflow::clip(),
                        ..feathrise_editor_ui::dialog_body_node() },
                        BackgroundColor(c::DIALOG_BG),
                    )).with_children(|content| {
                        // 设置与终端各自滚动；日志的虚拟全文高度不能进入外层表单的滚动范围。
                        content.spawn((ExportBody, feathrise_editor_ui::EditorScrollArea, RelativeCursorPosition::default(), ScrollPosition::default(),
                            Node { width: percent(100), row_gap: px(9), min_width: px(0), min_height: px(0), flex_shrink: 1.,
                                overflow: Overflow::scroll_y(), flex_direction: FlexDirection::Column, ..default() },
                        )).with_children(|body| {
                            // 来源与输出位置同排，窄窗只让说明换行，保留目录输入框的完整宽度。
                            body.spawn(Node { width: percent(100), column_gap: px(12), align_items: AlignItems::Center,
                                flex_shrink: 0., ..default() }).with_children(|row| {
                                row.spawn((label(&font, "输出位置", 12., c::TEXT_PRIMARY),
                                    Node { flex_shrink: 0., ..default() }));
                                row.spawn((wrapped_label(&font, "仅导出已保存的工程文件，不含未保存的草稿。", 12., c::TEXT_MUTED),
                                    LocalizedText::new("project.export.source"),
                                    Node { flex_grow: 1., flex_basis: px(0), min_width: px(0), ..default() }));
                            });
                            body.spawn(Node { width: percent(100), column_gap: px(8), align_items: AlignItems::Center,
                                flex_shrink: 0., ..default() }).with_children(|row| {
                            row.spawn((ExportDestination, feathrise_editor_core::EditorTextInput,
                                feathrise_editor_ui::single_line_input(&state.destination, 2048),
                                EditableTextFilter::new(|character| !character.is_control()),
                                Node { flex_grow: 1., flex_basis: px(0), min_width: px(0), height: px(30),
                                    padding: UiRect::axes(px(7), px(5)), border: UiRect::all(px(1)),
                                    overflow: Overflow::clip_x(), ..default() },
                                TextFont { font: font.clone().into(), font_size: 13.0.into(), ..default() },
                                TextColor(c::TEXT_PRIMARY), TextLayout::no_wrap(),
                                TextCursorStyle { color: c::TEXT_PRIMARY, selection_color: c::SELECT_BG_HOVER,
                                    unfocused_selection_color: c::SELECT_BG, selection_radius: 0.0, selected_text_color: Some(c::TEXT_PRIMARY) },
                                BackgroundColor(c::INPUT_BG), BorderColor::all(c::COPPER_BORDER_WEAK), TabIndex(0),
                            ));
                            button(row, &font, ExportAction::Browse, "选择目录…", false);
                            });
                            body.spawn(label(&font, "资产方式", 12., c::TEXT_PRIMARY));
                            body.spawn(Node { column_gap: px(6), row_gap: px(4), flex_wrap: FlexWrap::Wrap, flex_shrink: 0., ..default() })
                                .with_children(|row| {
                                    for mode in [super::super::types::AssetMode::External, super::super::types::AssetMode::Embedded, super::super::types::AssetMode::Pak] {
                                        button(row, &font, ExportAction::Assets(mode), mode.label(), false);
                                    }
                                });
                            body.spawn((ExportAssetHelp, wrapped_label(&font, "", 12., c::TEXT_MUTED), Node { flex_shrink: 0., ..default() }));
                            body.spawn(Node { column_gap: px(20), row_gap: px(8), flex_wrap: FlexWrap::Wrap, flex_shrink: 0., ..default() })
                                .with_children(|row| {
                                    row.spawn(Node { flex_direction: FlexDirection::Column, row_gap: px(6), ..default() }).with_children(|group| {
                                        group.spawn(label(&font, "构建配置", 12., c::TEXT_PRIMARY));
                                        group.spawn(Node { column_gap: px(6), ..default() }).with_children(|row| {
                                            for profile in [feathrise_editor_core::ProjectBuildProfile::Debug, feathrise_editor_core::ProjectBuildProfile::Release] {
                                                button(row, &font, ExportAction::Profile(profile), profile.label(), false);
                                            }
                                        });
                                    });
                                    row.spawn(Node { flex_direction: FlexDirection::Column, row_gap: px(6), ..default() }).with_children(|group| {
                                        group.spawn(label(&font, "构建工具", 12., c::TEXT_PRIMARY));
                                        group.spawn(Node { column_gap: px(6), ..default() }).with_children(|row| {
                                            for backend in [crate::native_play::ProjectBuildBackend::Native, crate::native_play::ProjectBuildBackend::Dx] {
                                                button(row, &font, ExportAction::Backend(backend), backend.label(), false);
                                            }
                                        });
                                    });
                                });
                            // 复用顶栏的完整特性选择器；只改变配置目标和即时保存策略。
                            body.spawn((ExportFeatureHost, Node { min_height: px(28), flex_shrink: 0., ..default() }));
                            body.spawn((ExportSaveStatus, wrapped_label(&font, "", 11., c::TEXT_MUTED), Node { flex_shrink: 0., ..default() }));
                            body.spawn((wrapped_label(&font,
                                "每次在所选目录内新建“工程名称-版本-build-构建号”文件夹。",
                                12., c::TEXT_MUTED), LocalizedText::new("project.export.path_help"),
                                // 明确正文宽度，避免换行文本的最小宽度测量被计入滚动内容高度。
                                Node { width: percent(100), flex_shrink: 0., min_width: px(0), ..default() }));
                        });
                        // 工程日志原组件在此挂载，保留有界缓存、选区复制、跟随和软换行。
                        // 完整构建诊断保留在共享日志；终端保留基准高度，设置过长时只收缩上方设置区。
                        content.spawn((ExportLogHost, Node { width: percent(100), height: px(180), min_height: px(180),
                            flex_basis: px(180), flex_grow: 1., flex_shrink: 0., overflow: Overflow::clip(), ..default() }));
                    });
                    panel.spawn((Node { flex_direction: FlexDirection::Column, align_items: AlignItems::Stretch,
                        row_gap: px(6), flex_wrap: FlexWrap::NoWrap,
                        ..feathrise_editor_ui::dialog_footer_node() }, BackgroundColor(c::DIALOG_HEADER_BG),
                        BorderColor::all(c::DIALOG_BORDER),
                    )).with_children(|footer| {
                        // 完成回执固定在按钮上方，回看日志或滚动设置时仍能看到本次导出结果。
                        footer.spawn((ExportOutcome, wrapped_label(&font, "", 14., c::TEXT_MUTED),
                            Node { flex_shrink: 0., ..default() }));
                        footer.spawn((ExportOutcomeDirectory, wrapped_label(&font, "", 12., c::TEXT_PRIMARY),
                            Node { display: Display::None, width: percent(100), min_width: px(0), flex_shrink: 0., ..default() }));
                        footer.spawn(Node { width: percent(100), column_gap: px(8), row_gap: px(5),
                            flex_wrap: FlexWrap::Wrap, justify_content: JustifyContent::FlexEnd, flex_shrink: 0., ..default() },
                        ).with_children(|buttons| {
                            button(buttons, &font, ExportAction::OpenDirectory, "打开输出目录", false);
                            button(buttons, &font, ExportAction::Start, "开始导出", true);
                            button(buttons, &font, ExportAction::Cancel, "关闭 (Esc)", false);
                        });
                    });
                });
            });
        });
    }
}

fn label(font: &Handle<Font>, text: &str, size: f32, color: Color) -> impl Bundle {
    (feathrise_editor_ui::localization::editor_label(text), TextFont { font: font.clone().into(), font_size: size.into(), ..default() },
        TextColor(color), TextLayout::no_wrap(), Pickable::IGNORE)
}

fn wrapped_label(font: &Handle<Font>, text: &str, size: f32, color: Color) -> impl Bundle {
    (Text::new(text), TextFont { font: font.clone().into(), font_size: size.into(), ..default() },
        TextColor(color), TextLayout { linebreak: bevy::text::LineBreak::WordOrCharacter, ..default() }, Pickable::IGNORE)
}

fn button(parent: &mut ChildSpawnerCommands, font: &Handle<Font>, action: ExportAction, text: &str, primary: bool) {
    let style = feathrise_editor_ui::dialog_button_style(primary);
    parent.spawn((InteractionButton, action, style.node, style.colors, BackgroundColor(style.colors.normal),
        BorderColor::all(c::DIALOG_BORDER),
    )).with_child((ExportActionLabel(action), Text::new(text),
        TextFont { font: font.clone().into(), font_size: style.font_size.into(), ..default() },
        TextColor(c::TEXT_PRIMARY), TextLayout::no_wrap(), Pickable::IGNORE));
}
