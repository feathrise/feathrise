//! 角色和场景共用时间轴绘制与鼠标换算。片段、选区和写入由各作者域持有。

use bevy::{prelude::*, text::FontSourceTemplate, ui::{FocusPolicy, RelativeCursorPosition}};
use feathrise_editor_core::{FONT_PATH, animation_timeline::{DEFAULT_DOCK_HEIGHT, ROW_HEIGHT, SPLITTER_HEIGHT}};
use crate::{InteractionButton, UiInteraction, colors, metrics};

mod dock_input;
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

/// 两种作者工作台使用同一套分组符号和通道缩进。
pub fn disclosure_text(expanded: bool) -> &'static str {
    if expanded { "▼" } else { "▶" }
}

pub fn channel_caption(path: &str) -> String {
    let name = match path {
        "translation" => "位置",
        "rotation" => "旋转",
        "scale" => "缩放",
        "weights" => "形态键",
        _ => path,
    };
    format!("    {name}")
}

// 场景和模型各自附加宿主标记，公共标记同时让布局和验收定位同一结构。
#[derive(Component, Clone, Copy, Default)]
pub struct Dock;
#[derive(Component, Clone, Copy, Default)]
pub struct DockSplitter;
#[derive(Component, Clone, Copy, Default)]
pub struct DockBody;
#[derive(Component, Clone, Copy, Default)]
pub struct Ruler;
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

pub fn ruler_shell() -> impl Scene {
    bsn! { Ruler
        Node { width: percent(100), min_width: px(0), height: px(ROW_HEIGHT), flex_shrink: 0.0 }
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
        BorderColor::all(colors::COPPER_BORDER_WEAK)
    }
}

pub fn caption_cell() -> impl Scene {
    bsn! { ChannelCaption
        Node { width: px(152), min_width: px(92), max_width: percent(42), height: percent(100),
            flex_shrink: 0.0, align_items: AlignItems::Center, padding: UiRect::horizontal(px(5)),
            overflow: Overflow::clip_x(), border: UiRect::right(px(1)) }
        BackgroundColor(colors::PANEL_BG_STRONG) BorderColor::all(colors::COPPER_BORDER_WEAK)
    }
}

/// 展开和选中使用两个独立的释放区域。模型骨骼与场景对象共用布局，宿主绑定各自的行身份。
pub fn channel_caption_controls(disclosure: impl Scene, name: impl Scene) -> impl Scene {
    bsn! { @caption_cell()
        Children [
            ChannelDisclosure InteractionButton @disclosure
            Node { width: px(20), height: percent(100), flex_shrink: 0.0,
                align_items: AlignItems::Center, justify_content: JustifyContent::Center }
            BackgroundColor(colors::SLOT_BG)--
            ChannelName InteractionButton @name
            Node { height: percent(100), flex_grow: 1.0, min_width: px(0),
                align_items: AlignItems::Center, overflow: Overflow::clip_x() }
            BackgroundColor(colors::SLOT_BG)
        ]
    }
}

/// 两侧按视口高度维护可见行池，固定工具栏与帧尺不进入滚动容器。
pub fn channels() -> impl Scene {
    bsn! { Channels crate::EditorScrollArea TimelineViewInput::default() ScrollPosition::default() RelativeCursorPosition::default()
        Node { width: percent(100), min_width: px(0), min_height: px(0),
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

/// 定位使用已排序真实键列，不依赖当前分配给菱形控件的可见槽位。
pub fn nearest_key<T>(keys: &[T], time: f32, tolerance: f32, time_of: impl Fn(&T) -> f32) -> Option<usize> {
    let right = keys.partition_point(|key| time_of(key) < time);
    let distance = |index: usize| (time_of(&keys[index]) - time).abs();
    [right.checked_sub(1), (right < keys.len()).then_some(right)]
        .into_iter().flatten().filter(|&index| distance(index) <= tolerance)
        .min_by(|&a, &b| distance(a).total_cmp(&distance(b)))
}

pub fn playhead() -> impl Scene {
    bsn! { ~{FocusPolicy::Pass}
        Node { position_type: PositionType::Absolute, left: percent(0), top: px(0),
            width: px(1), height: percent(100) }
        BackgroundColor(colors::TEXT_ACCENT)
    }
}

pub fn tick_node(index: usize) -> Node {
    // 首末帧采用同一时间映射；边缘刻度的文字仍在画布内。
    let last = index == 8;
    Node {
        position_type: PositionType::Absolute,
        left: if last { Val::Auto } else { percent(index as f32 * 12.5) },
        right: if last { px(0) } else { Val::Auto },
        top: px(0), bottom: px(0), width: px(34),
        border: if last { UiRect::right(px(1)) } else { UiRect::left(px(1)) },
        padding: UiRect::horizontal(px(3)),
        justify_content: if last { JustifyContent::FlexEnd } else { JustifyContent::FlexStart },
        overflow: Overflow::clip_x(),
        ..default()
    }
}

pub fn key_marker() -> impl Scene {
    bsn! { UiInteraction::default() ~{FocusPolicy::Pass}
        Node { display: Display::None, position_type: PositionType::Absolute,
            left: percent(0), top: px(2), width: px(14), height: px(20),
            margin: UiRect::left(px(-7)), align_items: AlignItems::Center,
            justify_content: JustifyContent::Center }
        BackgroundColor(Color::NONE)
        Children [
            Text("◆") ~{FocusPolicy::Pass}
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
                font_size: px(metrics::FONT_CONTROL) }
            TextColor(colors::TEXT_VALUE)
        ]
    }
}

pub fn lane(ruler: bool) -> impl Scene {
    let node = Node {
        position_type: PositionType::Relative, flex_grow: 1.0, flex_basis: px(0),
        min_width: px(0), height: percent(100), overflow: Overflow::clip(),
        border: if ruler { UiRect::bottom(px(1)) } else { UiRect::ZERO },
        ..default()
    };
    let background = if ruler { colors::PANEL_BG_STRONG } else { colors::TRACK_BG };
    bsn! { TimelineLane RelativeCursorPosition::default() UiInteraction::default() ~{FocusPolicy::Block}
        ~{node} BackgroundColor(background) BorderColor::all(colors::COPPER_BORDER_WEAK)
    }
}
