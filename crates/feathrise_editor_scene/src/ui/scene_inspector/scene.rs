//! 右侧全高的对象属性、概览与反馈，独立于左侧场景树滚动。

use bevy::prelude::*;
use bevy::text::{FontSourceTemplate, LineBreak};

use super::components::{InspectorSection, SceneInspectorOverview, SceneInspectorProperties, SceneInspectorText};
use super::types::SceneInspectorField;
use crate::ui::scene::FONT_PATH;
use crate::ui::sidebars::{EditorSidebarHelp, SceneEditorSidebarHelpBody, sidebar_help_button};
use crate::ui::theme as colors;

fn inspector_text(marker: SceneInspectorField, size: f32, color: Color) -> impl Scene {
    let inline = matches!(marker, SceneInspectorField::Title | SceneInspectorField::Scope);
    let badge = marker == SceneInspectorField::Scope;
    let warning = marker == SceneInspectorField::Warning;
    let panel = (badge || warning).then(|| bsn! {
        ~{BackgroundColor(if badge { colors::SELECT_BG } else { colors::SLOT_BG })}
        BorderColor::all(colors::COPPER_BORDER)
    });
    let feedback = (marker == SceneInspectorField::Hint).then(|| bsn! {
        ~{crate::ui::status_bar::PanelStatusText("所选对象")}
    });
    (bsn! {
        SceneInspectorText(marker)
        Text("")
        TextFont {
            font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
            font_size: px(size.max(feathrise_editor_ui::metrics::FONT_HINT)),
        }
        TextColor(color)
        TextLayout { linebreak: {if inline { LineBreak::NoWrap } else { LineBreak::AnyCharacter }} }
        Node {
            width: {if inline { Val::Auto } else { percent(100) }},
            min_width: px(0), // 无分隔符的长来源路径也不能撑宽检查器。
            flex_shrink: 0.0,
            max_width: percent(100),
            border_radius: BorderRadius::all(px(3)),
            padding: {if badge { UiRect::axes(px(6), px(2)) } else if warning { UiRect::all(px(6)) } else { UiRect::default() }},
            border: {if warning { UiRect::left(px(2)) } else { UiRect::default() }},
        }
    }, feedback, panel)
}

pub(in crate::ui) fn scene_inspector_overview() -> impl Scene {
    bsn! {
        SceneInspectorOverview ~{InspectorSection::Overview}
        Node {
            width: percent(100),
            min_width: px(0),
            flex_direction: FlexDirection::Column,
            flex_shrink: 0.0,
            row_gap: px(4),
        }
        Children [
            Node { width: percent(100), min_width: px(0), flex_shrink: 0.0, flex_wrap: FlexWrap::Wrap,
                align_items: AlignItems::Center, justify_content: JustifyContent::SpaceBetween, column_gap: px(4) }
                Children [
                    @inspector_text(SceneInspectorField::Title, 14., colors::TEXT_PRIMARY)--
                    @inspector_text(SceneInspectorField::Scope, 12., colors::TEXT_PRIMARY)
                ]--
            @inspector_text(SceneInspectorField::Name, 11.5, colors::TEXT_PRIMARY)--
            @inspector_text(SceneInspectorField::Warning, 12., colors::TEXT_ACCENT)--
            @inspector_text(SceneInspectorField::Selection, 12., colors::TEXT_PRIMARY)--
            @inspector_text(SceneInspectorField::SelectionHelp, 11., colors::TEXT_MUTED)--
            @inspector_text(SceneInspectorField::TransformHint, 12., colors::TEXT_MUTED)--
            super::components::SelectedToolPropertiesHost
                Node { display: Display::None, width: percent(100), min_width: px(0), flex_direction: FlexDirection::Column, flex_shrink: 0.0, row_gap: px(4) }
                Children [@crate::authoring::boundary::objects::properties()]
        ]
    }
}

pub(in crate::ui) fn scene_inspector_feedback() -> impl Scene {
    bsn! {
        ~{InspectorSection::SceneOnly}
        Node {
            width: percent(100),
            min_width: px(0),
            flex_direction: FlexDirection::Column,
            flex_shrink: 0.0,
            row_gap: px(4),
            padding: UiRect::bottom(px(5)),
        }
        Children [
            // 这里只保留本对象诊断；全局操作结果统一由底部状态栏显示，避免重复占用属性高度。
            @inspector_text(SceneInspectorField::Hint, 9.5, colors::TEXT_HINT)--
            super::components::SceneInspectorMetadata
                Node { width: percent(100), min_width: px(0), flex_shrink: 0.0, flex_direction: FlexDirection::Column }
                Children [
                    @inspector_text(SceneInspectorField::Source, 11., colors::TEXT_MUTED)--
                    @sidebar_help_button(EditorSidebarHelp::Inspector)--
                    SceneEditorSidebarHelpBody(EditorSidebarHelp::Inspector)
                        Node { display: Display::None, width: percent(100), min_width: px(0), flex_shrink: 0.0 }
                        Children [@inspector_text(SceneInspectorField::Details, 9.5, colors::TEXT_HINT)]
                ]
        ]
    }
}

/// 文件和场景使用同一组源节点控件；仅在当前场景显示摆放、落点和水体操作。
pub(in crate::ui) fn scene_inspector_properties(material_slots: impl Scene) -> impl Scene {
    bsn! {
        SceneInspectorProperties
        Node {
            display: Display::None,
            width: percent(100),
            min_width: px(0),
            flex_direction: FlexDirection::Column,
            flex_shrink: 0.0,
            row_gap: px(4),
        }
        Children [
            ~{InspectorSection::SceneOnly} ~{crate::ui::placement_transform::property_column()}
                Children [@crate::ui::scene_motion::entry()]--
            ~{InspectorSection::PlacementControls}
            Node { display: Display::None, width: percent(100), min_width: px(0), flex_shrink: 0.0,
                flex_direction: FlexDirection::Column, row_gap: px(4) }
            Children [
                @crate::ui::scene_source_glb::panel(material_slots)--
                ~{InspectorSection::SceneOnly} ~{crate::ui::placement_transform::property_column()}
                Children [
                    @crate::ui::placement_transform::placement_transform_panel()--
                    @crate::ui::placement_water::placement_water_properties_panel()
                ]
            ]
        ]
    }
}
