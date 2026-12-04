//! 场景外观、全局环境方案和持久模拟参数的布局。

use feathrise_editor_ui::InteractionButton;
use feathrise_editor_ui::metrics as ui_metrics;
use bevy::prelude::*;
use bevy::text::FontSourceTemplate;
use bevy::ui::RelativeCursorPosition;
use feathrise_scene_content::SceneSkyMode;

use super::components::{EnvironmentMapControls, EnvironmentSidebarText};
use super::library::{self, EnvironmentPage, LibraryButton, LibraryPanel, ProfileText};
use super::types::EnvironmentTextField;
use crate::authoring::{
    CelestialColorSwatch, CelestialNumericInputSlot, CelestialNumericKey, CelestialNumericScope,
    CelestialOverrideProperty, CelestialOverrideToggle, CelestialOverrideToggleLabel,
    CelestialSectionBody, CelestialSectionToggle, CelestialSectionToggleLabel, CelestialValueField,
    EnvironmentNumericInputSlot, EnvironmentNumericKind, GlobalEnvironmentNumericInputSlot,
};
use crate::components::{SceneEditorEnvironmentText, SceneEditorRightPanelScroll};
use crate::types::EditorAction;
use crate::ui::placement_transform::property_button;
use crate::ui::scene::{FONT_PATH, flex_editor_button, inspector_section_title};
use crate::ui::sidebars::{EditorRightSidebarTab, EditorSidebarTab, SceneEditorSidebarPage};
use crate::ui::theme as colors;
use crate::world_environment_controls::WorldEnvironmentControlsSlot;

/// 两种天空模式与资源动作复用原作者动作；短文案在窄栏仍保持同排居中。
fn two_button_row(
    first_label: &str,           // 左列按钮文字。
    first_action: EditorAction,  // 左列结构化动作。
    second_label: &str,          // 右列按钮文字。
    second_action: EditorAction, // 右列结构化动作。
) -> impl Scene {
    bsn! {
        Node {
            width: percent(100), min_width: px(0),
            column_gap: px(3),
            flex_shrink: 0.0,
        }
        Children [
            @flex_editor_button(first_label, first_action)--
            @flex_editor_button(second_label, second_action)
        ]
    }
}

/// 来源、范围说明与失败文本自然换行；不固定文本高度或叠加第二层滚动。
fn field_text(field: EnvironmentTextField) -> impl Scene {
    let node = bsn! {
        EnvironmentSidebarText(field)
        Text("")
        TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_HINT) }
        TextColor(colors::TEXT_HINT)
        TextLayout { linebreak: bevy::text::LineBreak::AnyCharacter }
        Node { width: percent(100), min_width: px(0), flex_shrink: 0.0 }
    };
    let source = match field {
        EnvironmentTextField::SceneFeedback => Some("场景环境"),
        EnvironmentTextField::GlobalFeedback => Some("全局环境"),
        EnvironmentTextField::SceneHint => Some("环境作用范围"),
        _ => None,
    };
    // 实时计算值仍属属性；加载/保存/约束诊断保留原Text，由底栏集中采集和隐藏。
    (node, source.map(|source| bsn! { ~{crate::ui::status_bar::PanelStatusText(source)} }))
}

/// 一个环境专业数值框的整行挂载槽。
fn environment_numeric_slot(kind: EnvironmentNumericKind, global: bool) -> impl Scene {
    (
        global.then(|| bsn! { GlobalEnvironmentNumericInputSlot(kind) }),
        (!global).then(|| bsn! { EnvironmentNumericInputSlot(kind) }),
        bsn! { Node { width: percent(100), min_width: px(0), height: px(24), flex_shrink: 0.0 } },
    )
}

fn environment_sky_fields(global: bool) -> impl Scene {
    bsn! { ~{library::column(Display::Flex)} Children [
        @environment_numeric_slot(EnvironmentNumericKind::SkyboxBrightness, global)--
        @environment_numeric_slot(EnvironmentNumericKind::EnvironmentDiffuseIntensity, global)--
        @environment_numeric_slot(EnvironmentNumericKind::EnvironmentSpecularIntensity, global)--
        @environment_numeric_slot(EnvironmentNumericKind::SkyboxYaw, global)
    ] }
}

/// 全局或场景天体光照标量的公共数值挂载槽。
fn celestial_numeric_slot(scope: CelestialNumericScope, field: CelestialValueField) -> impl Scene {
    bsn! {
        CelestialNumericInputSlot(CelestialNumericKey::new(scope, field))
        Node {
            width: percent(100),
            min_width: px(0),
            height: px(24),
            flex_shrink: 0.0,
        }
    }
}

/// RGB共用一条属性行；三个原数值根仍独立持有颜色通道、拖动捕获及提交身份。
fn celestial_color_slots(scope: CelestialNumericScope, day: bool) -> impl Scene {
    let fields = if day { [CelestialValueField::DayRed, CelestialValueField::DayGreen, CelestialValueField::DayBlue] }
        else { [CelestialValueField::NightRed, CelestialValueField::NightGreen, CelestialValueField::NightBlue] };
    let slots = fields.into_iter().map(|field| bsn! {
        CelestialNumericInputSlot(CelestialNumericKey::new(scope, field))
        Node { min_width: px(0), flex_grow: 1.0, flex_basis: px(0), height: px(24), flex_shrink: 0.0 }
    }).collect::<Vec<_>>();
    bsn! { Node { width: percent(100), min_width: px(0), column_gap: px(ui_metrics::GAP), flex_shrink: 0.0 }
        Children [{slots}] }
}

/// 两个天体光照折叠区共用的铜边标题按钮。
fn celestial_section_header(scope: CelestialNumericScope) -> impl Scene {
    let title = match scope {
        CelestialNumericScope::Global => "▼ 太阳与月光 · 全局方案",
        CelestialNumericScope::Scene => "▼ 太阳与月光 · 当前场景",
    };
    bsn! {
        InteractionButton
        CelestialSectionToggle(scope)
        Node {
            width: percent(100),
            min_width: px(0),
            height: px(26),
            flex_shrink: 0.0,
            align_items: AlignItems::Center,
            padding: UiRect::horizontal(px(6)),
            border: UiRect::top(px(1)),
            border_radius: BorderRadius::all(px(2)),
        }
        BackgroundColor(colors::PANEL_BG)
        BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [
            CelestialSectionToggleLabel(scope)
            Text(title) @feathrise_editor_ui::localization::label_scene(title)
            TextFont {
                font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
                font_size: px(ui_metrics::FONT_CONTROL),
            }
            TextColor(colors::TEXT_ACCENT)
        ]
    }
}

fn celestial_property_title(label: &str) -> impl Scene {
    bsn! {
        Text(label) @feathrise_editor_ui::localization::label_scene(label)
        TextFont {
            font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
            font_size: px(ui_metrics::FONT_HINT),
        }
        TextColor(colors::TEXT_MUTED)
        Node {
            width: percent(100),
            min_width: px(0),
            margin: UiRect::top(px(2)),
        }
    }
}

fn celestial_color_title(label: &str, scope: CelestialNumericScope, day: bool) -> impl Scene {
    bsn! {
        Node {
            width: percent(100),
            min_width: px(0),
            height: px(24),
            flex_shrink: 0.0,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::SpaceBetween,
            margin: UiRect::top(px(2)),
        }
        Children [

                Text(label) @feathrise_editor_ui::localization::label_scene(label)
                TextFont {
                    font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
                    font_size: px(ui_metrics::FONT_HINT),
                }
                TextColor(colors::TEXT_MUTED)
            --

                CelestialColorSwatch { scope, day }
                Node {
                    width: px(38),
                    flex_shrink: 0.0,
                    height: px(13),
                    border: UiRect::all(px(1)),
                    border_radius: BorderRadius::all(px(2)),
                }
                BackgroundColor(Color::BLACK)
                BorderColor::all(colors::COPPER_BORDER_WEAK)

        ]
    }
}

fn celestial_override_title(property: CelestialOverrideProperty) -> impl Scene {
    let label = property.label();
    bsn! {
        Node {
            width: percent(100),
            min_width: px(0),
            height: px(24),
            flex_shrink: 0.0,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::SpaceBetween,
            margin: UiRect::top(px(2)),
        }
        Children [

                Text(label) @feathrise_editor_ui::localization::label_scene(label)
                TextFont {
                    font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
                    font_size: px(ui_metrics::FONT_HINT),
                }
                TextColor(colors::TEXT_MUTED)
            --

                InteractionButton
                ~{LibraryPanel::LegacyOverride}
                CelestialOverrideToggle(property)
                Node {
                    width: px(78),
                    flex_shrink: 0.0,
                    height: px(26),
                    border: UiRect::all(px(1)),
                    border_radius: BorderRadius::all(px(3)),
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                }
                BackgroundColor(colors::BUTTON_DEV_SMALL_NORMAL)
                BorderColor::all(colors::COPPER_BORDER_WEAK)
                Children [
                    CelestialOverrideToggleLabel(property)
                    Text("跟随全局") @feathrise_editor_ui::localization::label_scene("跟随全局")
                    TextFont {
                        font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
                        font_size: px(ui_metrics::FONT_CONTROL),
                    }
                    TextColor(colors::TEXT_PRIMARY)
                ]

        ]
    }
}

fn celestial_override_color_title(property: CelestialOverrideProperty, day: bool) -> impl Scene {
    let label = property.label();
    bsn! {
        Node {
            width: percent(100),
            min_width: px(0),
            min_height: px(24),
            flex_shrink: 0.0,
            align_items: AlignItems::Center,
            column_gap: px(4),
            margin: UiRect::top(px(2)),
        }
        Children [

                Text(label) @feathrise_editor_ui::localization::label_scene(label)
                TextFont {
                    font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
                    font_size: px(ui_metrics::FONT_HINT),
                }
                TextColor(colors::TEXT_MUTED)
                Node { flex_grow: 1.0, min_width: px(0) }
            --

                CelestialColorSwatch {
                    scope: CelestialNumericScope::Scene,
                    day,
                }
                Node {
                    width: px(30),
                    flex_shrink: 0.0,
                    height: px(13),
                    border: UiRect::all(px(1)),
                    border_radius: BorderRadius::all(px(2)),
                }
                BackgroundColor(Color::BLACK)
                BorderColor::all(colors::COPPER_BORDER_WEAK)
            --

                InteractionButton
                ~{LibraryPanel::LegacyOverride}
                CelestialOverrideToggle(property)
                Node {
                    width: px(78),
                    flex_shrink: 0.0,
                    height: px(26),
                    border: UiRect::all(px(1)),
                    border_radius: BorderRadius::all(px(3)),
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                }
                BackgroundColor(colors::BUTTON_DEV_SMALL_NORMAL)
                BorderColor::all(colors::COPPER_BORDER_WEAK)
                Children [
                    CelestialOverrideToggleLabel(property)
                    Text("跟随全局") @feathrise_editor_ui::localization::label_scene("跟随全局")
                    TextFont {
                        font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
                        font_size: px(ui_metrics::FONT_CONTROL),
                    }
                    TextColor(colors::TEXT_PRIMARY)
                ]

        ]
    }
}

fn global_celestial_body() -> impl Scene {
    bsn! {
        CelestialSectionBody(CelestialNumericScope::Global)
        Node {
            display: Display::Flex,
            width: percent(100),
            min_width: px(0),
            flex_direction: FlexDirection::Column,
            row_gap: px(2),
            padding: UiRect::horizontal(px(3)),
            flex_shrink: 0.0,
        }
        Children [
            @celestial_property_title("日间基准照度")--
            @celestial_numeric_slot(CelestialNumericScope::Global, CelestialValueField::DayIlluminance)--
            @celestial_color_title("日间基准颜色 · sRGB 0–1", CelestialNumericScope::Global, true)--
            @celestial_color_slots(CelestialNumericScope::Global, true)--
            @celestial_property_title("月亮午夜峰值照度")--
            @celestial_numeric_slot(CelestialNumericScope::Global, CelestialValueField::NightIlluminance)--
            @celestial_color_title("夜间基准颜色 · sRGB 0–1", CelestialNumericScope::Global, false)--
            @celestial_color_slots(CelestialNumericScope::Global, false)--
            @celestial_property_title("天体方位角偏移")--
            @celestial_numeric_slot(CelestialNumericScope::Global, CelestialValueField::Azimuth)--
            @celestial_property_title("光源角直径")--
            @celestial_numeric_slot(CelestialNumericScope::Global, CelestialValueField::AngularDiameter)
        ]
    }
}

fn scene_celestial_body() -> impl Scene {
    bsn! {
        CelestialSectionBody(CelestialNumericScope::Scene)
        Node {
            display: Display::Flex,
            width: percent(100),
            min_width: px(0),
            flex_direction: FlexDirection::Column,
            row_gap: px(2),
            padding: UiRect::horizontal(px(3)),
            flex_shrink: 0.0,
        }
        Children [
            @celestial_override_title(CelestialOverrideProperty::DayIlluminance)--
            @celestial_numeric_slot(CelestialNumericScope::Scene, CelestialValueField::DayIlluminance)--
            @celestial_override_color_title(CelestialOverrideProperty::DayColor, true)--
            @celestial_color_slots(CelestialNumericScope::Scene, true)--
            @celestial_override_title(CelestialOverrideProperty::NightIlluminance)--
            @celestial_numeric_slot(CelestialNumericScope::Scene, CelestialValueField::NightIlluminance)--
            @celestial_override_color_title(CelestialOverrideProperty::NightColor, false)--
            @celestial_color_slots(CelestialNumericScope::Scene, false)--
            @celestial_override_title(CelestialOverrideProperty::Azimuth)--
            @celestial_numeric_slot(CelestialNumericScope::Scene, CelestialValueField::Azimuth)--
            @celestial_override_title(CelestialOverrideProperty::AngularDiameter)--
            @celestial_numeric_slot(CelestialNumericScope::Scene, CelestialValueField::AngularDiameter)
        ]
    }
}

fn scene_environment() -> impl Scene {
    bsn! { ~{LibraryPanel::Page(EnvironmentPage::Scene)} ~{library::column(Display::Flex)} Children [
        @crate::ui::context_help::section_header("环境来源", "场景可以继承工程默认、引用指定的全局方案，或保存独立副本。共享外观在全局环境库编辑。")--
        SceneEditorEnvironmentText EnvironmentSidebarText(EnvironmentTextField::SceneContext)
        Text("未进入场景") @feathrise_editor_ui::localization::label_scene("未进入场景")
        TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_CONTROL) }
        TextColor(colors::TEXT_VALUE)
        TextLayout { linebreak: bevy::text::LineBreak::AnyCharacter }
        Node { width: percent(100), min_width: px(0), flex_shrink: 0.0 }--
        @field_text(EnvironmentTextField::SceneSource)--
        @field_text(EnvironmentTextField::SceneHint)--
        @library::scene_options()--
        @field_text(EnvironmentTextField::CurrentValues)--
        EnvironmentMapControls ~{library::column(Display::None)} Children [
            @inspector_section_title("天空与环境光")--
            @two_button_row("动态天空", EditorAction::SkyModeDynamic, "天空盒", EditorAction::SkyModeSkybox)--
            @two_button_row("使用所选资源", EditorAction::SetSelectedSkybox, "清除资源", EditorAction::ClearSkybox)--
            @environment_sky_fields(false)--
            @celestial_section_header(CelestialNumericScope::Scene)--
            @scene_celestial_body()
        ]--
        @field_text(EnvironmentTextField::SceneFeedback)
    ] }
}

fn library_environment() -> impl Scene {
    bsn! { ~{LibraryPanel::Page(EnvironmentPage::Library)} ~{library::column(Display::None)} Children [
        @crate::ui::context_help::section_header("全局方案", "默认为继承工程的场景提供外观。其他场景也可直接引用任一个方案。顶部保存统一提交库和场景修改。")--
        @library::library_list()--
        @field_text(EnvironmentTextField::GlobalFeedback)--
        ~{LibraryPanel::SelectedProfile} ~{library::column(Display::None)} Children [
            @library::profile_name()--
            @property_button("设为工程默认", LibraryButton::SetDefault, 0.0)--
            @library::profile_text(ProfileText::Impact)--
            @inspector_section_title("天空与环境光")--
            @library::button_pair(("动态天空", LibraryButton::GlobalSkyMode(SceneSkyMode::Dynamic)),
                ("天空盒", LibraryButton::GlobalSkyMode(SceneSkyMode::Skybox)))--
            @library::button_pair(("使用所选资源", LibraryButton::SetGlobalSkybox), ("清除资源", LibraryButton::ClearGlobalSkybox))--
            @library::profile_text(ProfileText::Skybox)--
            @environment_sky_fields(true)--
            @celestial_section_header(CelestialNumericScope::Global)--
            @global_celestial_body()
        ]
    ] }
}

/// 场景与方案库共用唯一模拟参数组，按当前编辑对象显示并提交作者事务。
pub(in crate::ui) fn environment_page() -> impl Scene {
    bsn! {
        SceneEditorSidebarPage(EditorSidebarTab::Right(EditorRightSidebarTab::Environment))
        SceneEditorRightPanelScroll
        RelativeCursorPosition::default()
        ScrollPosition::default() feathrise_editor_ui::EditorScrollArea
        Node {
            display: Display::None,
            width: percent(100), min_width: px(0),
            flex_grow: 1.0, min_height: px(0),
            flex_direction: FlexDirection::Column, row_gap: px(3),
            padding: UiRect::top(px(3)), overflow: Overflow::scroll_y(),
        }
        Children [
            @library::tabs()--
            @scene_environment()--
            @library_environment()--
            // 全局方案与独立场景编辑同一组持久参数；共享来源只在上方显示有效值。
            ~{LibraryPanel::Simulation} ~{library::column(Display::None)} Children [
                @crate::ui::context_help::section_header("时间、天气与背景风", "参数随当前环境方案保存。背景风可随天气变化，也可设为 0.00～20.00 级。制作场景独立副本后可单独修改。")--
                WorldEnvironmentControlsSlot ~{library::column(Display::Flex)}
            ]
        ]
    }
}
