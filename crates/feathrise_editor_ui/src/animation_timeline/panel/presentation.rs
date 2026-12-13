//! 根据当前宿主的文档投影呈现控件。只读取可见通道与可见关键帧槽，窗口变化不复制动画数据。

use bevy::{prelude::*, ui::InteractionDisabled};
use feathrise_editor_core::animation_timeline::{ROW_HEIGHT, Viewport};
use crate::{EditorButtonClick, UiInteraction, localization::EditorLocale};
use crate::animation_timeline::{
    self as timeline, ChannelCaption, ChannelContent, ChannelRows, Channels, KEY_SLOTS, KEY_WIDTH, MarkerVisual,
    TICKS, TICK_WIDTH, TimelineGuide, TimelineViewInput, disclosure_text, icons::Icon,
};
use super::{Action, Button, Command, DragPreview, Host, Lane, Marker, PanelInput, PanelKeys, PanelState, Row, RowButton, Target};
use super::layout::{self, Caption, ClipSection, SelectionBox, Tick};
use std::borrow::Cow;

fn state_for<'a>(host: &Host, panels: &'a Query<(&Host, &PanelState)>) -> Option<&'a PanelState> {
    panels.iter().find_map(|(owner, state)| (owner == host).then_some(state))
}

pub(super) fn prepare_navigation(
    panels: Query<(&Host, &PanelState, &DragPreview)>,
    mut lists: Query<(&Host, &mut TimelineViewInput, &ComputedNode)>,
) {
    for (host, mut target, node) in &mut lists {
        let Some((_, state, drag)) = panels.iter().find(|(owner, _, _)| *owner == host) else { continue };
        // 复用面板时本帧读到的 ComputedNode 仍属于上一份文档。不能拿它压缩新文档的分页和滚动位置。
        let switching = target.available && Some(target.identity) != state.identity;
        target.available = state.identity.is_some();
        target.identity = state.identity.unwrap_or_default();
        target.can_start = state.can_start && !drag.holding;
        target.allow_shortcuts = state.allow_shortcuts && !drag.holding;
        target.duration = state.duration;
        target.fps = state.fps;
        target.rows = state.row_count;
        target.first_row_extra = host.first_row_extra();
        let mut viewport = state.viewport;
        if !switching && node.size().y > 0.0 {
            let capacity = target.page_size(node.size().y * node.inverse_scale_factor());
            // 颜色、曲线等编辑项展开时，只将刚被挤出的可见选中轨道移回底边。平时不干预滚动。
            if capacity < viewport.page_size && let Some(slot) = state.rows.iter()
                .position(|row| row.selected && matches!(row.id, super::RowId::Track(_)))
            {
                viewport.page += (slot + 1).saturating_sub(capacity);
            }
            viewport.page_size = capacity;
            viewport.clamp_page(state.row_count);
        }
        target.viewport = viewport;
    }
}

pub(super) fn adopt_navigation(
    mut panels: Query<(&Host, &mut PanelState)>,
    lists: Query<(&Host, &TimelineViewInput)>,
    mut inputs: MessageWriter<PanelInput>,
) {
    for (host, mut state) in &mut panels {
        let target = lists.iter().find_map(|(owner, target)| (owner == host).then_some(target));
        state.mouse_owned = target.is_some_and(|target| target.mouse_owned);
        state.wheel_owned = target.is_some_and(|target| target.wheel_owned);
        state.held = target.is_some_and(|target| target.panning);
        if let (Some(identity), Some(target)) = (state.identity, target)
            && target.available && target.identity == identity && state.viewport != target.viewport
        {
            inputs.write(PanelInput { host: *host, identity, command: Command::SetViewport(target.viewport) });
        }
    }
}

pub(super) fn layout_rows(
    mut commands: Commands, panels: Query<(&Host, &PanelState)>,
    mut lists: Query<(&Host, &ComputedNode, &mut ScrollPosition, &mut TimelineViewInput), With<Channels>>,
    mut containers: Query<(Entity, &Host, &mut Node, Has<ChannelRows>), Or<(With<ChannelRows>, With<ChannelContent>)>>,
    pool: Query<(Entity, &Host, &Row)>,
) {
    for (host, node, mut scroll, mut input) in &mut lists {
        let height = node.size().y * node.inverse_scale_factor();
        let Some(state) = state_for(host, &panels).filter(|s| s.identity.is_some() && height > 0.0) else { continue };
        let capacity = input.visible_rows(height, state.viewport.page);
        let needed = capacity.min(state.row_count);
        let top = input.project_rows(&mut scroll, state.viewport.page);
        for (entity, owner, mut layout, is_rows) in &mut containers {
            if owner != host { continue; }
            if is_rows {
                if layout.top != px(top) { layout.top = px(top); }
                let mut kept = 0;
                for (entity, owner, row) in &pool {
                    if owner != host { continue; }
                    if row.0 >= needed { commands.entity(entity).despawn(); } else { kept += 1; }
                }
                for slot in kept..needed {
                    commands.spawn_scene(layout::row(*host, slot)).insert(ChildOf(entity));
                }
            } else {
                let total = px(input.content_height(height));
                if layout.height != total { layout.height = total; }
            }
        }
    }
}

fn show(node: &mut Mut<Node>, visible: bool) {
    let display = if visible { Display::Flex } else { Display::None };
    if node.display != display { node.display = display; }
}

pub(super) fn controls(
    mut commands: Commands, panels: Query<(&Host, &PanelState)>,
    mut buttons: Query<(Entity, &Host, Option<&Button>, Option<&mut RowButton>, &mut Target,
        &mut EditorButtonClick, &mut Node, &mut Visibility, &UiInteraction, &mut BackgroundColor, Has<InteractionDisabled>)>,
    rows: Query<(&Host, &Row, &Children)>,
    mut captions: Query<&mut BackgroundColor, (With<ChannelCaption>, Without<EditorButtonClick>)>,
) {
    for (entity, host, button, row, mut target, mut click, mut node, mut visibility, interaction, mut color, disabled) in &mut buttons {
        let Some(state) = state_for(host, &panels) else { continue };
        let mut binding = Target { identity: state.identity, row: None };
        let (enabled, selected) = if let Some(Button(action)) = button {
            let permission = state.controls.iter().find(|(id, _)| id == action);
            show(&mut node, state.identity.is_some() && permission.is_some());
            let selected = *action == Action::Play && state.playing
                || *host == Host::Animation && (*action == Action::InsertKey
                    || *action == Action::PlaybackMode && state.looping);
            (permission.is_some_and(|&(_, allowed)| allowed), selected)
        } else if let Some(mut button) = row {
            let data = state.rows.get(button.slot);
            binding.row = data.map(|row| row.id);
            if button.row != binding.row { button.row = binding.row; }
            // 行槽滚动后可能从骨骼换成普通对象。移动箭头的实际点击区，名称随布局一起移动。
            if button.disclosure {
                let left = if data.is_some_and(|row| row.nested) { px(12) } else { px(0) };
                if node.margin.left != left { node.margin.left = left; }
            }
            let visible = data.is_some_and(|row| !button.disclosure || row.expanded.is_some());
            visibility.set_if_neq(if visible { Visibility::Inherited } else { Visibility::Hidden });
            (visible && state.can_start && (button.disclosure || data.is_some_and(|row| row.selectable)),
                data.is_some_and(|row| row.selected))
        } else { continue };
        if *target != binding { *target = binding; click.invalidate(); }
        let enabled = enabled && state.identity.is_some();
        if enabled == disabled {
            if enabled { commands.entity(entity).remove::<InteractionDisabled>(); }
            else { commands.entity(entity).insert(InteractionDisabled); }
        }
        let tone = if button.is_some() {
            timeline::control_background(enabled, *interaction, selected)
        } else if enabled && *interaction != UiInteraction::None {
            timeline::SELECTED.with_alpha(0.38)
        } else {
            Color::NONE
        };
        color.set_if_neq(BackgroundColor(tone));
    }
    // 选中状态属于整条名称列，展开和选中仍由两个独立的点击区域接收。
    for (host, row, children) in &rows {
        let selected = state_for(host, &panels).and_then(|state| state.rows.get(row.0))
            .is_some_and(|row| row.selected);
        for child in children.iter() {
            if let Ok(mut color) = captions.get_mut(child) {
                color.set_if_neq(BackgroundColor(if selected { timeline::SELECTED } else { Color::NONE }));
                break;
            }
        }
    }
}

fn action_label(action: Action, state: &PanelState, locale: EditorLocale) -> Cow<'static, str> {
    use Action::*;
    let label = match action {
        PlaybackMode => state.playback_mode,
        Fps => return format!("{} fps", state.fps).into(), Speed => return format!("{}×", state.speed).into(),
        PreviousPage => "前通道", NextPage => "后通道", Fit => "适配",
        PreviousKey => "前键", NextKey => "后键", InsertKey => "插入关键帧", DeleteKeys => "删除关键帧",
        Copy => "复制", Paste => "粘贴", Undo => "撤销", Redo => "重做",
        First | PreviousFrame | Play | NextFrame | Last | ZoomIn | ZoomOut | CollapseAll | ExpandAll => unreachable!("图标按钮已处理"),
    };
    locale.editor_label(label).into()
}

/// 帧尺与鼠标定位使用同一整数帧。短片段优先保留首末和中间刻度，每个帧号只出现一次。
pub(super) fn ruler_tick(view: Viewport, fps: u32, index: usize) -> Option<(f32, f32)> {
    let fps = fps.max(1) as f32;
    let start = view.start * fps;
    let span = view.span * fps;
    let first = start.ceil();
    let last = (start + span).floor();
    if span <= 0.0 || !last.is_finite() || last < first { return None; }
    let at = |slot: usize| first + ((last - first) * slot as f32 / 8.0).round();
    let frame = at(index);
    let show = match index {
        0 => true,
        8 => frame != first,
        4 => frame != first && frame != last,
        2 | 6 => frame != first && frame != last && frame != at(4),
        _ => false,
    };
    show.then(|| (frame, ((frame - start) / span).clamp(0.0, 1.0)))
}

fn tick_for(host: Host, state: &PanelState, index: usize) -> Option<(f32, f32)> {
    if host == Host::Cinematic {
        let ratio = index as f32 / 8.0;
        Some((state.viewport.start + state.viewport.span * ratio, ratio))
    } else {
        ruler_tick(state.viewport, state.fps, index)
    }
}

pub(super) fn labels(
    panels: Query<(&Host, &PanelState)>, locale: Option<Res<EditorLocale>>,
    mut labels: Query<(&Host, &Caption, &mut Text, &mut TextColor)>,
) {
    let locale = locale.as_deref().copied().unwrap_or_default();
    for (host, label, mut text, mut color) in &mut labels {
        let Some(state) = state_for(host, &panels).filter(|state| state.identity.is_some()) else { continue };
        let seconds = *host == Host::Cinematic;
        let value: Cow<'_, str> = match *label {
            Caption::Action(Action::PreviousKey) if seconds => locale.editor_label("上一项").into(),
            Caption::Action(Action::NextKey) if seconds => locale.editor_label("下一项").into(),
            Caption::Action(Action::InsertKey) => match &state.active_channel {
                Some((_, insert)) => insert.as_str().into(),
                None => action_label(Action::InsertKey, state, locale),
            },
            Caption::Action(action) => action_label(action, state, locale),
            Caption::ActiveChannel => match &state.active_channel {
                Some((name, _)) => name.as_str().into(),
                None => locale.text("animation.status.no-channel").into(),
            },
            Caption::Current(slot) => if state.rows.get(slot).is_some_and(|row|
                row.selected && matches!(row.id, super::RowId::Track(_))) {
                locale.text("animation.channel.current").into()
            } else { "".into() },
            Caption::Time if seconds => format!("{:.2} / {:.2} {}", state.position, state.duration,
                locale.editor_label("秒")).into(),
            Caption::Time => format!("{:.0} / {:.0} {}", state.position * state.fps as f32,
                state.duration * state.fps as f32, locale.editor_label("帧")).into(),
            Caption::Heading => locale.editor_label("轨道 / 秒").into(),
            Caption::Tick(index) => tick_for(*host, state, index).map_or(Cow::Borrowed(""), |(time, _)| {
                let precision = if !seconds { 0 } else if state.viewport.span < 0.8 { 2 } else { 1 };
                format!("{time:.precision$}").into()
            }),
            Caption::Row(slot, disclosure) => state.rows.get(slot).map_or("", |row| {
                if disclosure { row.expanded.map_or("", disclosure_text) } else { &row.label }
            }).into(),
        };
        if text.0 != value { text.0 = value.into_owned(); }
        if let Caption::Action(action) = *label {
            color.set_if_neq(TextColor(if state.enabled(action) { timeline::TEXT } else { timeline::DISABLED_TEXT }));
        }
    }
}

pub(super) fn lanes(
    panels: Query<(&Host, &PanelState, &DragPreview)>,
    mut lanes: Query<(&Host, &Lane, &ComputedNode, &mut Target)>,
    mut geometry: Query<(&Host, &mut Node, Option<&Row>, Option<&SelectionBox>, Option<&Tick>,
        Option<&TimelineGuide>, Option<&Icon>, Has<ClipSection>),
        Or<(With<Row>, With<SelectionBox>, With<Tick>, With<TimelineGuide>, With<Icon>, With<ClipSection>)>>,
) {
    for (host, state, drag) in &panels {
        let mut ruler_width = 0.0;
        for (owner, lane, node, mut target) in &mut lanes {
            if owner == host {
                target.set_if_neq(Target { identity: state.identity, row: lane.0.and_then(|i| state.rows.get(i)).map(|row| row.id) });
                if lane.0.is_none() { ruler_width = node.size().x * node.inverse_scale_factor(); }
            }
        }
        let ratio = |seconds: f32| (seconds - state.viewport.start) / state.viewport.span;
        let tick_ratios = TICKS.map(|index| tick_for(*host, state, index).map(|(_, x)| x));
        let playhead = ratio(state.position);
        for (owner, mut node, row, selection, tick, guide, icon, section) in &mut geometry {
            if owner != host { continue; }
            if section {
                show(&mut node, state.identity.is_some());
            } else if let Some(Row(slot)) = row {
                show(&mut node, state.identity.is_some() && *slot < state.rows.len());
                let first = *slot == 0 && state.viewport.page == 0;
                let height = px(ROW_HEIGHT + if first { host.first_row_extra() } else { 0.0 });
                if node.height != height { node.height = height; }
            } else if let Some(SelectionBox(slot)) = selection {
                let area = drag.area.filter(|&(from, to, _, _)| (from.min(to)..=from.max(to)).contains(slot));
                show(&mut node, area.is_some());
                if let Some((_, _, start, end)) = area {
                    let from = ratio(start.min(end)).clamp(0.0, 1.0);
                    let to = ratio(start.max(end)).clamp(0.0, 1.0);
                    if node.left != percent(from * 100.0) { node.left = percent(from * 100.0); }
                    if node.width != percent((to - from) * 100.0) { node.width = percent((to - from) * 100.0); }
                }
            } else if let Some(Tick(index)) = tick {
                let tick = tick_ratios[*index / 2];
                let fits = match *index { 0 => ruler_width > 0.0, 8 => ruler_width >= TICK_WIDTH * 2.0,
                    4 => ruler_width >= TICK_WIDTH * 4.0, _ => ruler_width >= TICK_WIDTH * 8.0 };
                show(&mut node, state.identity.is_some() && tick.is_some() && fits);
                if let Some(ratio) = tick {
                    if *index == 8 {
                        let right = percent((1.0 - ratio) * 100.0);
                        if node.right != right { node.right = right; }
                    } else {
                        let left = percent(ratio * 100.0);
                        if node.left != left { node.left = left; }
                    }
                }
            } else if let Some(guide) = guide {
                let x = match guide.index {
                    Some(index) => tick_ratios[index / 2],
                    None => (0.0..=1.0).contains(&playhead).then_some(playhead),
                };
                show(&mut node, state.identity.is_some() && x.is_some());
                if let Some(x) = x {
                    let left = percent(x * 100.0);
                    if node.left != left { node.left = left; }
                }
            } else if let Some(icon) = icon {
                show(&mut node, match icon { Icon::Play => !state.playing, Icon::Pause => state.playing, _ => true });
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Sample { index: usize, width: f32 }

#[derive(Default)]
pub(super) struct KeyWindow { samples: Vec<Sample>, width: f32 }

impl KeyWindow {
    fn sample(&mut self, keys: &dyn PanelKeys, view: Viewport, width: f32) {
        self.width = width;
        self.samples.clear();
        let range = keys.visible(view.start, view.start + view.span);
        // 横向缩放后，跨过视口左边缘的持续条仍有一个可见槽。
        if let Some(index) = keys.overlapping(view.start).filter(|index| *index < range.start) {
            self.samples.push(Sample { index, width: KEY_WIDTH });
        }
        let bins = ((width / KEY_WIDTH) as usize).clamp(1, KEY_SLOTS - self.samples.len());
        let preferred = keys.preferred();
        let mut index = range.start;
        let mut first = (index < range.end).then(|| keys.time(index));
        for bin in 0..bins {
            let Some(time) = first else { break };
            // 每个屏幕区间只画一个标记。二分跳过同一区间的密集键，远处的单键始终可见。
            let edge = view.start + view.span * (bin + 1) as f32 / bins as f32;
            if bin + 1 < bins && time >= edge { continue; }
            let next = if bin + 1 == bins { range.end }
                else if index + 1 < range.end && keys.time(index + 1) < edge {
                    keys.partition(edge, false).min(range.end)
                } else { index + 1 };
            let clustered = next > index + 1;
            let representative = preferred.filter(|preferred| (index..next).contains(preferred)).unwrap_or_else(|| {
                if index != range.start && next == range.end { next - 1 } else { index }
            });
            self.samples.push(Sample { index: representative, width: if clustered { 5.0 } else { KEY_WIDTH } });
            index = next;
            first = (index < range.end).then(|| keys.time(index));
        }
    }
}

pub(super) fn markers(
    panels: Query<(&Host, &PanelState, &DragPreview)>, lanes: Query<(&Host, &Lane, &ComputedNode)>,
    mut markers: Query<(&Host, &mut Marker, &mut Node, &Children)>,
    mut visuals: Query<(&mut Node, &mut BackgroundColor, Option<&mut Text>), (With<MarkerVisual>, Without<Marker>)>,
    mut windows: Local<Vec<KeyWindow>>,
) {
    for (host, state, drag) in &panels {
        let view = state.viewport;
        if windows.len() < state.rows.len() { windows.resize_with(state.rows.len(), KeyWindow::default); }
        for window in &mut windows[..state.rows.len()] { window.samples.clear(); }
        for (owner, lane, node) in &lanes {
            if owner != host { continue; }
            let Some(slot) = lane.0 else { continue };
            let Some(keys) = state.rows.get(slot).and_then(|row| row.keys.as_ref()) else { continue };
            let width = node.size().x * node.inverse_scale_factor();
            if width <= 0.0 { continue; }
            windows[slot].sample(keys.as_ref(), view, width);
        }
        for (owner, mut marker, mut node, children) in &mut markers {
            if owner != host { continue; }
            let window = windows[..state.rows.len()].get(marker.row);
            let sample = window.and_then(|w| w.samples.get(marker.slot));
            let index = sample.map(|sample| sample.index);
            let row = state.rows.get(marker.row);
            let keys = row.and_then(|row| row.keys.as_ref());
            let time = keys.zip(index).map(|(keys, index)| keys.time(index));
            let row_id = row.map(|row| row.id);
            if marker.index != index || marker.time != time || marker.row_id != row_id {
                marker.index = index;
                marker.time = time;
                marker.row_id = row_id;
            }
            show(&mut node, time.is_some() && state.identity.is_some());
            let (Some(keys), Some(time), Some(window), Some(Sample { index, width })) = (keys, time, window, sample.copied())
            else { continue };
            let selected = keys.selected(index);
            let style = keys.style(index);
            let width = style.as_ref().map_or(width, |style| style.width).min(window.width);
            let position = keys.preview_time(index).unwrap_or(time + if selected { drag.delta } else { 0.0 });
            let ratio = (position - view.start) / view.span;
            let start = ratio * window.width;
            let span = (keys.end(index) - time) / view.span * window.width;
            let (left, width, margin) = if span > 0.0 {
                let left = start.clamp(0.0, window.width - width);
                (left / window.width, (start + span - left).clamp(width, window.width - left), 0.0)
            } else {
                // 标签完整留在轨道内，普通菱形继续以真实帧位为中心。
                let left = if style.is_some() {
                    start.clamp(width / 2.0, window.width - width / 2.0) / window.width
                } else {
                    ratio.clamp(0.0, 1.0)
                };
                (left, width, -width / 2.0)
            };
            let left = percent(left * 100.0);
            if node.left != left { node.left = left; }
            if node.width != px(width) { node.width = px(width); }
            if node.margin.left != px(margin) { node.margin.left = px(margin); }
            if *host == Host::Cinematic {
                // 只有镜头缩略图可以跨出标记，其他轨道的名称随区间裁剪。
                let camera = state.viewport.page == 0 && marker.row == 0;
                let overflow = if camera { Overflow::visible() } else { Overflow::clip() };
                if node.overflow != overflow { node.overflow = overflow; }
            }
            for child in children.iter() {
                let Ok((mut glyph, mut color, label)) = visuals.get_mut(child) else { continue; };
                if let Some(mut label) = label {
                    show(&mut glyph, style.is_some());
                    if let Some(style) = &style {
                        color.set_if_neq(BackgroundColor(if selected { timeline::ACCENT } else { style.color }));
                        if label.0 != style.label.as_ref() { label.0 = style.label.as_ref().into(); }
                    }
                } else {
                    show(&mut glyph, style.is_none());
                    color.set_if_neq(BackgroundColor(if selected { timeline::ACCENT } else { timeline::TEXT }));
                }
            }
        }
    }
}
