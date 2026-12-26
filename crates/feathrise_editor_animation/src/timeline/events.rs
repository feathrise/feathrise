//! 事件作为公共时间轴的第一行，标记和区间复用原有分箱、缩放和命中。

use super::*;
use crate::{clip_management::ClipManagement, data::AnimationEventMarker, resources::EventSlot};
use std::borrow::Cow;

struct Events {
    items: Weak<[AnimationEventMarker]>,
    order: Weak<[EventSlot]>,
}

impl Events {
    fn at<R>(&self, index: usize, read: impl FnOnce(&AnimationEventMarker) -> R) -> Option<R> {
        let index = self.order.upgrade()?.get(index)?.source;
        self.items.upgrade()?.get(index).map(read)
    }
}

impl PanelKeys for Events {
    fn len(&self) -> usize { self.items.upgrade().map_or(0, |events| events.len()) }
    fn time(&self, index: usize) -> f32 { self.at(index, |e| e.start).unwrap_or(f32::NAN) }
    fn end(&self, index: usize) -> f32 { self.at(index, |e| e.end.unwrap_or(e.start)).unwrap_or(f32::NAN) }
    fn selected(&self, _: usize) -> bool { false }
    fn overlapping(&self, time: f32) -> Option<usize> {
        // 左边缘只有一个延续槽，显示覆盖最远的区间。恰在左边缘起始的事件已有自己的可见槽。
        let prior = self.partition(time, false).checked_sub(1)?;
        let longest = self.order.upgrade()?.get(prior)?.longest;
        (self.end(longest) > time).then_some(longest)
    }
    fn style(&self, index: usize) -> Option<panel::KeyStyle<'_>> {
        self.at(index, |event| panel::KeyStyle {
            label: Cow::Owned(event.name.clone()),
            color: if event.end.is_some() { Color::srgb(0.45, 0.78, 0.75) }
                else { feathrise_editor_ui::animation_timeline::ACCENT },
            width: if event.end.is_some() { 9. } else { 42. },
        })
    }
}

pub(super) fn row(items: &Arc<[AnimationEventMarker]>, order: &Arc<[EventSlot]>, locale: EditorLocale) -> PanelRow {
    PanelRow {
        id: RowId::Events, expanded: None, selected: false, nested: false, selectable: true,
        label: format!("{} ({})", locale.editor_label("动画事件"), items.len()),
        keys: Some(Arc::new(Events { items: Arc::downgrade(items), order: Arc::downgrade(order) })),
    }
}

pub(super) fn select(state: &mut AnimationEditorState, panel: &PanelState, management: &mut ClipManagement) -> bool {
    if !panel.editable || !panel.can_seek || state.busy() || !state.editable() { return false; }
    let Some(session) = state.current() else { return false; };
    let events = &session.document.clips[session.clip].events;
    let order = &session.metadata.event_order[session.clip];
    for command in &panel.commands {
        let slot = match *command {
            panel::Command::PickKey { row: RowId::Events, index, time, .. }
                if order.get(index).is_some_and(|slot| events[slot.source].start == time) => index,
            panel::Command::SelectRow { row: RowId::Events, .. } if !order.is_empty() => 0,
            _ => continue,
        };
        let time = events[order[slot].source].start;
        state.seek(time);
        state.playing = false;
        management.request_event(state, slot);
        return true;
    }
    false
}

#[test]
fn panning_past_nested_events_preserves_the_long_interval_and_source_indices() {
    let event = |start, end| AnimationEventMarker { name: "标记".into(), start, end, params: Default::default() };
    let items: Arc<[_]> = [event(0.8, None), event(0., Some(2.)), event(0.1, Some(0.6)), event(-0., None)].into();
    let order = EventSlot::ordered(&items);
    let keys = row(&items, &order, EditorLocale::default()).keys.unwrap();
    assert_eq!(order[0].source, 1);
    assert_eq!(order[1].source, 3);
    assert_eq!(keys.overlapping(0.), None);
    for time in [0.4, 0.8, 1.] {
        assert_eq!(keys.overlapping(time), Some(0));
    }
    assert_eq!(keys.overlapping(2.), None);
}
