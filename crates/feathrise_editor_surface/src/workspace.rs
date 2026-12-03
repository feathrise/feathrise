//! 中央地表工作台：共享标签中的文档页头、分区参数和实时平铺示意。

use bevy::prelude::*;

use super::components::{
    SurfaceButtonKind, SurfaceDocumentBadge, SurfaceDocumentHeader, SurfaceEditorForm,
    SurfaceEditorNavigation,
};
use super::types::{
    SurfaceDraft, SurfaceDraftMode, SurfacePresetAction, SurfacePresetEditorState,
    SurfacePresetStatusText, SurfaceSection, SurfaceTab,
};
use super::widgets::{action_button, row, text_font};
use feathrise_editor_core::{PresetWorkspaceDynamicRoot, PresetWorkspaceTab};
use feathrise_editor_ui::colors;

/// 共享工作区只传会话身份，不借用或修改地表的作者描述。
pub(crate) fn spawn_active_surface_editor(
    commands: &mut Commands,
    host: Entity,
    font: &Handle<Font>,
    state: &SurfacePresetEditorState,
    active: PresetWorkspaceTab,
) -> bool {
    let PresetWorkspaceTab::Surface(id) = active else {
        return false;
    };
    let Some(tab) = state.tabs.iter().find(|tab| tab.id == id) else {
        return false;
    };
    commands.entity(host).with_children(|parent| {
        parent
            .spawn((
                PresetWorkspaceDynamicRoot,
                Node {
                    width: Val::Percent(100.0),
                    min_width: Val::Px(0.0),
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(10.0),
                    flex_shrink: 0.0,
                    ..default()
                },
            ))
            .with_children(|root| {
                header(root, font, state, tab);
                root.spawn((
                    SurfaceEditorNavigation,
                    Node {
                        width: Val::Percent(100.0),
                        min_width: Val::Px(0.0),
                        flex_wrap: FlexWrap::Wrap,
                        column_gap: Val::Px(7.0),
                        row_gap: Val::Px(4.0),
                        flex_shrink: 0.0,
                        ..default()
                    },
                ))
                .with_children(|navigation| {
                    for (label, section) in [
                        ("映射与混合", SurfaceSection::Mapping),
                        ("材质参数", SurfaceSection::Material),
                        ("资料与纹理", SurfaceSection::Textures),
                    ] {
                        action_button(
                            navigation,
                            font,
                            label,
                            SurfacePresetAction::Section(section),
                            SurfaceButtonKind::Navigation,
                            tab.section == section,
                        );
                    }
                });
                // 以参数和预览各自的首选宽度决定换行，继续共用中央文档的滚动容器。
                root
                    .spawn(Node {
                        width: Val::Percent(100.0),
                        max_width: Val::Px(1040.0),
                        min_width: Val::Px(0.0),
                        flex_wrap: FlexWrap::Wrap,
                        align_items: AlignItems::FlexStart,
                        column_gap: Val::Px(16.0),
                        row_gap: Val::Px(14.0),
                        flex_shrink: 0.0,
                        ..default()
                    })
                    .with_children(|body| {
                        body.spawn((
                            SurfaceEditorForm,
                            Node {
                                flex_basis: Val::Px(360.0),
                                flex_grow: 1.0,
                                min_width: Val::Px(0.0),
                                max_width: Val::Percent(100.0),
                                flex_direction: FlexDirection::Column,
                                row_gap: Val::Px(14.0),
                                ..default()
                            },
                        ))
                        .with_children(|form| super::fields::spawn_fields(form, font, state, tab));
                        super::preview::spawn(body, font, tab);
                    });
            });
    });
    true
}

fn header(
    parent: &mut ChildSpawnerCommands,
    font: &Handle<Font>,
    state: &SurfacePresetEditorState,
    tab: &SurfaceTab,
) {
    parent
        .spawn((
            SurfaceDocumentHeader,
            Node {
                width: Val::Percent(100.0),
                min_width: Val::Px(0.0),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(7.0),
                // 与公共分组标题一样，为绝对定位的帮助按钮留出独立命中区域。
                padding: UiRect {
                    right: Val::Px(24.0),
                    bottom: Val::Px(8.0),
                    ..default()
                },
                border: UiRect::bottom(Val::Px(1.0)),
                ..default()
            },
            BorderColor::all(colors::COPPER_BORDER_WEAK),
        ))
        .with_children(|header| {
            row(header, |actions| {
                actions
                    .spawn(Node {
                        min_width: Val::Px(0.0),
                        flex_basis: Val::Px(180.0),
                        flex_grow: 1.0,
                        flex_direction: FlexDirection::Column,
                        row_gap: Val::Px(2.0),
                        ..default()
                    })
                    .with_children(|title| {
                        title.spawn((
                            Text::new(&tab.draft.descriptor.label),
                            text_font(font, 18.0),
                            TextColor(colors::TEXT_PRIMARY),
                            TextLayout::new(Justify::Left, LineBreak::AnyCharacter),
                        ));
                        title.spawn((
                            Text::new(&tab.draft.descriptor.id),
                            text_font(font, 11.0),
                            TextColor(colors::TEXT_MUTED),
                            TextLayout::new(Justify::Left, LineBreak::AnyCharacter),
                        ));
                    });
                actions.spawn((
                    SurfaceDocumentBadge,
                    Text::new(draft_badge(&tab.draft, state.busy())),
                    text_font(font, 11.0),
                    TextColor(if tab.draft.dirty() {
                        colors::TEXT_ACCENT
                    } else {
                        colors::TEXT_MUTED
                    }),
                    Node {
                        flex_shrink: 0.0,
                        ..default()
                    },
                ));
                action_button(
                    actions,
                    font,
                    "关闭标签",
                    SurfacePresetAction::Cancel,
                    SurfaceButtonKind::Ordinary,
                    false,
                );
            });
            header.spawn((
                SurfacePresetStatusText,
                feathrise_editor_ui::PanelStatusText("地表预设"),
                feathrise_editor_ui::feedback::GlobalPanelStatus,
                Text::new(&state.status),
                text_font(font, 10.5),
                TextColor(colors::TEXT_VALUE),
                TextLayout::new(Justify::Left, LineBreak::AnyCharacter),
                Node {
                    width: Val::Percent(100.0),
                    min_width: Val::Px(0.0),
                    ..default()
                },
            )); // 保存/采用失败与关闭确认留在页头，不再只能到左栏找诊断。
            feathrise_editor_ui::context_help::spawn_help_button(header, font, "地表预设保存",
                "使用顶栏「保存」或 Ctrl+S 保存当前地表预设。完整预热后整体切换 PBR 数组，期间保留上一有效材质。");
        });
}

pub(super) fn draft_badge(draft: &SurfaceDraft, busy: bool) -> &'static str {
    if busy {
        "保存 / 热采用中"
    } else if matches!(draft.mode, SurfaceDraftMode::Create) {
        "新建 · 未保存"
    } else if draft.dirty() {
        "未保存"
    } else {
        "已保存"
    }
}
