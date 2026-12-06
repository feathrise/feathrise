//! 场景外观、全局环境方案和持久模拟参数的布局。

use feathrise_editor_ui::InteractionButton;
use feathrise_editor_ui::metrics as ui_metrics;
use bevy::prelude::*;
use bevy::ui::RelativeCursorPosition;
use feathrise_scene_content::SceneSkyMode;

use super::inspector::{self, Caption, Group};
use super::components::{EnvironmentMapControls, EnvironmentSidebarText};
use super::library::{self, EnvironmentPage, LibraryButton, LibraryPanel};
use super::types::EnvironmentTextField;
use crate::authoring::{
    CelestialColorSwatch, CelestialNumericInputSlot, CelestialNumericKey, CelestialNumericScope,
    CelestialOverrideToggle, CelestialOverrideToggleLabel,
    CelestialValueField,
    EnvironmentNumericInputSlot, EnvironmentNumericKind, GlobalEnvironmentNumericInputSlot,
};
use crate::components::{SceneEditorEnvironmentText, SceneEditorRightPanelScroll};
use crate::types::EditorAction;
use crate::ui::placement_transform::property_button;
use crate::ui::scene::flex_editor_button;
use crate::ui::sidebars::{EditorRightSidebarTab, EditorSidebarTab, SceneEditorSidebarPage};
use crate::ui::theme as colors;
use crate::world_environment_controls::{WorldEnvironmentControlsSlot, BackgroundWindSlot};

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
        @inspector::font(ui_metrics::FONT_HINT)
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
        @panel(LibraryPanel::SkyboxBrightness, environment_numeric_slot(EnvironmentNumericKind::SkyboxBrightness, global))--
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

/// 旧场景保留逐项覆盖。独立场景和全局方案直接编辑同一组属性。
fn light_property(scope: CelestialNumericScope, field: CelestialValueField, day_color: Option<bool>) -> impl Scene {
    let property = field.property();
    let legacy_toggle = (scope == CelestialNumericScope::Scene).then(|| bsn! {
        ~{LibraryPanel::LegacyOverride} InteractionButton CelestialOverrideToggle(property)
        Node { min_width: px(66), height: px(23), align_items: AlignItems::Center,
            justify_content: JustifyContent::Center, border: px(1), border_radius: BorderRadius::all(px(3)) }
        BackgroundColor(colors::BUTTON_DEV_SMALL_NORMAL) BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [CelestialOverrideToggleLabel(property) Text("") @inspector::font(ui_metrics::FONT_HINT)
            TextColor(colors::TEXT_PRIMARY) Pickable::IGNORE]
    });
    let swatch = day_color.map(|day| bsn! {
        CelestialColorSwatch { scope, day } Node { width: px(27), height: px(12), border: px(1) }
        BackgroundColor(Color::BLACK) BorderColor::all(colors::COPPER_BORDER_WEAK) Pickable::IGNORE
    });
    let title = match day_color {
        Some(true) => "日间基准颜色 · sRGB 0–1",
        Some(false) => "夜间基准颜色 · sRGB 0–1",
        None => property.label(),
    };
    let value = (day_color.map(|day| celestial_color_slots(scope, day)),
        day_color.is_none().then(|| celestial_numeric_slot(scope, field)));
    bsn! { ~{library::column(Display::Flex)} Children [
        Node { width: percent(100), min_width: px(0), min_height: px(22), align_items: AlignItems::Center, column_gap: px(5) }
        Children [@inspector::label(title)-- Node { flex_grow: 1.0 } Pickable::IGNORE-- @swatch-- @legacy_toggle]--
        @value
    ] }
}

fn light_fields(scope: CelestialNumericScope) -> impl Scene {
    use CelestialValueField::*;
    let rows = [(DayIlluminance, None), (DayRed, Some(true)), (NightIlluminance, None),
        (NightRed, Some(false)), (Azimuth, None), (AngularDiameter, None)]
        .into_iter().map(|(field, day)| light_property(scope, field, day)).collect::<Vec<_>>();
    bsn! { ~{library::column(Display::Flex)} Children [{rows}] }
}

fn panel(kind: LibraryPanel, content: impl Scene) -> impl Scene {
    bsn! { ~{kind} ~{library::column(Display::None)} Children [@content] }
}

fn reading(label: &'static str, field: Caption) -> impl Scene {
    // 标签和值从同一基线开始。两列有确定宽度，长 KTX2 路径可以在值列内换行。
    bsn! { Node { display: Display::Grid, width: percent(100), min_width: px(0), min_height: px(24),
        grid_template_columns: vec![RepeatedGridTrack::flex(2, 1.0)], flex_shrink: 0.0,
        align_items: AlignItems::Start, column_gap: px(6), padding: UiRect::vertical(px(3)) }
        Children [
            @inspector::label(label) Node { min_width: px(0), width: percent(100) }--
            @inspector::caption(field, ui_metrics::FONT_CONTROL, colors::TEXT_VALUE)
            Node { min_width: px(0), width: percent(100) }
            TextLayout { justify: Justify::Right, linebreak: bevy::text::LineBreak::AnyCharacter }
        ] }
}

fn sky() -> impl Scene {
    let scene_actions = bsn! { EnvironmentMapControls ~{library::column(Display::None)} Children [
        @two_button_row("动态天空", EditorAction::SkyModeDynamic, "天空盒", EditorAction::SkyModeSkybox)--
        @two_button_row("使用所选资源", EditorAction::SetSelectedSkybox, "清除资源", EditorAction::ClearSkybox)
    ] };
    let library_actions = bsn! { ~{library::column(Display::Flex)} Children [
        @library::button_pair(("动态天空", LibraryButton::GlobalSkyMode(SceneSkyMode::Dynamic)),
            ("天空盒", LibraryButton::GlobalSkyMode(SceneSkyMode::Skybox)))--
        @library::button_pair(("使用所选资源", LibraryButton::SetGlobalSkybox), ("清除资源", LibraryButton::ClearGlobalSkybox))
    ] };
    inspector::group(Group::Sky, bsn! { ~{library::column(Display::Flex)} Children [
        @reading("天空模式", Caption::SkyMode)-- @reading("天空资源 · KTX2", Caption::Asset)--
        @panel(LibraryPanel::Page(EnvironmentPage::Scene), scene_actions)--
        @panel(LibraryPanel::Page(EnvironmentPage::Library), library_actions)--
        @panel(LibraryPanel::Page(EnvironmentPage::Scene), environment_sky_fields(false))--
        @panel(LibraryPanel::Page(EnvironmentPage::Library), environment_sky_fields(true))
    ] })
}

fn scene_context() -> impl Scene {
    bsn! { ~{LibraryPanel::Page(EnvironmentPage::Scene)} ~{library::column(Display::Flex)} Children [
        SceneEditorEnvironmentText EnvironmentSidebarText(EnvironmentTextField::SceneContext)
        Text("") @inspector::font(ui_metrics::FONT_CONTROL) TextColor(colors::TEXT_VALUE)
        TextLayout { linebreak: bevy::text::LineBreak::AnyCharacter }--
        @library::scene_options()-- @inspector::hero()--
        ~{LibraryPanel::SceneOptions} Node { width: percent(100), min_width: px(0), min_height: px(26), align_items: AlignItems::Center, column_gap: px(4) }
        Children [
            @inspector::caption(Caption::Scope, ui_metrics::FONT_HINT, colors::TEXT_HINT)
            Node { flex_grow: 1.0, flex_basis: px(0), min_width: px(0) }--
            ~{LibraryPanel::Linked} Node { width: px(76), flex_shrink: 0.0 }
            Children [@property_button("编辑此方案", LibraryButton::OpenLinked, 0.0)]--
            ~{LibraryPanel::IndependentAction} Node { width: px(92), flex_shrink: 0.0 }
            Children [@property_button("使用独立配置", LibraryButton::MakeLocal, 0.0)]
        ]--
        @field_text(EnvironmentTextField::SceneHint)-- @field_text(EnvironmentTextField::SceneFeedback)
    ] }
}

/// 两个页签共用四组属性和滚动宿主。只显隐固定的输入槽，保留输入焦点、拖动和撤销身份。
pub(in crate::ui) fn environment_page() -> impl Scene {
    bsn! {
        SceneEditorSidebarPage(EditorSidebarTab::Right(EditorRightSidebarTab::Environment))
        SceneEditorRightPanelScroll RelativeCursorPosition::default()
        ScrollPosition::default() feathrise_editor_ui::EditorScrollArea
        Node { display: Display::None, width: percent(100), min_width: px(0), flex_grow: 1.0,
            min_height: px(0), flex_direction: FlexDirection::Column, row_gap: px(4),
            padding: UiRect::top(px(3)), overflow: Overflow::scroll_y() }
        Children [
            @library::tabs()-- @scene_context()--
            @panel(LibraryPanel::Page(EnvironmentPage::Library), library::library_list())--
            @panel(LibraryPanel::Page(EnvironmentPage::Library), field_text(EnvironmentTextField::GlobalFeedback))--
            ~{LibraryPanel::Parameters} ~{library::column(Display::None)} Children [
                @sky()--
                @inspector::group(Group::Light, bsn! { ~{library::column(Display::Flex)} Children [
                    @panel(LibraryPanel::Page(EnvironmentPage::Scene), light_fields(CelestialNumericScope::Scene))--
                    @panel(LibraryPanel::Page(EnvironmentPage::Library), light_fields(CelestialNumericScope::Global))
                ] })--
                @inspector::group(Group::Time, bsn! { ~{library::column(Display::Flex)} Children [
                    @panel(LibraryPanel::Simulation, bsn! { WorldEnvironmentControlsSlot ~{library::column(Display::Flex)} })--
                    ~{LibraryPanel::ReadOnlySimulation} ~{library::column(Display::None)} Children [
                        @reading("起始时间", Caption::StartTime)-- @reading("起始月份", Caption::Date)--
                        @reading("时间暂停", Caption::Pause)-- @reading("天气模式", Caption::Weather)-- @reading("过渡进度", Caption::Transition)
                    ]
                ] })--
                @inspector::group(Group::Wind, bsn! { ~{library::column(Display::Flex)} Children [
                    @panel(LibraryPanel::Simulation, bsn! { BackgroundWindSlot ~{library::column(Display::Flex)} })--
                    ~{LibraryPanel::ReadOnlySimulation} ~{library::column(Display::None)} Children [
                        @reading("背景风来源", Caption::WindMode)-- @reading("背景风级", Caption::WindGrade)
                    ]
                ] })
            ]--
            @panel(LibraryPanel::SceneDetails, inspector::group(Group::Details, bsn! {
                ~{library::column(Display::Flex)} Children [@field_text(EnvironmentTextField::SceneSource)-- @field_text(EnvironmentTextField::CurrentValues)]
            }))
        ]
    }
}
