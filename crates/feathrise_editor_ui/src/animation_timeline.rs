//! 角色和场景共用时间轴绘制与鼠标换算。片段、选区和写入由各作者域持有。

use bevy::{prelude::*, text::FontSourceTemplate, ui::{FocusPolicy, RelativeCursorPosition}};
use feathrise_editor_core::animation_timeline::{DEFAULT_DOCK_HEIGHT, ROW_HEIGHT, SPLITTER_HEIGHT};
use crate::{InteractionButton, UiInteraction, colors, localization::EditorLocale, metrics};

mod dock_input;
pub mod icons;
pub mod panel;
mod resources;
mod view_input;
pub use dock_input::TimelineDockInputPlugin;
pub use resources::TimelineDockPointer;
pub use view_input::{TimelineViewInput, TimelineViewInputSet};

/// 宿主只发布当前呈现内容的身份和可用高度，不再各自实现鼠标拖动。
#[derive(Component, Clone, Copy, Default)]
pub struct DockTarget {
    pub owner: Option<u64>,
    pub revision: u64,
    pub available: f32,
    pub can_start: bool,
}

pub const KEY_SLOTS: usize = 64;
const TICK_WIDTH: f32 = 34.0;
const KEY_WIDTH: f32 = 14.0;
const TICKS: [usize; 5] = [0, 2, 4, 6, 8];
/// 动画工具行与数值框共用命中高度，图标仍按原尺寸绘制。
pub const CONTROL_HEIGHT: f32 = 24.0;

const fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color::srgb(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0)
}

// 时间轴由两种工作台共用。轨道、播放头与关键帧采用同一套确认稿颜色。
const PANEL_BG: Color = rgb(36, 36, 36);
const RULER_BG: Color = rgb(32, 32, 32);
pub const SELECTED: Color = rgb(55, 73, 84);
const PRESSED: Color = rgb(64, 84, 96);
const DISABLED_BG: Color = rgb(43, 43, 43);
const DISABLED_TEXT: Color = rgb(150, 150, 151);
pub const CONTROL_BG: Color = rgb(48, 49, 49);
pub const GRID: Color = rgb(65, 66, 67);
pub const TEXT: Color = rgb(226, 227, 228);
pub const MUTED: Color = rgb(180, 181, 183);
pub const ACCENT: Color = rgb(226, 183, 114);

/// 两种作者工作台使用同一套分组符号。缩进由通道名称列的布局控制。
pub fn disclosure_text(expanded: bool) -> &'static str {
    // 使用编辑器字体已经覆盖的三角字符，窄体三角在部分字库中会显示缺字方框。
    if expanded { "▼" } else { "▶" }
}

/// 轨道、当前通道与插键提示从同一条属性路径取名，文档只传目标和实际通道。
pub fn channel_caption(path: &str, locale: EditorLocale) -> &str {
    locale.text(match path {
        "translation" => "animation.channel.position",
        "rotation" => "animation.channel.rotation",
        "scale" => "animation.channel.scale",
        "weights" => "label.morph-target",
        "baseColorFactor" => "animation.channel.color",
        "roughnessFactor" => "animation.channel.roughness",
        _ => return path,
    })
}

/// 通道树保留全名，节点导航与帧尺略去命名空间，给左右骨骼的区别留出空间。
pub fn short_node_name(name: &str) -> &str {
    name.rsplit_once(':').filter(|(_, tail)| !tail.is_empty()).map_or(name, |(_, tail)| tail)
}

pub fn active_channel_labels<'a>(
    target: &str, paths: impl IntoIterator<Item = &'a str>, locale: EditorLocale,
) -> Option<(String, String)> {
    let mut paths = paths.into_iter().peekable();
    let first = paths.next()?;
    let mut channels = channel_caption(first, locale).to_owned();
    let insert = if paths.peek().is_some() {
        for path in paths {
            channels.push_str(if locale == EditorLocale::Chinese { "、" } else { ", " });
            channels.push_str(channel_caption(path, locale));
        }
        locale.text("label.insert-keyframe").into()
    } else {
        // 形态键轨道插入的是权重关键帧，不能让按钮看起来像新建形态键。
        let value = if first == "weights" { locale.text("label.morph-weight") } else { &channels };
        locale.format("animation.channel.insert", &[("channel", value.into())])
    };
    // 帧尺左侧优先显示将要写入的通道，长对象名不能盖住插键的实际目标。
    let target = short_node_name(target);
    Some((format!("{channels} / {target}"), insert))
}

pub fn control_node(host: panel::Host, icon: bool) -> Node {
    let size = if host == panel::Host::Animation { CONTROL_HEIGHT } else { 27.0 };
    Node {
        height: px(size), width: if icon { px(size) } else { Val::Auto },
        padding: UiRect::horizontal(px(if icon { 0 } else { 6 })),
        flex_shrink: 0.0, align_items: AlignItems::Center, justify_content: JustifyContent::Center,
        border: UiRect::all(px(1)), border_radius: BorderRadius::all(px(3)),
        ..default()
    }
}

pub fn control_background(enabled: bool, interaction: UiInteraction, selected: bool) -> Color {
    match (enabled, interaction, selected) {
        (false, _, _) => DISABLED_BG,
        (true, UiInteraction::Pressed, _) => PRESSED,
        (true, UiInteraction::Hovered, _) | (true, _, true) => SELECTED,
        _ => CONTROL_BG,
    }
}

// 动画及演出使用同一停靠布局。公共标记供输入系统与验收定位。
#[derive(Component, Clone, Copy, Default)]
pub struct Dock;
#[derive(Component, Clone, Copy, Default)]
pub struct DockSplitter;
#[derive(Component, Clone, Copy, Default)]
pub struct DockBody;
#[derive(Component, Clone, Copy, Default)]
pub struct Ruler;
#[derive(Component, Clone, Copy, Default)]
pub struct TimelineGrid;
#[derive(Component, Clone, Copy)]
pub struct TimelineGuide {
    /// 帧尺和轨道的分隔线使用同一刻度序号。播放头没有刻度序号。
    pub index: Option<usize>,
}
#[derive(Component, Clone, Copy, Default)]
pub struct ChannelRow;
#[derive(Component, Clone, Copy, Default)]
pub struct ChannelCaption;
#[derive(Component, Clone, Copy, Default)]
pub struct ChannelDisclosure;
#[derive(Component, Clone, Copy, Default)]
pub struct ChannelName;
#[derive(Component, Clone, Copy, Default)]
pub struct Channels;
#[derive(Component, Clone, Copy, Default)]
pub struct ChannelContent;
#[derive(Component, Clone, Copy, Default)]
pub struct ChannelRows;
/// 标识同一时间轴的轨道范围，面板停靠到中央或侧栏时仍保持配对。
#[derive(Component, Clone, Copy, Default)]
pub struct TimelineViewRoot;
#[derive(Component, Clone, Copy, Default)]
pub struct TimelineLane;

/// 调整高度只改变下方宿主，视口继续占据父容器的剩余空间。
pub fn dock() -> impl Scene {
    bsn! { Dock
        Node { display: Display::None, width: percent(100), min_width: px(0), min_height: px(0),
            height: px(DEFAULT_DOCK_HEIGHT), flex_shrink: 0.0, flex_direction: FlexDirection::Column }
        BackgroundColor(colors::PANEL_BG_SECTION)
    }
}

pub fn dock_splitter() -> impl Scene {
    bsn! { DockSplitter DockTarget::default() InteractionButton
        Node { width: percent(100), height: px(SPLITTER_HEIGHT), flex_shrink: 0.0,
            align_items: AlignItems::Center, justify_content: JustifyContent::Center }
        BackgroundColor(colors::PANEL_BG_STRONG)
        Children [~{FocusPolicy::Pass} ~{bevy::picking::Pickable::IGNORE}
            Node { width: px(36), height: px(2), border_radius: BorderRadius::all(px(1)) }
            BackgroundColor(colors::COPPER_BORDER)
        ]
    }
}

pub fn dock_body() -> impl Scene {
    bsn! { DockBody ~{FocusPolicy::Block}
        Node { width: percent(100), min_width: px(0), min_height: px(0), flex_grow: 1.0,
            flex_basis: px(0), flex_direction: FlexDirection::Column, overflow: Overflow::clip() }
    }
}

pub fn ruler_shell(height: f32) -> impl Scene {
    bsn! { Ruler
        Node { width: percent(100), min_width: px(0), height: px(height), flex_shrink: 0.0,
            border: UiRect::bottom(px(1)) }
        BackgroundColor(RULER_BG) BorderColor::all(GRID)
    }
}

/// 通道为纵向滑块预留宽度时，固定帧尺仍与关键帧轨道使用相同横向比例。
fn sync_ruler_gutter(
    channels: Query<&Node, With<Channels>>,
    siblings: Query<&Children>,
    mut rulers: Query<(&ChildOf, &mut Node), (With<Ruler>, Without<Channels>)>,
) {
    for (parent, mut ruler) in &mut rulers {
        let Ok(siblings) = siblings.get(parent.parent()) else { continue; };
        let Some(body) = siblings.iter().find_map(|entity| channels.get(entity).ok()) else { continue; };
        let gutter = px(body.scrollbar_width);
        if ruler.padding.right != gutter { ruler.padding.right = gutter; }
    }
}

pub fn channel_row_shell() -> impl Scene {
    bsn! { ChannelRow
        Node { display: Display::None, width: percent(100), min_width: px(0), height: px(ROW_HEIGHT),
            flex_shrink: 0.0, border: UiRect::bottom(px(1)) }
        BorderColor::all(GRID)
    }
}

pub fn caption_cell() -> impl Scene {
    bsn! { ChannelCaption
        Node { width: percent(25), min_width: px(111), max_width: px(170), height: percent(100),
            flex_shrink: 0.0, align_items: AlignItems::Center, padding: UiRect::horizontal(px(7)),
            column_gap: px(4), overflow: Overflow::clip_x() }
        BackgroundColor(Color::NONE)
    }
}

/// 展开和选中使用两个独立的释放区域。模型骨骼与场景对象共用布局，宿主绑定各自的行身份。
pub fn channel_caption_controls(disclosure: impl Scene, name: impl Scene) -> impl Scene {
    bsn! { @caption_cell()
        Children [
            ChannelDisclosure InteractionButton crate::theme::EditorNoButtonBackground @disclosure
            Node { width: px(12), height: percent(100), flex_shrink: 0.0,
                align_items: AlignItems::Center, justify_content: JustifyContent::Center }
            BackgroundColor(Color::NONE)--
            ChannelName InteractionButton crate::theme::EditorNoButtonBackground @name
            Node { height: percent(100), flex_grow: 1.0, min_width: px(0),
                align_items: AlignItems::Center, overflow: Overflow::clip_x() }
            BackgroundColor(Color::NONE)
        ]
    }
}

/// 至少展示一个对象组和一条子轨。停靠区和按内容定高的侧栏都能从这里取得首屏行池。
pub fn channels() -> impl Scene {
    bsn! { Channels crate::EditorScrollArea TimelineViewInput::default() ScrollPosition::default() RelativeCursorPosition::default()
        Node { width: percent(100), min_width: px(0), min_height: px(2.0 * ROW_HEIGHT),
            flex_grow: 1.0, flex_basis: px(0), overflow: Overflow::scroll_y() }
    }
}

pub fn channel_content() -> impl Scene {
    bsn! { ChannelContent
        Node { width: percent(100), position_type: PositionType::Relative, flex_shrink: 0.0 }
    }
}

pub fn channel_rows() -> impl Scene {
    bsn! { ChannelRows
        Node { position_type: PositionType::Absolute, width: percent(100), flex_direction: FlexDirection::Column }
    }
}

pub fn cursor_time(window_start: f32, window_span: f32, centered_x: f32) -> f32 {
    window_start + (centered_x + 0.5) * window_span
}

fn guide(index: Option<usize>) -> impl Scene {
    let playhead = index.is_none();
    let width = if playhead { 2.0 } else { 1.0 };
    let color = if playhead { ACCENT } else { GRID };
    // 延伸到下一行的边线，播放头滚动时仍贯穿帧尺和可见轨道。
    bsn! { ~{TimelineGuide { index }} Pickable::IGNORE ~{FocusPolicy::Pass}
        Node { position_type: PositionType::Absolute, left: percent(0), top: px(0), bottom: px(-1),
            width: px(width), margin: UiRect::left(px(-width * 0.5)) }
        BackgroundColor(color)
    }
}

pub fn playhead() -> impl Scene {
    bsn! { ~{FocusPolicy::Pass}
        Node { position_type: PositionType::Absolute, left: percent(0), top: px(0),
            width: px(1), height: percent(100) }
        BackgroundColor(colors::TEXT_ACCENT)
    }
}

fn tick_position(index: usize) -> Node {
    Node {
        position_type: PositionType::Absolute,
        left: if index == 8 { Val::Auto } else { percent(index as f32 * 12.5) },
        right: if index == 8 { px(0) } else { Val::Auto },
        width: px(TICK_WIDTH), overflow: Overflow::clip_x(),
        ..default()
    }
}

pub fn tick_node(index: usize) -> Node {
    let last = index == 8;
    Node {
        top: px(0), bottom: px(0), padding: UiRect::horizontal(px(3)),
        border: if last { UiRect::right(px(1)) } else { UiRect::left(px(1)) },
        justify_content: if last { JustifyContent::FlexEnd } else { JustifyContent::FlexStart },
        ..tick_position(index)
    }
}

fn ruler_label_node(index: usize) -> Node {
    // 首末帧的文字留在画布内，竖线仍落在真实的时间位置。
    let (margin, justify_content) = match index {
        0 => (UiRect::left(px(4)), JustifyContent::FlexStart),
        8 => (UiRect::right(px(4)), JustifyContent::FlexEnd),
        _ => (UiRect::left(px(-TICK_WIDTH / 2.0)), JustifyContent::Center),
    };
    Node { top: px(3), margin, justify_content, ..tick_position(index) }
}

#[derive(Component, Clone, Copy, Default)]
struct MarkerVisual;

pub fn key_marker() -> impl Scene {
    key_marker_scene(false)
}

fn key_marker_scene(with_label: bool) -> impl Scene {
    let rotation = UiTransform::from_rotation(Rot2::radians(std::f32::consts::FRAC_PI_4));
    let mut visuals: Vec<Box<dyn Scene>> = vec![Box::new(bsn! {
        MarkerVisual Pickable::IGNORE ~{FocusPolicy::Pass} ~{rotation}
        Node { width: px(8), height: px(8), flex_shrink: 0.0 }
        BackgroundColor(TEXT)
    })];
    // 演出命令与动画通知的色条共用原标记槽，普通骨骼轨仍显示菱形。
    if with_label {
        visuals.push(Box::new(bsn! {
            // 文字的实际宽度可能大于锚点容差。允许公共轨道识别最上层标签，仍向下传递手势。
            MarkerVisual ~{Pickable { is_hoverable: true, should_block_lower: false }}
            ~{FocusPolicy::Pass} Text("") TextLayout::no_wrap()
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(feathrise_editor_core::FONT_PATH)),
                font_size: px(metrics::FONT_CONTROL) }
            TextColor(Color::BLACK) BackgroundColor(Color::NONE)
            Node { display: Display::None, width: percent(100), height: percent(100),
                align_items: AlignItems::Center, justify_content: JustifyContent::Center, overflow: Overflow::clip() }
        }));
    }
    bsn! { Pickable::IGNORE ~{FocusPolicy::Pass}
        Node { display: Display::None, position_type: PositionType::Absolute,
            left: percent(0), top: percent(50), width: px(KEY_WIDTH), height: px(24),
            margin: UiRect { left: px(-KEY_WIDTH / 2.0), top: px(-12), ..UiRect::ZERO },
            overflow: Overflow::clip_x(), align_items: AlignItems::Center,
            justify_content: JustifyContent::Center }
        Children [{visuals}]
    }
}

fn lane_node() -> Node {
    Node {
        position_type: PositionType::Relative, flex_grow: 1.0, flex_basis: px(0),
        min_width: px(0), height: percent(100),
        ..default()
    }
}

fn lane_shell(node: Node) -> impl Scene {
    bsn! { TimelineLane RelativeCursorPosition::default() UiInteraction::default() ~{FocusPolicy::Block} ~{node} }
}

pub fn lane(ruler: bool) -> impl Scene {
    let node = Node {
        overflow: Overflow::clip(),
        border: if ruler { UiRect::bottom(px(1)) } else { UiRect::ZERO },
        ..lane_node()
    };
    let background = if ruler { colors::PANEL_BG_STRONG } else { colors::TRACK_BG };
    bsn! { @lane_shell(node) BackgroundColor(background) BorderColor::all(colors::COPPER_BORDER_WEAK) }
}

fn panel_lane(host: panel::Host, mut overlay: Vec<Box<dyn Scene>>) -> impl Scene {
    // 两侧留出菱形的半宽，首末键的中心仍落在帧尺的真实位置。
    let node = Node { margin: UiRect::horizontal(px(5)), ..lane_node() };
    let mut contents: Vec<Box<dyn Scene>> = TICKS.into_iter()
        .map(|index| Box::new(bsn! { ~{host} @guide(Some(index)) }) as Box<dyn Scene>).collect();
    contents.push(Box::new(bsn! { ~{host} @guide(None) }));
    contents.append(&mut overlay);
    bsn! { @lane_shell(node) Children [{contents}] }
}
