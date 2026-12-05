//! 三个宿主共用时间轴布局，文档专有控件由插槽挂载。

use bevy::{prelude::*, text::FontSourceTemplate, ui::FocusPolicy};
use feathrise_editor_core::{FONT_PATH, editor_font_template};
use crate::{InteractionButton, animation_timeline as timeline, colors, metrics};
use super::{Action, Button, Host, Lane, Marker, PanelState, Playbar, Row, RowButton};

#[derive(Component, Clone, Copy)]
pub(super) enum Caption { Action(Action), Time, Heading, Tick(usize), Row(usize, bool) }
#[derive(Component, Clone, Copy, Default)]
pub(super) struct Playhead;
#[derive(Component, Clone, Copy)]
pub(super) struct SelectionBox(pub usize);
#[derive(Component, Clone, Copy)]
pub(super) struct Tick(pub usize);
#[derive(Component, Clone, Copy, Default)]
pub(super) struct ClipSection;

fn label(host: Host, caption: Caption) -> impl Scene {
    bsn! { ~{host} ~{caption} Text("") Pickable::IGNORE ~{FocusPolicy::Pass}
        TextFont { font: FontSourceTemplate::Handle(editor_font_template(FONT_PATH)), font_size: px(metrics::FONT_CONTROL) }
        TextColor(colors::TEXT_PRIMARY) TextLayout::no_wrap()
        Node { min_width: px(0), overflow: Overflow::clip_x() } }
}

fn button(host: Host, action: Action) -> impl Scene {
    let icon = action.icon().is_some();
    let width = if icon { px(26) } else { Val::Auto };
    let padding = UiRect::horizontal(px(if icon { 0 } else { 6 }));
    let group_end = matches!(action, Action::Last | Action::ZoomOut | Action::Paste);
    let margin = UiRect::right(px(if group_end { 5 } else { 0 }));
    let tone = if action == Action::Play { colors::TEXT_ACCENT } else { colors::TEXT_PRIMARY };
    bsn! { ~{host} ~{Button(action)} InteractionButton
        Node { height: px(26), width, padding, flex_shrink: 0.0, margin,
            align_items: AlignItems::Center, justify_content: JustifyContent::Center,
            border: px(1), border_radius: BorderRadius::all(px(2)) }
        BackgroundColor(colors::SLOT_BG) BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [@label(host, Caption::Action(action)) TextColor(tone)] }
}

fn controls(host: Host, actions: &[Action], show_time: bool) -> impl Scene {
    let mut children: Vec<Box<dyn Scene>> = actions.iter()
        .map(|&action| Box::new(button(host, action)) as Box<dyn Scene>).collect();
    if show_time { children.push(Box::new(label(host, Caption::Time))); }
    let width = if host == Host::Cinematic { Val::Auto } else { percent(100) };
    bsn! { ~{host} ClipSection
        Node { width, min_width: px(0), align_items: AlignItems::Center,
            column_gap: px(3), row_gap: px(3), flex_wrap: FlexWrap::Wrap, flex_shrink: 0.0 }
        Children [{children}] }
}

fn playhead(host: Host) -> impl Scene {
    bsn! { ~{host} Playhead @timeline::playhead() ZIndex(3) Pickable::IGNORE }
}

fn ruler(host: Host) -> impl Scene {
    let mut ticks: Vec<Box<dyn Scene>> = (0..=8).step_by(2).map(|index| {
        Box::new(bsn! { ~{host} ~{Tick(index)} ~{timeline::tick_node(index)} BorderColor::all(colors::COPPER_BORDER_WEAK)
            Pickable::IGNORE ~{FocusPolicy::Pass} Children [@label(host, Caption::Tick(index))] }) as Box<dyn Scene>
    }).collect();
    ticks.push(Box::new(playhead(host)));
    bsn! { ~{host} ClipSection @timeline::ruler_shell()
        Children [@timeline::caption_cell() Children [@label(host, Caption::Heading)]--
            ~{host} ~{Lane(None)} @timeline::lane(true) Children [{ticks}]] }
}

fn row_button(host: Host, slot: usize, disclosure: bool) -> impl Scene {
    bsn! { ~{host} ~{RowButton { slot, row: None, disclosure }}
        Children [@label(host, Caption::Row(slot, disclosure))] }
}

pub(super) fn row(host: Host, slot: usize) -> impl Scene {
    let mut contents: Vec<Box<dyn Scene>> = (0..timeline::KEY_SLOTS).map(|key| {
        Box::new(bsn! { ~{host} ~{Marker { row: slot, row_id: None, slot: key, index: None, time: None }}
            @timeline::key_marker() }) as Box<dyn Scene>
    }).collect();
    contents.push(Box::new(playhead(host)));
    contents.push(Box::new(bsn! { ~{host} ~{SelectionBox(slot)} Pickable::IGNORE ~{FocusPolicy::Pass}
        Node { display: Display::None, position_type: PositionType::Absolute, top: px(0), height: percent(100), border: px(1) }
        BackgroundColor(Color::srgba(0.3, 0.65, 0.95, 0.2)) BorderColor::all(Color::srgb(0.3, 0.65, 0.95)) }));
    bsn! { ~{host} ~{Row(slot)} @timeline::channel_row_shell()
        Children [@timeline::channel_caption_controls(row_button(host, slot, true), row_button(host, slot, false))--
            ~{host} ~{Lane(Some(slot))} @timeline::lane(false) Children [{contents}]] }
}

pub fn panel(host: Host, header: impl Scene, tools: impl Scene, footer: impl Scene) -> impl Scene {
    use Action::*;
    let (top, keys): (Box<dyn Scene>, Box<dyn Scene>) = if host == Host::Cinematic {
        let play = controls(host, &[Play, PreviousKey, NextKey], true);
        let keys = controls(host, &[Fit, ZoomIn, ZoomOut], false);
        (Box::new(bsn! { Node { width: percent(100), align_items: AlignItems::Center,
            column_gap: px(8), row_gap: px(3), flex_wrap: FlexWrap::Wrap, flex_shrink: 0.0 }
            Children [@header-- Playbar @play-- @keys-- @tools] }), Box::new(()))
    } else {
        let play = controls(host, &[First, PreviousFrame, Play, NextFrame, Last, PlaybackMode, Fps, Speed], true);
        let keys = controls(host, &[PreviousPage, NextPage, Fit, ZoomIn, ZoomOut, Copy, Paste,
            PreviousKey, NextKey, InsertKey, DeleteKeys], false);
        (Box::new(bsn! { Node { width: percent(100), flex_direction: FlexDirection::Column,
            row_gap: px(3), flex_shrink: 0.0 } Children [@header-- Playbar @play-- @tools] }), Box::new(keys))
    };
    bsn! { ~{host} PanelState::default() ~{timeline::TimelineViewRoot}
        Node { width: percent(100), min_width: px(0), min_height: px(0), flex_grow: 1.0,
            flex_direction: FlexDirection::Column, row_gap: px(3), padding: UiRect::all(px(4)) }
        BackgroundColor(colors::PANEL_BG_SECTION)
        Children [@top-- @ruler(host)--
            ~{host} ClipSection @timeline::channels() Children [~{host} @timeline::channel_content()
                Children [~{host} @timeline::channel_rows()]]--
            @keys-- @footer] }
}
