//! 人形绑骨的角色与参考、关节点校正、生成结果和模型画布标记。

use bevy::{prelude::*, text::FontSourceTemplate, ui::{FocusPolicy, RelativeCursorPosition, Val2}};
use feathrise_editor_ui::{
    ButtonColors, EditorChecked, InteractionButton, check_indicator, line_icon,
    animation_timeline::icons::{Icon, icon},
    localization::{EditorLocale, LocalizedText},
    metrics as ui_metrics,
};

use super::types::*;
use crate::ui::{scene::FONT_PATH, theme as colors};
use crate::ui::sidebars::{EditorRightSidebarTab, EditorSidebarTab, SceneEditorSidebarPage};

fn button(action: RigAction) -> impl Scene {
    let border = if action == RigAction::ResetMarks { colors::COPPER_BORDER } else { colors::COPPER_BORDER_WEAK };
    let colors = if matches!(action, RigAction::Bind | RigAction::ChooseProjectMotion) {
        ButtonColors::new(colors::SELECT_BG, colors::SELECT_BG_HOVER, colors::SELECT_BG_PRESSED)
    } else {
        ButtonColors::new(colors::BUTTON_DEV_SMALL_NORMAL, colors::BUTTON_DEV_SMALL_HOVERED, colors::BUTTON_DEV_SMALL_PRESSED)
    };
    bsn! {
        InteractionButton
        ~{action}
        ~{colors}
        Node {
            display: Display::None,
            min_height: px(24), min_width: px(0),
            flex_shrink: 0.0,
            align_items: AlignItems::Center, justify_content: JustifyContent::Center,
            padding: UiRect::horizontal(px(6)), column_gap: px(4), overflow: Overflow::clip_x(),
            border: UiRect::all(px(1)), border_radius: BorderRadius::all(px(3)),
        }
        ~{BackgroundColor(colors.normal)}
        BorderColor::all(border)
    }
}

fn text(color: Color, size: f32, single_line: bool) -> impl Scene {
    let layout = if single_line {
        TextLayout::no_wrap()
    } else {
        TextLayout { linebreak: bevy::text::LineBreak::AnyCharacter, ..default() }
    };
    bsn! {
        ~{FocusPolicy::Pass} Pickable::IGNORE ~{layout}
        TextColor(color)
        TextFont {
            font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
            font_size: px(size),
        }
        Node { min_width: px(0), overflow: Overflow::clip_x() }
    }
}

fn caption(key: &'static str, color: Color, size: f32) -> impl Scene {
    let initial = EditorLocale::Chinese.text(key);
    // 行内标题和按钮用文字本身的宽度参与换行，避免布局把中文标签压成一列。
    bsn! { @text(color, size, true) Text(initial) ~{LocalizedText::new(key)} }
}

fn label(role: RigText, color: Color, single_line: bool) -> impl Scene {
    bsn! { @text(color, ui_metrics::FONT_CONTROL, single_line) Text("") ~{role} }
}

fn fixed_button(action: RigAction, key: &'static str) -> impl Scene {
    bsn! {
        @button(action)
        Children [@caption(key, colors::TEXT_PRIMARY, ui_metrics::FONT_CONTROL)]
    }
}

fn row() -> impl Scene {
    bsn! {
        Node { min_width: px(0), flex_wrap: FlexWrap::Wrap, align_items: AlignItems::Center,
            column_gap: px(6), row_gap: px(3), justify_content: JustifyContent::SpaceBetween }
    }
}

fn section() -> impl Scene {
    bsn! {
        Node { min_width: px(0), flex_direction: FlexDirection::Column, row_gap: px(5),
            padding: UiRect::vertical(px(6)), border: UiRect::top(px(1)), flex_shrink: 0.0 }
        BorderColor::all(colors::COPPER_BORDER_WEAK)
    }
}

fn heading(key: &'static str) -> impl Scene {
    caption(key, colors::TEXT_PRIMARY, ui_metrics::FONT_BODY)
}

fn hint(key: &'static str) -> impl Scene {
    let initial = EditorLocale::Chinese.text(key);
    bsn! { @text(colors::TEXT_MUTED, ui_metrics::FONT_HINT, false) Text(initial) ~{LocalizedText::new(key)} }
}

fn model_icon() -> impl Scene {
    line_icon(&[
        &[(12., 2.), (21., 7.), (21., 17.), (12., 22.), (3., 17.), (3., 7.), (12., 2.)],
        &[(3., 7.), (12., 12.), (21., 7.)], &[(12., 12.), (12., 22.)],
    ], 16., colors::TEXT_PRIMARY)
}

/// 同名文件可来自不同文件夹。保留相对路径，长名称在本行内换行，不截掉文件名。
fn file_row(key: &'static str, role: RigText, symbol: impl Scene) -> impl Scene {
    bsn! {
        Node { min_width: px(0), align_items: AlignItems::Center, column_gap: px(5) }
        Children [
            @symbol--
            Node { width: px(58), flex_shrink: 0.0 }
            Children [@caption(key, colors::TEXT_MUTED, ui_metrics::FONT_HINT)]--
            Node { min_width: px(0), flex_grow: 1.0, flex_basis: px(0), flex_direction: FlexDirection::Column }
            Children [@label(role, colors::TEXT_PRIMARY, false)]
        ]
    }
}

fn correction_tools() -> impl Scene {
    bsn! {
        RigMarkerTools @section()
        Children [
            @row() Children [
                @heading("rig.group.markers")--
                @caption("rig.marker.side", colors::TEXT_MUTED, ui_metrics::FONT_HINT)
            ]--
            @row() Children [
                @label(RigText::SelectedMarker, colors::TEXT_ACCENT, true)--
                @button(RigAction::ToggleMirror) ~{EditorChecked(false)}
                Children [@check_indicator()--@caption("rig.mirror", colors::TEXT_PRIMARY, ui_metrics::FONT_CONTROL)]
            ]--
            @label(RigText::Coordinates, colors::TEXT_VALUE, false)--
            @label(RigText::MirrorHint, colors::TEXT_MUTED, false)--
            @row() Children [
                @button(RigAction::ResetMarks)
                Children [
                    @line_icon(&[&[(4., 4.), (4., 10.), (10., 10.)],
                        &[(4., 10.), (8., 5.), (15., 5.), (20., 10.), (20., 15.), (15., 20.), (9., 20.), (5., 16.)]],
                        15., colors::TEXT_ACCENT)--
                    @caption("rig.reset_marks", colors::TEXT_ACCENT, ui_metrics::FONT_CONTROL)
                ]
            ]
        ]
    }
}

pub(in crate::ui::asset_preview) fn launch() -> impl Scene {
    bsn! {
        @button(RigAction::Launch)
        Children [@label(RigText::Launch, colors::TEXT_PRIMARY, true)]
    }
}

#[derive(Component, Clone, Copy, Default)]
pub(super) struct RigToolHost;

pub(in crate::ui::asset_preview) fn manual_entry() -> impl Scene {
    fixed_button(RigAction::Manual(ManualAction::Open), "rig.manual.open")
}

fn manual_panel() -> impl Scene {
    use ManualAction::*;
    let command = |action, key| fixed_button(RigAction::Manual(action), key);
    bsn! {
        ManualPanel @section()
        Children [
            @row() Children [@heading("rig.manual.open")-- @command(Close, "rig.close")]--
            @label(RigText::Manual, colors::TEXT_VALUE, false)--
            @row() Children [@command(Previous, "rig.manual.prev")-- @command(Next, "rig.manual.next")]--
            @row() Children [@command(Root, "rig.manual.root")-- @command(Extrude, "rig.manual.extrude")]--
            @hint("rig.manual.transform")--
            ManualFields Node { min_width: px(0), row_gap: px(2), flex_direction: FlexDirection::Column }--
            @row() Children [@command(Apply, "rig.manual.apply")-- @command(Parent, "rig.manual.parent")]--
            @row() Children [@command(Mirror, "rig.manual.mirror")-- @command(Delete, "rig.manual.delete")]--
            @command(Bind, "rig.manual.bind")--
            @hint("rig.manual.hint")
        ]
    }
}

#[derive(Component, Clone, Copy, Default)]
pub(super) struct RigMotionHost;

#[derive(Component, Clone, Copy, Default)]
pub(super) struct RigOnly; // 同一面板挂到已绑骨模型属性页后只显示回执和动作入口。

pub(in crate::ui::asset_preview) fn motion_properties_host() -> impl Scene {
    bsn! {
        RigMotionHost
        Node { display: Display::None, max_width: percent(100), min_width: px(0), flex_shrink: 0.0,
            flex_direction: FlexDirection::Column }
    }
}

pub(crate) fn sidebar_page() -> impl Scene {
    bsn! {
        RigToolHost
        SceneEditorSidebarPage(EditorSidebarTab::Right(EditorRightSidebarTab::Rigging))
        crate::components::SceneEditorRightPanelScroll
        RelativeCursorPosition::default() ScrollPosition::default() feathrise_editor_ui::EditorScrollArea
        Node {
            display: Display::None, width: percent(100), min_width: px(0), min_height: px(0),
            flex_grow: 1.0, flex_basis: px(0), flex_direction: FlexDirection::Column,
            overflow: Overflow::scroll_y(),
        }
        Children [@panel()-- @manual_panel()]
    }
}

fn panel() -> impl Scene {
    bsn! {
        RigPanel
        Node {
            display: Display::None,
            width: percent(100), min_width: px(0), flex_shrink: 0.0,
            flex_direction: FlexDirection::Column, row_gap: px(4),
            padding: UiRect::all(px(6)),
            border: UiRect::all(px(1)), border_radius: BorderRadius::all(px(3)),
        }
        BackgroundColor(colors::PANEL_BG_STRONG)
        BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [
            RigOnly @row()
            Children [
                @heading("rig.title")--
                @button(RigAction::Close)
                Children [
                    @icon(Icon::Close, colors::TEXT_PRIMARY)--
                    @label(RigText::Close, colors::TEXT_PRIMARY, true)
                ]
            ]--
            RigOnly @section() Children [
                @heading("rig.group.files")--
                @file_row("rig.file.model", RigText::Model, model_icon())--
                @file_row("rig.file.reference", RigText::Reference, icon(Icon::Bone, colors::TEXT_PRIMARY))--
                @fixed_button(RigAction::UseHumanoid, "rig.file.use_humanoid")
            ]--
            @fixed_button(RigAction::Manual(ManualAction::FromMarkers), "rig.manual.open")--
            @label(RigText::Notice, colors::TEXT_VALUE, false)--
            @label(RigText::Warning, colors::TEXT_ACCENT, false)--
            @fixed_button(RigAction::ChooseProjectMotion, "rig.motion.choose_project")--
            @correction_tools()--
            RigOnly @section() Children [
                @heading("rig.group.backend")--
                @row() Children [
                    @label(RigText::Backend, colors::TEXT_VALUE, true)--
                    @button(RigAction::SwitchBackend)
                    Children [@label(RigText::SwitchBackend, colors::TEXT_PRIMARY, true)]
                ]--
                @hint("rig.backend.hint")--
                @fixed_button(RigAction::Retry, "rig.retry")
            ]--
            RigMarkerTools @section() Children [
                @heading("rig.group.output")--
                @hint("rig.output.hint")--
                @button(RigAction::Bind) Children [
                    @model_icon()--@caption("rig.bind", colors::TEXT_PRIMARY, ui_metrics::FONT_CONTROL)
                ]
            ]
        ]
    }
}

fn dot(index: usize) -> impl Scene {
    bsn! {
        ~{RigLandmarkDot(index)}
        Pickable::IGNORE
        ~{FocusPolicy::Pass}
        Node {
            display: Display::None, position_type: PositionType::Absolute,
            width: px(12), height: px(12), border: UiRect::all(px(1)),
            border_radius: BorderRadius::all(px(6)),
        }
        UiTransform { translation: Val2::px(-6.0, -6.0) }
        BackgroundColor(colors::TEXT_ACCENT)
        BorderColor::all(colors::PANEL_BG_STRONG)
    }
}

/// 标记为同一画布内的投影覆盖，子标记不抢拾取，保持右键环绕与中键平移。
pub(crate) fn dots() -> impl Scene {
    bsn! {
        Pickable::IGNORE
        ~{FocusPolicy::Pass}
        Node { position_type: PositionType::Absolute, left: px(0), top: px(0), width: percent(100), height: percent(100) }
        Children [
            @dot(0)-- @dot(1)-- @dot(2)-- @dot(3)-- @dot(4)-- @dot(5)--
            @dot(6)-- @dot(7)-- @dot(8)-- @dot(9)-- @dot(10)-- @dot(11)--
            @dot(12)-- @dot(13)-- @dot(14)-- @dot(15)-- @dot(16)--
            RigLandmarkCaption Pickable::IGNORE ~{FocusPolicy::Pass}
            Node {
                display: Display::None, position_type: PositionType::Absolute,
                padding: UiRect::axes(px(6), px(3)), border: px(1), border_radius: BorderRadius::all(px(3)),
            }
            BackgroundColor(colors::PANEL_BG_STRONG) BorderColor::all(colors::TEXT_MUTED)
            Text("") TextLayout::no_wrap() TextColor(colors::TEXT_PRIMARY)
            TextFont {
                font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
                font_size: px(ui_metrics::FONT_CONTROL),
            }
        ]
    }
}
