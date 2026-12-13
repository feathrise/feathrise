//! 连续动作表与姿势工具栏：通道树复用固定控件池，不截断关键帧数据。

use feathrise_editor_ui::InteractionButton;
use feathrise_editor_animation_model::assembly::ClipFrameField;
use super::{components::*, docking::{
    BindModelButton, BindModelHome, BindModelStatus, ClipCreateButton, ClipEditButton, InlinePropertyHost, PropertySection,
}};
use feathrise_editor_core::{FONT_PATH, SceneEditorPresetWorkspaceScroll};
use feathrise_editor_ui::{animation_timeline::{self as timeline, icons::{Icon, icon}, panel::{Host, IconHint}}, colors};
use bevy::{
    prelude::*,
    text::FontSourceTemplate,
    ui::{FocusPolicy, RelativeCursorPosition},
};
use feathrise_editor_ui::{
    NumericInputScrubConfig, NumericInputSpec, NumericScrubFieldOptions, NumericScrubFieldStyle,
    NumericValue, metrics as ui_metrics, spawn_localized_numeric_scrub_field,
};

fn label(text: &str, kind: AnimationLabel) -> impl Scene {
    let clip_summary = matches!(kind, AnimationLabel::Clip | AnimationLabel::ClipParameters);
    let wraps = clip_summary || matches!(kind, AnimationLabel::MorphTarget);
    let layout = if wraps {
        TextLayout::linebreak(bevy::text::LineBreak::WordOrCharacter)
    } else {
        TextLayout::no_wrap()
    };
    let width = if clip_summary { percent(100) } else { Val::Auto };
    let max_width = if wraps { percent(100) } else { Val::Auto };
    let size = if matches!(kind, AnimationLabel::Hint) { ui_metrics::FONT_HINT } else { ui_metrics::FONT_CONTROL };
    bsn! { ~{kind} Text(text) ~{FocusPolicy::Pass}
        TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(size) }
        TextColor(colors::TEXT_PRIMARY) ~{layout}
        Node { width, min_width: px(0), max_width, overflow: Overflow::clip_x() }
    }
}

pub(super) fn button(text: &str, action: AnimationAction) -> impl Scene {
    bsn! { InteractionButton ~{AnimationButton { action, binding: 0 }}
        Node { height: px(26), padding: UiRect::horizontal(px(6)), flex_shrink: 0.0,
            align_items: AlignItems::Center, justify_content: JustifyContent::Center,
            border: px(1), border_radius: BorderRadius::all(px(2)) }
        BackgroundColor(colors::SLOT_BG) BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [@label(text, AnimationLabel::Button(action))]
    }
}

fn step_button(action: AnimationAction, kind: Icon, hint: &'static str) -> impl Scene {
    bsn! { InteractionButton ~{AnimationButton { action, binding: 0 }} ~{IconHint(hint)}
        ~{timeline::control_node(true)}
        BackgroundColor(timeline::CONTROL_BG) BorderColor::all(timeline::GRID)
        Children [@icon(kind, timeline::TEXT)] }
}

fn bind_button() -> impl Scene {
    bsn! { BindModelButton AnimationDirectSourceControls @button("绑定所选模型", AnimationAction::BindSelectedModel) }
}

fn bind_status() -> impl Scene {
    bsn! { BindModelStatus @label("", AnimationLabel::Model) }
}

fn numeric_slot(field: AnimationNumericField) -> impl Scene {
    let base = if matches!(field, AnimationNumericField::Range(_)) { px(82) } else { px(90) };
    bsn! { ~{AnimationNumericSlot(field)}
        Node { min_width: base, height: px(26), flex_grow: 1.0, flex_basis: base }
    }
}

fn wrap_row() -> impl Scene {
    bsn! {
        Node { min_width: px(0), max_width: percent(100), flex_wrap: FlexWrap::Wrap,
            align_items: AlignItems::Center, column_gap: px(3), row_gap: px(3) }
    }
}

/// 新建入口可借给更多菜单，编辑仍随当前片段或时间轴选择显示。
pub(super) fn mode_controls() -> impl Scene {
    bsn! { @wrap_row()
        Children [ClipCreateButton @button("新建动画", AnimationAction::CreateClip)--
            ClipEditButton @button("编辑动画", AnimationAction::ToggleEditing) Node { width: px(88) }]
    }
}

fn property_home(section: PropertySection) -> impl Scene {
    bsn! { ~{InlinePropertyHost(section)} @wrap_row() }
}

pub(super) fn clip_columns(properties: bool) -> Vec<RepeatedGridTrack> {
    if properties { vec![RepeatedGridTrack::flex(1, 1.)] }
    else { vec![RepeatedGridTrack::flex(1, 1.), RepeatedGridTrack::px(1, 0.)] }
}

fn clip_header() -> impl Scene {
    // 固定右端和最小标题区；管理菜单浮在轨道上，不参与工具栏测量。
    let help = feathrise_editor_ui::localization::EditorLocale::Chinese.text("help.animation-timeline");
    bsn! {
        Node { width: percent(100), min_width: px(0), flex_shrink: 0.0,
            align_items: AlignItems::Center, column_gap: px(5), row_gap: px(3), flex_wrap: FlexWrap::Wrap }
        Children [
            Node { min_width: px(143), flex_basis: px(0), flex_grow: 1.0, column_gap: px(3), align_items: AlignItems::Center }
            Children [
            ~{InlinePropertyHost(PropertySection::Clips)}
            Node { min_width: px(0), max_width: px(160), height: px(26), flex_grow: 1.0, flex_basis: px(0), overflow: Overflow::clip() }
            Children [
                // 同一标题借给外部动作的属性栏时仍用整栏换行，完整播放参数随标题归还。
                ~{PropertySection::Clips}
                Node { display: Display::Grid, width: percent(100), min_width: px(0),
                    align_items: AlignItems::Center, grid_template_columns: clip_columns(false), row_gap: px(3) }
                Children [@label("动作", AnimationLabel::Clip)-- @label("", AnimationLabel::ClipParameters)]
            ]--
            @super::clip_management::toggle()
            ]
        --
            @timeline::panel::playbar(Host::Animation)
        --
            Node { min_width: px(143), flex_basis: px(0), flex_grow: 1.0, justify_content: JustifyContent::FlexEnd,
                align_items: AlignItems::Center, column_gap: px(5) }
            Children [
            super::docking::ClipEditHost Node { width: px(88), height: px(26) }--
            Node { width: px(18), height: px(18) }
            Children [
                @feathrise_editor_ui::context_help::help_button("动画编辑", help, FONT_PATH)
            ]
        --
            AnimationTimelineClose @step_button(AnimationAction::CloseTimeline, Icon::Close, "关闭动画")
            ]--
            @super::clip_management::scene()
        ]
    }
}

/// 两种文档只提供数据。节点、姿势、播放区间和动作导航始终属于这一行。
fn clip_tools() -> impl Scene {
    bsn! {
        Node { width: percent(100), min_width: px(0), flex_direction: FlexDirection::Column }
        Children [
            @wrap_row() Node { width: percent(100), column_gap: px(4) }
            Children [
                // 名称只用这一行的剩余宽度，切换到长骨骼名不能挤走右侧的还原按钮。
                @property_home(PropertySection::Pose) Node { flex_basis: px(164), flex_grow: 1.0, max_width: px(230) }
                Children [
                    ~{PropertySection::Pose} @wrap_row() Node { width: percent(100), flex_wrap: FlexWrap::NoWrap }
                    Children [@icon(Icon::Bone, timeline::MUTED)--
                        @label("", AnimationLabel::Bone) Node { flex_grow: 1.0 }--
                        @step_button(AnimationAction::PreviousBone, Icon::Up, "上一节点")--
                        @step_button(AnimationAction::NextBone, Icon::Down, "下一节点")]
                ]--
                AnimationWriteControls ~{feathrise_editor_ui::EditorChecked(false)} InteractionButton
                ~{AnimationButton { action: AnimationAction::ToggleAutoKey, binding: 0 }}
                ~{timeline::control_node(false)} Node { column_gap: px(4) }
                BackgroundColor(timeline::CONTROL_BG) BorderColor::all(timeline::GRID)
                Children [@feathrise_editor_ui::check_indicator()-- @label("", AnimationLabel::Button(AnimationAction::ToggleAutoKey))]--
                AnimationWriteControls @button("插入姿势", AnimationAction::InsertPose)--
                @numeric_slot(AnimationNumericField::Range(ClipFrameField::Frame))--
                @numeric_slot(AnimationNumericField::Range(ClipFrameField::EndFrame))--
                ClipNavigation @wrap_row() Node { flex_shrink: 0.0 }
                Children [@label("", AnimationLabel::ClipSummary)--
                    @step_button(AnimationAction::PreviousClip, Icon::PreviousFrame, "前动作")--
                    @step_button(AnimationAction::NextClip, Icon::NextFrame, "后动作")]--
                ~{AnimationWriteControls::History} @button("还原姿势", AnimationAction::ResetPose)
            ]--
            @property_home(PropertySection::Binding)
            Children [
                ~{PropertySection::Binding} BindModelHome @wrap_row()
                Children [@bind_button()-- @button("仅骨架", AnimationAction::UnbindModel)-- @bind_status()]
            ]
        ]
    }
}


fn curve_footer() -> impl Scene {
    bsn! {
        AnimationChannelFooter SceneEditorPresetWorkspaceScroll ScrollPosition::default() feathrise_editor_ui::EditorScrollArea RelativeCursorPosition::default()
        // 停靠区缩短时让曲线区先收缩，保证轨道和底部操作栏留在面板内。
        Node { width: percent(100), min_width: px(0), height: px(52), min_height: px(0),
            flex_shrink: 1.0, overflow: Overflow::scroll_y(), flex_direction: FlexDirection::Column }
        Children [
            AnimationWriteControls @wrap_row() Node { width: percent(100), flex_shrink: 0.0 }
            Children [
                @label("", AnimationLabel::Interpolation)--
                @button("LINEAR", AnimationAction::CycleInterpolation)--
                @super::curve_editor::tools()--
                @label("", AnimationLabel::Channel)--
                @numeric_slot(AnimationNumericField::Frame)--
                @numeric_slot(AnimationNumericField::Value(0))--
                @numeric_slot(AnimationNumericField::Value(1))--
                @numeric_slot(AnimationNumericField::Value(2))--
                ~{AnimationWriteControls::MorphValues} @wrap_row()
                Children [@button("上一个", AnimationAction::PreviousMorphTarget)--
                    @label("", AnimationLabel::MorphTarget)--
                    @button("下一个", AnimationAction::NextMorphTarget)--
                    @numeric_slot(AnimationNumericField::MorphWeight)]--
                ~{AnimationWriteControls::MorphTrack} MorphTrackTarget::default() @button("添加形态键轨道", AnimationAction::CreateMorphTrack)--
                @label("", AnimationLabel::Hint) Node { margin: UiRect::left(Val::Auto) } TextColor(timeline::MUTED)
            ]--
            AnimationWriteControls @super::curve_editor::panel()--
            ~{AnimationLabel::Status} Text("") ~{FocusPolicy::Pass}
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_HINT) }
            TextColor(colors::TEXT_MUTED) TextLayout { linebreak: bevy::text::LineBreak::AnyCharacter }
            Node { width: percent(100), min_width: px(0), flex_shrink: 0.0 }
        ]
    }
}

/// 不接受来自文档的工具行或底栏。标签与侧栏移动同一个完整面板。
pub fn panel() -> impl Scene {
    bsn! { AnimationPanel @timeline::panel::panel(Host::Animation, clip_header(), clip_tools(), curve_footer()) }
}

/// 数值框只在固定槽位首次出现时挂载；切动作、翻页和撤销保留控件实体。
pub(super) fn setup_numeric_inputs(
    mut commands: Commands,
    slots: Query<(Entity, &AnimationNumericSlot), Added<AnimationNumericSlot>>,
    assets: Res<AssetServer>,
) {
    for (slot, marker) in &slots {
        let field = marker.0;
        let (label, step, minimum, maximum, decimals) = match field {
            AnimationNumericField::Range(ClipFrameField::Frame) => ("当前帧", 1.0, 0.0, f32::MAX / 2.0, 0),
            AnimationNumericField::Range(ClipFrameField::EndFrame) => ("结束帧", 1.0, 1.0, f32::MAX / 2.0, 0),
            AnimationNumericField::Frame => ("帧", 1.0, 0.0, f32::MAX / 2.0, 3),
            AnimationNumericField::Value(axis) => (
                ["X", "Y", "Z", "W"][axis],
                0.001,
                -1_000_000.0,
                1_000_000.0,
                5,
            ),
            AnimationNumericField::MorphWeight => ("权重", 0.001, f32::MIN, f32::MAX, 5),
        };
        let spec = NumericInputSpec::f32(decimals)
            .with_step_buttons(false)
            .with_live_update(false)
            .with_replace_on_first_key(matches!(field, AnimationNumericField::Range(_) | AnimationNumericField::MorphWeight))
            .with_min(NumericValue::F32(minimum))
            .with_max(NumericValue::F32(maximum));
        let options = NumericScrubFieldOptions::new(
            label,
            "",
            NumericValue::F32(0.0),
            spec,
            NumericInputScrubConfig::linear(step, step, minimum, maximum, 1.0),
        )
        .with_style(NumericScrubFieldStyle {
            width: 110.0,
            height: 26.0,
            ..default()
        });
        let font: Handle<Font> = feathrise_editor_core::editor_font(&assets, FONT_PATH);
        commands.entity(slot).with_children(|parent| {
            let root = spawn_localized_numeric_scrub_field(
                parent,
                AnimationNumericInput { field, binding: 0 },
                font,
                options,
            );
            if let AnimationNumericField::Range(range) = field {
                parent.commands().entity(root).insert(range);
            } else if let AnimationNumericField::Value(axis) = field {
                // 颜色与变换共用三个输入，复用已有的标签实体，只改变分量名。
                parent.commands().queue(move |world: &mut World| {
                    use feathrise_editor_ui::localization::LocalizedText;
                    if let Some(child) = world.get::<Children>(root)
                        .and_then(|children| children.iter().find(|&child| world.get::<LocalizedText>(child).is_some()))
                    {
                        world.entity_mut(child).remove::<LocalizedText>().insert(AnimationLabel::Axis(axis));
                    }
                });
            }
            parent
                .commands()
                .entity(root)
                .entry::<Node>()
                .and_modify(|mut node| {
                    node.width = percent(100);
                    node.min_width = px(0);
                    node.max_width = percent(100);
                });
        });
    }
}
