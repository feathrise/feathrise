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
    let wraps = clip_summary || matches!(kind, AnimationLabel::MorphTarget | AnimationLabel::QualitySummary);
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
    // 姿势行和插值组与帧框共享宽度。保留按钮行高和完整文字，避免还原按钮单独换行挤掉一条轨道。
    let padding = match action {
        AnimationAction::InsertPose | AnimationAction::ToggleSkeletonTools | AnimationAction::ResetPose
            | AnimationAction::CycleInterpolation => 2,
        _ => 6,
    };
    bsn! { InteractionButton ~{AnimationButton { action, binding: 0 }}
        Node { height: px(timeline::CONTROL_HEIGHT), padding: UiRect::horizontal(px(padding)), flex_shrink: 0.0,
            align_items: AlignItems::Center, justify_content: JustifyContent::Center,
            border: px(1), border_radius: BorderRadius::all(px(2)) }
        BackgroundColor(colors::SLOT_BG) BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [@label(text, AnimationLabel::Button(action))]
    }
}

fn step_button(action: AnimationAction, kind: Icon, hint: &'static str) -> impl Scene {
    bsn! { InteractionButton ~{AnimationButton { action, binding: 0 }} ~{IconHint(hint)}
        ~{timeline::control_node(Host::Animation, true)}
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
    let width = if matches!(field, AnimationNumericField::Range(_)) { 88 } else { 90 };
    bsn! { ~{AnimationNumericSlot(field)}
        Node { min_width: px(width), height: px(timeline::CONTROL_HEIGHT), flex_grow: 1.0, flex_basis: px(width) }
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
            align_items: AlignItems::Center, column_gap: px(3), row_gap: px(3), flex_wrap: FlexWrap::Wrap }
        Children [
            // 保留一行片段名以及中英文的动作管理按钮；右侧编辑、帮助和关闭仍按原尺寸显示。
            Node { min_width: px(198), flex_basis: px(0), flex_grow: 1.0, column_gap: px(3), align_items: AlignItems::Center }
            Children [
            ~{InlinePropertyHost(PropertySection::Clips)}
            Node { min_width: px(0), max_width: px(160), height: px(timeline::CONTROL_HEIGHT), flex_grow: 1.0, flex_basis: px(0), overflow: Overflow::clip() }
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
            Node { min_width: px(134), flex_basis: px(0), flex_grow: 1.0, justify_content: JustifyContent::FlexEnd,
                align_items: AlignItems::Center, column_gap: px(2) }
            Children [
            super::docking::ClipEditHost Node { width: px(88), height: px(timeline::CONTROL_HEIGHT) }--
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

/// 只让上下工具区分别滚动。标题和轨道留在原位，换行后的按钮保持完整命中高度。
fn controls_scroll() -> impl Scene {
    bsn! {
        SceneEditorPresetWorkspaceScroll ScrollPosition::default() feathrise_editor_ui::EditorScrollArea RelativeCursorPosition::default()
        Node { width: percent(100), min_width: px(0), min_height: px(0), flex_shrink: 1.0,
            overflow: Overflow::scroll_y(), flex_direction: FlexDirection::Column }
    }
}

/// 两种文档只提供数据。节点、姿势、播放区间和动作导航始终属于这一行。
fn clip_tools() -> impl Scene {
    bsn! {
        ~{AnimationWriteControls::SourceTools} @controls_scroll() Node { min_height: px(timeline::CONTROL_HEIGHT) }
        Children [
            @wrap_row() Node { width: percent(100), column_gap: px(2), flex_shrink: 0.0 }
            Children [
                // 名称自带节点或骨骼类型，不再统一画骨骼图标。两枚导航键固定，长名称只取行内余量。
                @property_home(PropertySection::Pose) Node { flex_basis: px(116), flex_grow: 1.0, max_width: px(230) }
                Children [
                    ~{PropertySection::Pose} @wrap_row() Node { width: percent(100), column_gap: px(2), flex_wrap: FlexWrap::NoWrap }
                    Children [
                        Node { flex_grow: 1.0, flex_basis: px(0), min_width: px(0), overflow: Overflow::clip_x() }
                        Children [@label("", AnimationLabel::Bone)]--
                        @step_button(AnimationAction::PreviousBone, Icon::Up, "上一节点")--
                        @step_button(AnimationAction::NextBone, Icon::Down, "下一节点")]
                ]--
                AnimationWriteControls ~{feathrise_editor_ui::EditorChecked(false)} InteractionButton
                ~{AnimationButton { action: AnimationAction::ToggleAutoKey, binding: 0 }}
                ~{timeline::control_node(Host::Animation, false)} Node { column_gap: px(3), padding: UiRect::horizontal(px(2)) }
                BackgroundColor(timeline::CONTROL_BG) BorderColor::all(timeline::GRID)
                Children [@feathrise_editor_ui::check_indicator()-- @label("", AnimationLabel::Button(AnimationAction::ToggleAutoKey))]--
                AnimationWriteControls @button("插入姿势", AnimationAction::InsertPose)--
                ~{AnimationWriteControls::Skeleton} @button("骨架工具", AnimationAction::ToggleSkeletonTools)--
                @numeric_slot(AnimationNumericField::Range(ClipFrameField::Frame))--
                @numeric_slot(AnimationNumericField::Range(ClipFrameField::EndFrame))--
                ClipNavigation @wrap_row() Node { flex_shrink: 0.0, column_gap: px(2) }
                Children [@label("", AnimationLabel::ClipSummary) Node { min_width: px(72) }--
                    @step_button(AnimationAction::PreviousClip, Icon::PreviousFrame, "前动作")--
                    @step_button(AnimationAction::NextClip, Icon::NextFrame, "后动作")]--
                ~{AnimationWriteControls::History} @button("还原姿势", AnimationAction::ResetPose)
            ]--
            // 高级工具按需展开。默认停靠时为整组变换通道保留五行，所有控件仍按自然宽度换行。
            ~{AnimationWriteControls::SkeletonTools} @wrap_row() Node { display: Display::None, width: percent(100), flex_shrink: 0.0 }
            Children [
                @button("末端 IK", AnimationAction::ToggleIk)--
                @button("锁脚起点", AnimationAction::LockFoot)--
                ~{AnimationWriteControls::AutoFootLock} @wrap_row()
                Children [
                    @numeric_slot(AnimationNumericField::FootStride) Node { min_width: px(178), max_width: px(206) }--
                    @button("自动锁脚", AnimationAction::AutoFootLock)
                ]--
                @button("镜像插帧", AnimationAction::MirrorPose)--
                @button("姿势库", AnimationAction::TogglePoseLibrary)--
                @button("运动轨迹", AnimationAction::ToggleMotionPath)--
                @button("洋葱皮", AnimationAction::ToggleOnion)--
                @numeric_slot(AnimationNumericField::OnionStep) Node { max_width: px(118) }--
                @button("旋转限制", AnimationAction::ToggleJointLimit)--
                @rig_button(RigAction::Toggle)
            ]--
            @rig_tools()--
            ~{AnimationWriteControls::JointLimit} @wrap_row() Node { display: Display::None, width: percent(100), flex_shrink: 0.0 }
            Children [
                @button("绕 X 轴", AnimationAction::Hinge(0))--
                @button("绕 Y 轴", AnimationAction::Hinge(1))--
                @button("绕 Z 轴", AnimationAction::Hinge(2))--
                @numeric_slot(AnimationNumericField::MinAngle) Node { max_width: px(146) }--
                @numeric_slot(AnimationNumericField::MaxAngle) Node { max_width: px(146) }--
                @button("限制插帧", AnimationAction::KeyJointLimit)--
                @button("解除限制", AnimationAction::ClearJointLimit)
            ]--
            ~{AnimationWriteControls::PoseLibrary} @wrap_row() Node { display: Display::None, width: percent(100), flex_shrink: 0.0 }
            Children [
                @button("复制姿势", AnimationAction::Library(LibraryAction::Copy))--
                @button("粘贴插帧", AnimationAction::Library(LibraryAction::Paste))--
                @step_button(AnimationAction::Library(LibraryAction::Previous), Icon::Up, "上个姿势")--
                @label("", AnimationLabel::PoseSummary) Node { flex_grow: 1.0, flex_basis: px(126), overflow: Overflow::clip() }--
                @step_button(AnimationAction::Library(LibraryAction::Next), Icon::Down, "下个姿势")--
                @button("应用插帧", AnimationAction::Library(LibraryAction::Apply))--
                @super::clip_management::field(super::clip_management::Field::PoseName)--
                @button("另存姿势", AnimationAction::Library(LibraryAction::Save))--
                @button("改名", AnimationAction::Library(LibraryAction::Rename))--
                @button("删除姿势", AnimationAction::Library(LibraryAction::Delete))--
                @button("刷新", AnimationAction::Library(LibraryAction::Refresh))
            ]--
            @property_home(PropertySection::Binding) Node { flex_shrink: 0.0 }
            Children [
                ~{PropertySection::Binding} BindModelHome @wrap_row()
                Children [@bind_button()-- @button("仅骨架", AnimationAction::UnbindModel)-- @bind_status()]
            ]
        ]
    }
}

fn rig_button(action: RigAction) -> impl Scene {
    bsn! { ~{AnimationWriteControls::RigButton(action)} @button("", AnimationAction::Rig(action)) }
}

fn rig_value(field: RigField) -> impl Scene {
    bsn! { @numeric_slot(AnimationNumericField::Rig(field)) Node { max_width: px(138) } }
}

/// 控制器和约束复用动作面板的输入、按钮与焦点。只有当前约束类型需要的参数参与排版。
fn rig_tools() -> impl Scene {
    bsn! {
        ~{AnimationWriteControls::RigPanel} @wrap_row() Node { display: Display::None, width: percent(100), flex_shrink: 0.0 }
        Children [
            @rig_button(RigAction::Colliders)--
            ~{AnimationWriteControls::RigButton(RigAction::Controller)}
            @super::clip_management::field(super::clip_management::Field::ControllerName)--
            @rig_button(RigAction::Controller)--
            @step_button(AnimationAction::Rig(RigAction::Previous), Icon::Up, "上一个")--
            @label("", AnimationLabel::RigSummary) Node { flex_grow: 1.0, flex_basis: px(205), overflow: Overflow::clip() }--
            @step_button(AnimationAction::Rig(RigAction::Next), Icon::Down, "下一个")--
            @rig_button(RigAction::SetNode)--
            @rig_button(RigAction::SetTarget)--
            @rig_button(RigAction::ClearEnd)--
            @rig_value(RigField::Radius)--
            @rig_button(RigAction::SetPole)--
            @rig_button(RigAction::ClearPole)--
            @rig_button(RigAction::Kind)--
            @rig_button(RigAction::Enabled)--
            @rig_button(RigAction::Translation)--
            @rig_button(RigAction::Rotation)--
            @rig_button(RigAction::Scale)--
            @rig_button(RigAction::Axis)--
            @rig_value(RigField::Length)--
            @rig_value(RigField::Stiffness)--
            @rig_value(RigField::Damping)--
            @rig_value(RigField::Weight)--
            @rig_button(RigAction::Add)--
            @rig_button(RigAction::Apply)--
            @rig_button(RigAction::Reset)--
            @rig_button(RigAction::Remove)--
            @rig_button(RigAction::Bake)
        ]
    }
}

fn key_fields() -> impl Scene {
    // 中间组接收翻页、剪贴板与缩放按钮之间的余量，帧号参与首轮测宽，避免单独掉到下一行。
    bsn! { AnimationWriteControls @wrap_row() Node { flex_grow: 1.0, flex_shrink: 0.0, column_gap: px(2) }
        Children [
            @label("", AnimationLabel::Interpolation)--
            @button("LINEAR", AnimationAction::CycleInterpolation)--
            @super::curve_editor::tools()--
            // 变换在属性栏输入，这里只移动所选关键帧。
            @numeric_slot(AnimationNumericField::Frame) Node { width: px(100), flex_basis: Val::Auto, flex_grow: 0.0 }
        ]
    }
}

fn mix_button(action: MixAction) -> impl Scene {
    button("", AnimationAction::Mix(action))
}

fn mix_value(field: MixField) -> impl Scene {
    bsn! { @numeric_slot(AnimationNumericField::Mix(field)) Node { max_width: px(140) } }
}

/// 固定控件池仅编辑当前层。任意数量的层都借用原时间轴和视口，不为每个片段复制面板。
fn mix_panel() -> impl Scene {
    use MixAction::*;
    bsn! {
        ~{AnimationWriteControls::MixPanel} @wrap_row()
        Node { display: Display::None, width: percent(100), flex_shrink: 0. }
        Children [
            @mix_button(Add)-- @mix_button(Preview)-- @mix_button(Bake)-- @mix_button(Close)--
            @mix_button(Previous)-- @mix_button(Next)--
            @label("", AnimationLabel::MixSummary) Node { flex_basis: px(200), flex_grow: 1. }--
            @mix_button(PreviousSource)-- @mix_button(NextSource)--
            @mix_button(Remove)-- @mix_button(Raise)-- @mix_button(Lower)--
            @mix_button(Mask)-- @mix_button(Invert)-- @mix_button(FullBody)-- @mix_button(Loop)--
            @mix_value(MixField::Start)-- @mix_value(MixField::Duration)--
            @mix_value(MixField::InPoint)-- @mix_value(MixField::OutPoint)--
            @mix_value(MixField::Speed)-- @mix_value(MixField::Weight)--
            @mix_value(MixField::FadeIn)-- @mix_value(MixField::FadeOut)
        ]
    }
}

/// 复用固定的底栏控件。只读出当前一项，大报告不按骨骼或关键帧生成 UI 实体。
fn quality_panel() -> impl Scene {
    use QualityAction::*;
    let action = |op| button("", AnimationAction::Quality(op));
    bsn! {
        ~{AnimationWriteControls::QualityPanel} @wrap_row()
        Node { display: Display::None, width: percent(100), flex_shrink: 0. }
        Children [
            @action(Previous)-- @action(Next)--
            @label("", AnimationLabel::QualitySummary) Node { flex_basis: px(280), flex_grow: 1. }--
            @action(Locate)-- @action(Preview)-- @action(Confirm)-- @action(Cancel)-- @action(Close)
        ]
    }
}

fn curve_footer() -> impl Scene {
    bsn! {
        @controls_scroll()
        Children [
            @quality_panel()--
            @mix_panel()--
            @timeline::panel::operations(key_fields())--
            AnimationWriteControls @wrap_row() Node { width: percent(100), flex_shrink: 0.0 }
            Children [
                @numeric_slot(AnimationNumericField::Color(0))--
                @numeric_slot(AnimationNumericField::Color(1))--
                @numeric_slot(AnimationNumericField::Color(2))--
                @numeric_slot(AnimationNumericField::Roughness) Node { max_width: px(150) }--
                ~{AnimationWriteControls::MorphValues} @wrap_row()
                Children [@button("上一个", AnimationAction::PreviousMorphTarget)--
                    @label("", AnimationLabel::MorphTarget)--
                    @button("下一个", AnimationAction::NextMorphTarget)--
                    @numeric_slot(AnimationNumericField::MorphWeight)]--
                ~{AnimationWriteControls::MorphTrack} MorphTrackTarget::default() @button("添加形态键轨道", AnimationAction::CreateMorphTrack)
            ]--
            AnimationWriteControls @super::curve_editor::panel()--
            // 状态文字按实际宽度换行。只把排版后的行高计入底栏，避免零宽测量时的逐字高度撑出空白滚动区。
            Node { width: percent(100), min_width: px(0), flex_shrink: 0.0, column_gap: px(4), overflow: Overflow::clip_y() }
            Children [
                ~{AnimationLabel::Status} Text("") ~{FocusPolicy::Pass}
                TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_HINT) }
                TextColor(colors::TEXT_MUTED) TextLayout { linebreak: bevy::text::LineBreak::AnyCharacter }
                Node { min_width: px(0), flex_grow: 1.0, flex_basis: px(0) }--
                AnimationWriteControls @label("", AnimationLabel::Hint) Node { max_width: percent(45) } TextColor(timeline::MUTED)
            ]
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
            AnimationNumericField::Frame => ("关键帧", 1.0, 0.0, f32::MAX / 2.0, 3),
            AnimationNumericField::Color(axis) => (["R", "G", "B"][axis], 0.001, 0.0, 1.0, 5),
            AnimationNumericField::Roughness => ("粗糙度", 0.001, 0.0, 1.0, 5),
            AnimationNumericField::MorphWeight => ("权重", 0.001, f32::MIN, f32::MAX, 5),
            AnimationNumericField::OnionStep => ("间隔帧", 1.0, 1.0, u32::MAX as f32, 0),
            AnimationNumericField::FootStride => ("步幅 米/步（0 实测）", 0.01, 0.0, f32::MAX, 3),
            AnimationNumericField::MinAngle => ("最小角°", 1.0, -180.0, 180.0, 2),
            AnimationNumericField::MaxAngle => ("最大角°", 1.0, -180.0, 180.0, 2),
            AnimationNumericField::Rig(field) => field.spec(),
            AnimationNumericField::Mix(field) => field.spec(),
        };
        let spec = NumericInputSpec::f32(decimals)
            .with_step_buttons(false)
            .with_live_update(false)
            // 时间轴各数值框首键覆盖当前值，避免把新小数接在已有小数之后。
            .with_replace_on_first_key(true)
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
            height: timeline::CONTROL_HEIGHT,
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
