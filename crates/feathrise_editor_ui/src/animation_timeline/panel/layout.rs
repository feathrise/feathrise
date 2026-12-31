//! 三个宿主共用时间轴布局，文档专有控件由插槽挂载。

use bevy::{prelude::*, text::FontSourceTemplate, ui::FocusPolicy};
use feathrise_editor_core::{FONT_PATH, animation_timeline::ROW_HEIGHT, editor_font_template};
use crate::{InteractionButton, animation_timeline as timeline, metrics, theme::EditorNoButtonBackground};
use timeline::icons::{Icon, icon};
use super::{Action, Button, Host, Lane, Marker, PanelState, Playbar, Row, RowButton};

#[derive(Component, Clone, Copy)]
pub(super) enum Caption { Action(Action), Time, Heading, Tick(usize), Row(usize, bool), ActiveChannel, Current(usize) }
#[derive(Component, Clone, Copy)]
pub(super) struct SelectionBox(pub usize);
#[derive(Component, Clone, Copy)]
pub(super) struct Tick(pub usize);
#[derive(Component, Clone, Copy, Default)]
pub(super) struct ClipSection;

fn label(host: Host, caption: Caption) -> impl Scene {
    let color = match caption {
        Caption::Time | Caption::Heading | Caption::Tick(_) => timeline::MUTED,
        Caption::Current(_) => timeline::ACCENT,
        _ => timeline::TEXT,
    };
    let size = match caption {
        Caption::Row(_, true) => 8.0,
        Caption::Current(_) | Caption::ActiveChannel => metrics::FONT_HINT,
        _ => metrics::FONT_CONTROL,
    };
    bsn! { ~{host} ~{caption} Text("") Pickable::IGNORE ~{FocusPolicy::Pass}
        TextFont { font: FontSourceTemplate::Handle(editor_font_template(FONT_PATH)), font_size: px(size) }
        TextColor(color) TextLayout::no_wrap()
        Node { min_width: px(0), overflow: Overflow::clip_x() } }
}

fn button(host: Host, action: Action) -> impl Scene {
    let icon_hint = action.panel_icon(host);
    let hint: Box<dyn Scene> = match icon_hint {
        Some((_, title)) => Box::new(bsn! { ~{super::IconHint(title)} }),
        None => Box::new(()),
    };
    let kind = icon_hint.map(|(kind, _)| kind);
    let children: Vec<Box<dyn Scene>> = match kind {
        Some(Icon::Play) => vec![
            Box::new(bsn! { ~{host} @icon(Icon::Play, timeline::ACCENT) }),
            Box::new(bsn! { ~{host} @icon(Icon::Pause, timeline::ACCENT) Node { display: Display::None } }),
        ],
        Some(kind) => vec![Box::new(icon(kind, timeline::TEXT))],
        None if host == Host::Animation && matches!(action, Action::InsertKey | Action::PlaybackMode) => {
            let icon_kind = if action == Action::InsertKey { Icon::InsertKey } else { Icon::Loop };
            vec![Box::new(icon(icon_kind, timeline::TEXT)), Box::new(label(host, Caption::Action(action)))]
        }
        None => vec![Box::new(label(host, Caption::Action(action)))],
    };
    bsn! { ~{host} ~{Button(action)} @hint InteractionButton EditorNoButtonBackground
        ~{timeline::control_node(host, kind.is_some())}
        BackgroundColor(timeline::CONTROL_BG) BorderColor::all(timeline::GRID)
        Children [{children}] }
}

fn button_group(host: Host, actions: &[Action], show_time: bool) -> impl Scene {
    let mut children: Vec<Box<dyn Scene>> = actions.iter()
        .map(|&action| Box::new(button(host, action)) as Box<dyn Scene>).collect();
    if show_time {
        let min_width = if host == Host::Animation { px(80) } else { Val::Auto };
        children.push(Box::new(bsn! { @label(host, Caption::Time) Node { min_width, padding: UiRect::horizontal(px(4)) } }));
    }
    bsn! {
        Node { max_width: percent(100), align_items: AlignItems::Center,
            column_gap: px(4), row_gap: px(4), flex_wrap: FlexWrap::Wrap }
        Children [{children}] }
}

fn tool_row() -> Node {
    Node {
        width: percent(100), min_width: px(0), align_items: AlignItems::Center,
        column_gap: px(9), row_gap: px(5), flex_wrap: FlexWrap::Wrap, flex_shrink: 0.0,
        ..default()
    }
}

/// 动画工作台和演出都在标题内挂载唯一播放栏。
pub fn playbar(host: Host) -> impl Scene {
    use Action::*;
    let cinematic = host == Host::Cinematic;
    let (transport, options): (&[Action], &[Action]) = if cinematic {
        (&[Play, PreviousKey, NextKey], &[Fit, ZoomIn, ZoomOut])
    } else {
        (&[First, PreviousFrame, Play, NextFrame, Last], &[PlaybackMode, Fps, Speed])
    };
    let mut row = tool_row();
    row.width = Val::Auto;
    row.max_width = percent(100);
    if !cinematic { row.column_gap = px(4); }
    bsn! { ~{host} ClipSection Playbar ~{row}
        Children [
            @button_group(host, transport, true)--
            @button_group(host, options, false)
        ] }
}

/// 上下翻页和跳键各自成组。变换轨的关键帧时间与插值放在同一行，窄栏按组换行。
pub fn operations(key_fields: impl Scene) -> impl Scene {
    use Action::*;
    let host = Host::Animation;
    // 保留完整按钮和帧号输入宽度，组间距沿用播放栏，避免英文缩放组被单独挤到下一行。
    bsn! { ~{host} ClipSection ~{tool_row()} Node { column_gap: px(4), row_gap: px(3) }
        Children [
            @button_group(host, &[PreviousPage, NextPage], false)--
            @button_group(host, &[PreviousKey, NextKey, InsertKey, DeleteKeys, Copy, Paste], false)--
            @key_fields--
            @button_group(host, &[Fit, ZoomOut, ZoomIn], false) Node { margin: UiRect::left(Val::Auto) }
        ] }
}

// 动画帧尺多两个开合按钮，属性轨还要显示当前标记。窄栏给二者预留一致的标题列。
const ANIMATION_CAPTION_WIDTH: f32 = 144.0;

fn ruler(host: Host, height: f32) -> impl Scene {
    // 在固定帧尺内给通道名留出弹性宽度。两个开合按钮不随行滚动，也不增加帧尺高度。
    let heading: Box<dyn Scene> = match host {
        Host::Animation => Box::new(bsn! { @timeline::caption_cell() Node { min_width: px(ANIMATION_CAPTION_WIDTH), column_gap: px(2) }
            Children [
                Node { flex_grow: 1.0, flex_basis: px(0), min_width: px(0), overflow: Overflow::clip_x() }
                Children [@label(host, Caption::ActiveChannel)]--
                @button(host, Action::CollapseAll) Node { width: px(20), height: px(20) }--
                @button(host, Action::ExpandAll) Node { width: px(20), height: px(20) }
            ] }),
        Host::Cinematic => Box::new(bsn! { @timeline::caption_cell() Children [@label(host, Caption::Heading)] }),
    };
    let ticks = timeline::TICKS.into_iter().map(|index| {
        Box::new(bsn! { ~{host} ~{Tick(index)} ~{timeline::ruler_label_node(index)}
            Pickable::IGNORE ~{FocusPolicy::Pass}
            Children [@label(host, Caption::Tick(index)) BackgroundColor(timeline::RULER_BG)] }) as Box<dyn Scene>
    }).collect();
    bsn! { @timeline::ruler_shell(height)
        Children [@heading--
            ~{host} ~{Lane(None)} @timeline::panel_lane(host, ticks)] }
}

fn row_button(host: Host, slot: usize, disclosure: bool) -> impl Scene {
    let mut labels: Vec<Box<dyn Scene>> = vec![Box::new(label(host, Caption::Row(slot, disclosure)))];
    if host == Host::Animation && !disclosure {
        labels.push(Box::new(bsn! { @label(host, Caption::Current(slot)) Node { margin: UiRect::left(Val::Auto) } }));
    }
    bsn! { ~{host} ~{RowButton { slot, row: None, disclosure }}
        Children [{labels}] }
}

pub(super) fn row(host: Host, slot: usize) -> impl Scene {
    let caption_width = if host == Host::Animation { ANIMATION_CAPTION_WIDTH } else { 111.0 };
    let selection = bsn! { ~{host} ~{SelectionBox(slot)} Pickable::IGNORE ~{FocusPolicy::Pass}
        Node { display: Display::None, position_type: PositionType::Absolute, top: px(0), height: percent(100), border: px(1) }
        BackgroundColor(Color::srgba(0.3, 0.65, 0.95, 0.2)) BorderColor::all(Color::srgb(0.3, 0.65, 0.95)) };
    let mut contents: Vec<Box<dyn Scene>> = vec![Box::new(selection)];
    contents.extend((0..timeline::KEY_SLOTS).map(|key| {
        Box::new(bsn! { ~{host} ~{Marker { row: slot, row_id: None, slot: key, index: None, time: None }}
            // 事件行需要所有标记，组合动作的每层只需首个区间标记，其余槽位继续使用菱形。
            @timeline::key_marker_scene(host == Host::Cinematic || slot == 0 || key == 0) }) as Box<dyn Scene>
    }));
    bsn! { ~{host} ~{Row(slot)} @timeline::channel_row_shell()
        Children [@timeline::channel_caption_controls(row_button(host, slot, true), row_button(host, slot, false))
            Node { min_width: px(caption_width) }--
            ~{host} ~{Lane(Some(slot))} @timeline::panel_lane(host, contents)] }
}

fn grid(host: Host) -> impl Scene {
    // 帧尺只排一行刻度，省下的高度全部留给通道。滚动、行池和命中沿用同一行高。
    let ruler_height = if host == Host::Animation { 21.0 } else { ROW_HEIGHT };
    bsn! { ~{host} ClipSection ~{timeline::TimelineGrid}
        Node { width: percent(100), min_width: px(0), min_height: px(ruler_height + 2.0 * ROW_HEIGHT + 2.0),
            flex_grow: 1.0, flex_basis: px(0), flex_direction: FlexDirection::Column,
            border: px(1), overflow: Overflow::clip() }
        BorderColor::all(timeline::GRID)
        Children [@ruler(host, ruler_height)--
            ~{host} @timeline::channels() Children [~{host} @timeline::channel_content()
                Children [~{host} @timeline::channel_rows()]]] }
}

pub fn panel(host: Host, header: impl Scene, tools: impl Scene, footer: impl Scene) -> impl Scene {
    let mut sections: Vec<Box<dyn Scene>> = if host == Host::Cinematic {
        vec![Box::new(bsn! { ~{tool_row()} Children [@header-- @playbar(host)-- @tools] })]
    } else {
        vec![Box::new(header), Box::new(tools)]
    };
    sections.push(Box::new(grid(host)));
    sections.push(Box::new(footer));
    let (gap, padding) = match host {
        Host::Animation => (px(2), UiRect::axes(px(6), px(3))),
        Host::Cinematic => (px(5), UiRect::all(px(7))),
    };
    bsn! { ~{host} PanelState::default() ~{timeline::TimelineViewRoot}
        Node { width: percent(100), min_width: px(0), min_height: px(0), flex_grow: 1.0,
            flex_direction: FlexDirection::Column, row_gap: gap, padding,
            border: px(1), border_radius: BorderRadius::all(px(4)) }
        BackgroundColor(timeline::PANEL_BG) BorderColor::all(timeline::GRID)
        Children [{sections}] }
}
