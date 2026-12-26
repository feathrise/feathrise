//! 权重右栏的静态 BSN 结构。按钮标记由场景插件消费，动态文案由原会话回显。

use bevy::{asset::HandleTemplate, prelude::*, text::{EditableText, FontSourceTemplate}, ui::FocusPolicy};
use feathrise_editor_core::{EditorTextInput, FONT_PATH};
use feathrise_editor_ui::{
    ButtonColors, EditorChecked, EditorLiteralColor, InteractionButton,
    animation_timeline::icons::{Icon, icon}, check_indicator, colors, line_icon, metrics,
};
use feathrise_editor_weights_model::{
    components::{Action, EditControls, Entry, Field, GarmentField, Label, PanelPart, Slot},
    types::{HEAT_COLORS, Tool},
};

const NORMAL: ButtonColors = ButtonColors::new(
    colors::BUTTON_DEV_SMALL_NORMAL,
    colors::BUTTON_DEV_SMALL_HOVERED,
    colors::BUTTON_DEV_SMALL_PRESSED,
);

fn label(role: Label) -> impl Scene {
    let mut node = Node { min_width: px(0), flex_shrink: 0., overflow: Overflow::clip_x(), ..default() };
    let mut color = colors::TEXT_PRIMARY;
    let mut align = Justify::Left;
    let mut size = metrics::FONT_CONTROL;
    match role {
        Label::Button(_) => align = Justify::Center,
        Label::Percent(_) => { node.width = px(56); align = Justify::Right; }
        Label::Influence(_) => node.width = percent(38),
        Label::Target | Label::Joint | Label::Selection | Label::Geometry | Label::Displayed => {
            node.flex_grow = 1.;
            node.flex_basis = px(0);
            if matches!(role, Label::Target | Label::Joint | Label::Selection) { size = metrics::FONT_BODY; }
            else { color = colors::TEXT_MUTED; }
            if matches!(role, Label::Geometry) { align = Justify::Center; }
        }
        Label::Surface | Label::JointIndex => color = colors::TEXT_MUTED,
        Label::Notice | Label::EntryNotice => color = colors::TEXT_ACCENT,
        _ => {}
    };
    // 行内短标签按整段文字占宽，宽度不够时由外层工具组换行。长模型名、骨骼名和回执允许折行。
    let wrap = if matches!(role, Label::Button(_) | Label::Percent(_) | Label::JointIndex | Label::Mode | Label::Caption(..)) {
        bevy::text::LineBreak::NoWrap
    } else { bevy::text::LineBreak::AnyCharacter };
    bsn! {
        ~{role} Text("") ~{FocusPolicy::Pass} Pickable::IGNORE
        TextFont {
            font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
            font_size: px(size)
        }
        TextColor(color) ~{TextLayout::new(align, wrap)} ~{node}
    }
}

fn control(action: Action) -> impl Scene {
    let mut node = Node {
        min_height: px(24), min_width: px(0), flex_shrink: 0.,
        justify_content: JustifyContent::Center, align_items: AlignItems::Center,
        padding: UiRect::horizontal(px(5)), border: UiRect::all(px(1)),
        border_radius: BorderRadius::all(px(3)), overflow: Overflow::clip_x(), column_gap: px(4),
        ..default()
    };
    let mut border = colors::COPPER_BORDER_WEAK;
    match action {
        Action::Mode(_) => {
            node.flex_direction = FlexDirection::Column;
            node.min_height = px(46);
            node.row_gap = px(2);
            node.padding = UiRect::horizontal(px(2));
            node.flex_basis = px(51);
            node.flex_grow = 1.;
        }
        Action::Visible | Action::Mirror | Action::Mask | Action::Heat | Action::Skeleton => {
            node.padding = UiRect::ZERO;
            node.border = UiRect::ZERO;
            node.column_gap = px(5);
        }
        Action::Mesh(_) => { node.width = px(24); node.padding = UiRect::ZERO; }
        Action::Apply | Action::Remove | Action::Assign | Action::FinishPose => node.flex_grow = 1.,
        Action::Discard => border = colors::DANGER_BORDER,
        _ => {}
    }
    bsn! {
        InteractionButton ~{action} ~{NORMAL} ~{node}
        BackgroundColor(colors::BUTTON_DEV_SMALL_NORMAL) BorderColor::all(border)
    }
}

fn button(action: Action) -> impl Scene {
    bsn! { @control(action) Children [@label(Label::Button(action))] }
}

fn check(action: Action) -> impl Scene {
    bsn! { @control(action) ~{EditorChecked(false)}
        Children [@check_indicator()--@label(Label::Button(action))] }
}

fn image(path: &'static str, size: f32) -> impl Scene {
    let handle = HandleTemplate::Path(path.into());
    bsn! { Pickable::IGNORE ~{FocusPolicy::Pass} ImageNode { image: handle, color: colors::TEXT_PRIMARY }
        Node { width: px(size), height: px(size), flex_shrink: 0.0 } }
}

fn row() -> impl Scene {
    bsn! { Node { width: percent(100), min_width: px(0), flex_shrink: 0.0, column_gap: px(5),
        justify_content: JustifyContent::SpaceBetween, align_items: AlignItems::Center } }
}

fn flow() -> impl Scene {
    bsn! { Node { width: percent(100), min_width: px(0), flex_shrink: 0.0, column_gap: px(4), row_gap: px(4),
        flex_wrap: FlexWrap::Wrap, justify_content: JustifyContent::SpaceBetween, align_items: AlignItems::Center } }
}

fn section() -> impl Scene {
    bsn! { Node { flex_direction: FlexDirection::Column, flex_shrink: 0.0,
        row_gap: px(4), padding: UiRect::top(px(6)), border: UiRect::top(px(1)) }
        BorderColor::all(colors::COPPER_BORDER_WEAK) }
}

pub(super) fn entry(action: Action) -> impl Scene {
    bsn! {
        ~{Entry(action)}
        Node { display: Display::None, max_width: percent(100), flex_direction: FlexDirection::Column,
            row_gap: px(3), flex_shrink: 0.0 } // 模型操作并排；属性栏较窄时整项换行。
        Children [@button(action)--@label(Label::EntryNotice)]
    }
}

fn model() -> impl Scene {
    bsn! { Node { flex_direction: FlexDirection::Column, row_gap: px(6), flex_shrink: 0.0 }
        Children [
            @row() Children [
                @label(Label::Target)--
                Node { padding: UiRect::axes(px(5), px(2)), border_radius: BorderRadius::all(px(3)), flex_shrink: 0.0 }
                BackgroundColor(colors::SELECT_BG) Children [@label(Label::Mode)]
            ]--
            @row() Children [
                @icon(Icon::Bone, colors::TEXT_MUTED)--@label(Label::Joint)--@label(Label::JointIndex)--
                @control(Action::Lock) EditControls Children [
                    @image("icons/editor/mesh_locked.png", 14.) ~{PanelPart::LockIcon(true)}--
                    @image("icons/editor/mesh_unlocked.png", 14.) ~{PanelPart::LockIcon(false)}--
                    @label(Label::Button(Action::Lock))
                ]
            ]--
            @row() Children [
                @control(Action::Mesh(-1)) EditControls Children [@icon(Icon::PreviousFrame, colors::TEXT_PRIMARY)]--
                @label(Label::Geometry)--
                @control(Action::Mesh(1)) EditControls Children [@icon(Icon::NextFrame, colors::TEXT_PRIMARY)]
            ]
        ]
    }
}

fn tool(tool: Tool, glyph: impl Scene) -> impl Scene {
    let action = Action::Mode(tool);
    bsn! { @control(action) Children [@glyph--@label(Label::Button(action))] }
}

fn tools() -> impl Scene {
    let wave = line_icon(&[
        &[(2., 7.), (7., 5.), (12., 7.), (17., 9.), (22., 7.)],
        &[(2., 12.), (7., 10.), (12., 12.), (17., 14.), (22., 12.)],
        &[(2., 17.), (7., 15.), (12., 17.), (17., 19.), (22., 17.)],
    ], 18., colors::TEXT_PRIMARY);
    bsn! {
        @section() EditControls
        Children [
            @row() Children [@label(Label::Caption("编辑工具", "Edit tools"))--@label(Label::Caption("单选", "Choose one"))]--
            @flow() Children [
                @tool(Tool::Point, image("icons/editor/tool_select.png", 18.))--
                @tool(Tool::Add, icon(Icon::ZoomIn, colors::TEXT_PRIMARY))--
                @tool(Tool::Subtract, icon(Icon::ZoomOut, colors::TEXT_PRIMARY))--
                @tool(Tool::Smooth, wave)
            ]--
            @flow() Children [@check(Action::Visible)--@check(Action::Mirror)--@check(Action::Mask)]
        ]
    }
}

fn influence(slot: usize) -> impl Scene {
    // 权重条是只读图例，数值编辑仍由视口工具条与原应用命令完成。
    bsn! { @row() ~{PanelPart::Influence(slot)} Pickable::IGNORE
        Children [
            @label(Label::Influence(slot))--
            Node { flex_grow: 1.0, flex_basis: px(0), height: px(5), border_radius: BorderRadius::all(px(2)) }
            BackgroundColor(colors::SELECT_BG) Pickable::IGNORE Children [
                ~{PanelPart::Fill(slot)} Node { height: percent(100), width: px(0), border_radius: BorderRadius::all(px(2)) }
                BackgroundColor(colors::TEXT_ACCENT) Pickable::IGNORE
            ]--
            @label(Label::Percent(slot))
        ]
    }
}

fn selection() -> impl Scene {
    bsn! { @section() EditControls Children [
        @row() Children [@label(Label::Selection)--@button(Action::Clear)]--
        @influence(0)--@influence(1)--@influence(2)--@influence(3)--
        @flow() Children [@button(Action::Apply)--@button(Action::Remove)--@button(Action::Assign)]--
        @label(Label::TransferSource)--
        @flow() Children [@button(Action::TransferSource)--@button(Action::Transfer)]--
        @flow() Children [@parameter(Field::TransferStrength)--@parameter(Field::CleanThreshold)]--
        @flow() Children [@button(Action::Inspect)--@button(Action::Clean)]--
        @label(Label::Garment)--
        @flow() Children [@button(Action::BindGarment)]--
        @section() ~{PanelPart::Wearable} Children [
            @label(Label::Wearable)--
            @label(Label::Caption("隐藏身体节点名（每行一个）", "Body nodes to hide (one per line)"))--
            @garment_field(GarmentField::Hide)--
            @label(Label::Caption("染色 sRGB（R,G,B,A 各 0–1，可留空）", "sRGB tint (R,G,B,A from 0 to 1, optional)"))--
            @garment_field(GarmentField::Tint)--
            @flow() Children [@button(Action::MarkGarment)--@button(Action::UnmarkGarment)]
        ]
    ] }
}

fn garment_field(field: GarmentField) -> impl Scene {
    let multiline = field == GarmentField::Hide;
    let height = if multiline { 57. } else { 26. };
    bsn! {
        feathrise_editor_ui::EditorTextScrollArea
        Node { width: percent(100), height: px(height), flex_shrink: 0., padding: UiRect::axes(px(5), px(3)),
            border: UiRect::all(px(1)), overflow: Overflow::scroll_y() }
        BackgroundColor(colors::INPUT_BG) BorderColor::all(colors::INPUT_ACTIVE_BORDER)
        Children [
            // 指针焦点请求在带有 TabIndex 的真实输入实体上停止，不能穿透到外层权重滚动栏。
            ~{field} ~{super::garment::Source::default()} EditorTextInput ~{bevy::input_focus::tab_navigation::TabIndex(0)}
            ~{FocusPolicy::Block} ~{EditableText { allow_newlines: multiline, ..EditableText::new("") }}
            Node { width: percent(100), min_height: px(height - 8.) }
            TextLayout::linebreak(bevy::text::LineBreak::AnyCharacter)
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(metrics::FONT_CONTROL) }
            TextColor(colors::TEXT_PRIMARY)
        ]
    }
}

fn parameter(field: Field) -> impl Scene {
    bsn! { ~{Slot(field)} Node { height: px(26), min_width: px(140), flex_grow: 1., flex_basis: px(140) } }
}

fn display() -> impl Scene {
    let compare = line_icon(&[&[(12., 2.), (12., 22.)], &[(9., 4.), (3., 4.), (3., 20.), (9., 20.)],
        &[(15., 4.), (21., 4.), (21., 20.), (15., 20.)]], 15., colors::TEXT_PRIMARY);
    let stops = HEAT_COLORS.into_iter().map(|c| Color::linear_rgb(c.x, c.y, c.z).into()).collect();
    let ramp = BackgroundGradient::from(LinearGradient::to_right(stops).in_linear_rgb());
    bsn! { @section() Children [
        @label(Label::Caption("显示与对照", "Display and compare"))--
        @flow() Children [
            @check(Action::Heat)--@check(Action::Skeleton)--
            @control(Action::Compare) EditControls Children [@compare--@label(Label::Button(Action::Compare))]
        ]--
        @row() ~{PanelPart::Legend} Children [
            @label(Label::Caption("0", "0"))--
            Node { height: px(6), flex_grow: 1.0, border_radius: BorderRadius::all(px(2)) }
            ~{ramp} EditorLiteralColor Pickable::IGNORE--
            @label(Label::Caption("1  粉色为选区", "1  Pink selection"))
        ]--
        @row() Children [@button(Action::Rest) EditControls--@label(Label::Displayed)]
    ] }
}

fn footer() -> impl Scene {
    // 关闭在末行右侧，放弃则独占上一行左侧。两者使用不同实体，避免草稿换代时误触。
    bsn! { Node { flex_direction: FlexDirection::Column, row_gap: px(6), flex_shrink: 0.0, margin: UiRect::top(Val::Auto) }
        Children [
            @label(Label::Surface)--
            @section() Children [
                @flow() ~{Entry(Action::Discard)} Children [
                    @button(Action::Discard)--@label(Label::Caption("未保存的修权将丢失", "Unsaved weights will be lost"))
                ]--
                @flow() Children [
                    @label(Label::Caption("文件修改在顶栏保存", "Save in the top bar"))--
                    @button(Action::Close) ~{Entry(Action::Close)}
                ]
            ]
        ]
    }
}

pub(super) fn sidebar_page() -> impl Scene {
    bsn! {
        feathrise_editor_ui::EditorScrollArea
        Node {
            display: Display::None, width: percent(100), min_width: px(0), min_height: px(0),
            flex_grow: 1.0, flex_basis: px(0), flex_direction: FlexDirection::Column,
            overflow: Overflow::scroll_y(), row_gap: px(6), padding: UiRect::all(px(4))
        }
        Children [
            @model()--
            @row() ~{Entry(Action::FinishPose)} Children [@button(Action::FinishPose)]--
            @label(Label::Notice)--
            @tools()--@selection()--@display()--@footer()
        ]
    }
}
