//! 连续动作表与姿势工具栏：通道树复用固定控件池，不截断关键帧数据。

use feathrise_editor_ui::InteractionButton;
use super::{components::*, docking::{
    BindModelButton, BindModelHome, BindModelStatus, ClipCreateButton, ClipEditButton, InlinePropertyHost, PropertySection,
}};
use feathrise_editor_core::{FONT_PATH, SceneEditorPresetWorkspaceScroll};
use feathrise_editor_ui::{animation_timeline as timeline, colors};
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
    bsn! { ~{kind} Text(text) ~{FocusPolicy::Pass}
        TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_CONTROL) }
        TextColor(colors::TEXT_PRIMARY) ~{layout}
        Node { width, min_width: px(0), max_width, overflow: Overflow::clip_x() }
    }
}

fn button(text: &str, action: AnimationAction) -> impl Scene {
    bsn! { InteractionButton ~{AnimationButton { action, binding: 0 }}
        Node { height: px(26), padding: UiRect::horizontal(px(6)), flex_shrink: 0.0,
            align_items: AlignItems::Center, justify_content: JustifyContent::Center,
            border: px(1), border_radius: BorderRadius::all(px(2)) }
        BackgroundColor(colors::SLOT_BG) BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [@label(text, AnimationLabel::Button(action))]
    }
}

fn bind_button() -> impl Scene {
    bsn! { BindModelButton AnimationDirectSourceControls @button("绑定所选模型", AnimationAction::BindSelectedModel) }
}

fn bind_status() -> impl Scene {
    bsn! { BindModelStatus @label("", AnimationLabel::Model) }
}

/// 姿势编辑为公共对象工具绑定当前动画会话，树、时间轴或视口选中的节点均走同一操作。
pub fn pose_toolbar() -> impl Scene {
    use feathrise_editor_core::viewport::ViewportMode;
    let rail = feathrise_editor_ui::viewport_tools::rail(|mode| {
        let action = match mode {
            ViewportMode::Select => AnimationAction::SelectPose,
            ViewportMode::Move => AnimationAction::MovePose,
            ViewportMode::Rotate => AnimationAction::RotatePose,
            ViewportMode::Scale => AnimationAction::ScalePose,
            _ => return None,
        };
        Some(Box::new(bsn! { ~{AnimationButton { action, binding: 0 }} }))
    });
    bsn! { @rail AnimationPoseToolbar }
}

fn numeric_slot(field: AnimationNumericField) -> impl Scene {
    bsn! { ~{AnimationNumericSlot(field)}
        Node { width: px(110), min_width: px(90), height: px(26), flex_grow: 1.0, flex_basis: px(90) }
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
            ClipEditButton @button("编辑动画", AnimationAction::ToggleEditing)]
    }
}

fn property_home(section: PropertySection) -> impl Scene {
    bsn! { ~{InlinePropertyHost(section)} @wrap_row() }
}

pub(super) fn clip_columns(properties: bool) -> Vec<RepeatedGridTrack> {
    if properties { vec![RepeatedGridTrack::flex(1, 1.)] }
    else { vec![RepeatedGridTrack::flex(2, 1.), RepeatedGridTrack::max_content(1)] }
}

fn clip_header() -> impl Scene {
    let scroll = bsn! {
        SceneEditorPresetWorkspaceScroll ScrollPosition::default() RelativeCursorPosition::default()
        Node { width: percent(100), min_width: px(0), min_height: px(26), max_height: px(112),
            flex_direction: FlexDirection::Column, overflow: Overflow::scroll_y() }
        Children [ Node { width: percent(100), min_width: px(0), flex_shrink: 0.0, align_items: AlignItems::Center,
            column_gap: px(3), row_gap: px(3), flex_wrap: FlexWrap::Wrap, padding: UiRect::right(px(22)) }
        Children [
            ~{InlinePropertyHost(PropertySection::Clips)} Node { width: percent(100), min_width: px(0) }
            Children [
                // 时间轴让片段信息与切换按钮共行，侧栏借出时恢复整栏标题。长名称可换行。
                ~{PropertySection::Clips}
                Node { display: Display::Grid, width: percent(100), min_width: px(0), align_items: AlignItems::Center,
                    grid_template_columns: clip_columns(false), row_gap: px(3), column_gap: px(6) }
                Children [
                    @label("动作", AnimationLabel::Clip)--
                    @label("", AnimationLabel::ClipParameters)--
                    AnimationDirectSourceControls @wrap_row()
                    Children [@button("前动作", AnimationAction::PreviousClip)--
                        @button("后动作", AnimationAction::NextClip)]
                ]
            ]
        --
            @super::clip_management::scene()
        --
            ~{AnimationWriteControls::History} @wrap_row()
            Children [@button("重载动作", AnimationAction::Reload)]
        --
            AnimationWriteControls
            @feathrise_editor_ui::context_help::help_button("动画编辑", "选中骨骼后，按 G 移动、R 旋转或 S 缩放，拖动视口中的手柄调整姿势。拖中心圆向外等比放大，向内等比缩小。自动插帧在松开时记录，关闭后可继续摆姿势，再点击插入或还原。通道树中，点箭头展开或折叠，点骨骼名选骨，点轨道名选中该骨骼的对应属性。滚轮纵向滚动通道，Ctrl+滚轮缩放时间轴，中键或Shift滚轮平移，适配可恢复完整时长。空白拖动框选，Ctrl增减选区，拖菱形整组移动。悬停时间轴可用Delete、Ctrl+C/V/Z、空格，Esc取消拖动。保存、撤销和重做使用全局工具栏及其快捷键。旋转数值为XYZ角度，左键单击精确输入。密集关键帧显示为窄条，放大后可逐键选择。中央动画标签保持打开，在资产列表选择同骨架角色GLB后绑定，保存写入当前动画GLB。外置GLTF只读。", FONT_PATH)
        ]]
    };
    bsn! {
        Node { width: percent(100), min_width: px(0), align_items: AlignItems::Start, column_gap: px(4) }
        Children [
            @scroll Node { width: Val::Auto, flex_grow: 1.0, flex_basis: px(0) }
        --
            AnimationTimelineClose InteractionButton
            ~{AnimationButton { action: AnimationAction::CloseTimeline, binding: 0 }}
            ~{timeline::control_node(true)}
            BackgroundColor(timeline::CONTROL_BG) BorderColor::all(timeline::GRID)
            Children [@timeline::icons::icon(timeline::icons::Icon::Close, timeline::TEXT)]
        ]
    }
}

fn rig_tools() -> impl Scene {
    bsn! {
        Node { width: percent(100), min_width: px(0), flex_direction: FlexDirection::Column }
        Children [
            Node { width: percent(100), min_width: px(0), column_gap: px(3), row_gap: px(3), flex_wrap: FlexWrap::Wrap, align_items: AlignItems::Center }
            Children [
                @property_home(PropertySection::Pose)
                Children [
                    ~{PropertySection::Pose} @wrap_row()
                    Children [@label("", AnimationLabel::Bone)-- @button("上骨骼", AnimationAction::PreviousBone)--
                        @button("下骨骼", AnimationAction::NextBone)--
                        AnimationWriteControls @button("还原姿势", AnimationAction::ResetPose)]
                ]
            --
                AnimationWriteControls @button("自动插帧", AnimationAction::ToggleAutoKey)--
                AnimationWriteControls @button("插入姿势", AnimationAction::InsertPose)
            ]
        --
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
            ~{AnimationWriteControls::MorphValues}
            Node { width: percent(100), min_width: px(0), column_gap: px(3), row_gap: px(3),
                flex_wrap: FlexWrap::Wrap, flex_shrink: 0.0, align_items: AlignItems::Center }
            Children [@button("上一个", AnimationAction::PreviousMorphTarget)--
                @label("", AnimationLabel::MorphTarget)--
                @button("下一个", AnimationAction::NextMorphTarget)--
                @numeric_slot(AnimationNumericField::MorphWeight)]
        --
            @wrap_row()
            Children [
                ~{AnimationWriteControls::MorphTrack} MorphTrackTarget::default() @button("添加形态键轨道", AnimationAction::CreateMorphTrack)--
                AnimationWriteControls @button("LINEAR", AnimationAction::CycleInterpolation)]
        --
            AnimationWriteControls @super::curve_editor::panel()
        --
            AnimationWriteControls @label("", AnimationLabel::Hint)
        --
            AnimationWriteControls
            Node { width: percent(100), min_width: px(0), column_gap: px(3), row_gap: px(3), flex_wrap: FlexWrap::Wrap, flex_shrink: 0.0 }
            Children [@numeric_slot(AnimationNumericField::Frame)-- @numeric_slot(AnimationNumericField::Value(0))--
                @numeric_slot(AnimationNumericField::Value(1))-- @numeric_slot(AnimationNumericField::Value(2))]
        --
            ~{AnimationLabel::Status} Text("") ~{FocusPolicy::Pass}
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_HINT) }
            TextColor(colors::TEXT_MUTED) TextLayout { linebreak: bevy::text::LineBreak::AnyCharacter }
            Node { width: percent(100), min_width: px(0), flex_shrink: 0.0 }
        ]
    }
}

/// 独立标签与侧栏移动同一面板实例，动作特有的片段、姿势和曲线控件随工作区挂载。
pub fn panel() -> impl Scene {
    use timeline::panel::{self, Host};
    bsn! { AnimationPanel @panel::panel(Host::Glb, clip_header(), rig_tools(), curve_footer()) }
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
            AnimationNumericField::Frame => ("帧", 1.0, 0.0, 10_000_000.0, 3),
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
            .with_replace_on_first_key(field == AnimationNumericField::MorphWeight)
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
