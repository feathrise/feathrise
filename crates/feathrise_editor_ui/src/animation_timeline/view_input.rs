//! 场景与 GLB 共用的时间轴视区输入；宿主只提供当前片段、权限和视区快照。

use bevy::{input::mouse::{MouseScrollUnit, MouseWheel}, prelude::*, ui::RelativeCursorPosition,
    ui_widgets::{Scrollbar, ScrollbarDragState}, window::PrimaryWindow};
use feathrise_editor_core::{EditorKeyBinding, SceneEditorNumericScrubMouseGuard,
    animation_timeline::{ROW_HEIGHT, Viewport, viewport_capacity}};
use super::{TimelineDockPointer, TimelineLane, TimelineViewRoot};

#[cfg(test)]
mod tests;

/// 宿主先发布当前视区，再由唯一输入系统处理，最后各自采用结果。
#[derive(SystemSet, Debug, Hash, PartialEq, Eq, Clone)]
pub enum TimelineViewInputSet { Prepare, Input, Apply }

#[derive(Component, Clone)]
pub struct TimelineViewInput {
    pub identity: u64,
    pub available: bool,
    pub can_start: bool,
    pub allow_shortcuts: bool,
    pub duration: f32,
    pub fps: u32,
    pub rows: usize,
    pub(crate) first_row_extra: f32,
    pub viewport: Viewport,
    pub changed: bool,
    pub wheel_owned: bool,
    pub mouse_owned: bool,
    pub panning: bool,
    pub pan_finished: bool,
    last_identity: u64,
    remainder: f32,
    projected_y: Option<f32>,
}

impl Default for TimelineViewInput {
    fn default() -> Self {
        Self { identity: 0, available: false, can_start: false, allow_shortcuts: false,
            duration: 0.0, fps: 30, rows: 0, first_row_extra: 0.0, viewport: Viewport::new(0.0, 30),
            changed: false, wheel_owned: false, mouse_owned: false, panning: false,
            pan_finished: false, last_identity: 0, remainder: 0.0, projected_y: None }
    }
}

impl TimelineViewInput {
    pub(super) fn visible_rows(&self, height: f32, page: usize) -> usize {
        viewport_capacity(height - if page == 0 { self.first_row_extra } else { 0.0 })
    }

    pub(super) fn page_size(&self, height: f32) -> usize {
        let full = self.visible_rows(height, 1);
        if self.rows > self.visible_rows(height, 0) {
            full.min(self.rows.saturating_sub(1).max(1))
        } else {
            full
        }
    }

    fn top_for_page(&self, page: usize) -> f32 {
        page as f32 * ROW_HEIGHT + if page == 0 { 0.0 } else { self.first_row_extra }
    }

    pub(super) fn content_height(&self, height: f32) -> f32 {
        let last = self.rows.saturating_sub(self.page_size(height));
        let top = self.top_for_page(last);
        // 给最后一行留出完整空间，同时保留较高的首行用于分镜卡片。
        (self.top_for_page(self.rows)).max(top + height)
    }

    /// 行池和原生滚动位置共用整行偏移；下次输入据此识别滑块写入。
    pub fn project_rows(&mut self, scroll: &mut ScrollPosition, page: usize) -> f32 {
        let top = self.top_for_page(page);
        self.projected_y = Some(top);
        if scroll.y != top { scroll.y = top; }
        top
    }
}

#[derive(Clone, Copy)]
pub(super) struct Capture { target: Entity, identity: u64, lane: Entity, origin: f32, start: f32 }

fn root(entity: Entity, parents: &Query<&ChildOf>, roots: &Query<(), With<TimelineViewRoot>>) -> Option<Entity> {
    parents.iter_ancestors(entity).find(|ancestor| roots.contains(*ancestor))
}

/// 平移捕获绑定片段身份与真实轨道实体；切片段、失焦或 Esc 时整帧保留鼠标所有权。
pub(super) fn input(
    mut targets: Query<(Entity, &mut TimelineViewInput, &ComputedNode, &RelativeCursorPosition,
        &InheritedVisibility, Option<&ScrollPosition>, Option<&Children>)>,
    lanes: Query<(Entity, &ComputedNode, &RelativeCursorPosition, &InheritedVisibility), With<TimelineLane>>,
    scrollbars: Query<&Children, With<Scrollbar>>,
    mut thumbs: Query<&mut ScrollbarDragState>,
    parents: Query<&ChildOf>, roots: Query<(), With<TimelineViewRoot>>,
    windows: Query<(Entity, &Window), With<PrimaryWindow>>,
    mouse: Option<Res<ButtonInput<MouseButton>>>, mut keys: Option<ResMut<ButtonInput<KeyCode>>>,
    key_events: Option<Res<bevy::ecs::message::Messages<bevy::input::keyboard::KeyboardInput>>>,
    mut wheels: MessageReader<MouseWheel>, mut guard: ResMut<SceneEditorNumericScrubMouseGuard>,
    mut ownership: ResMut<TimelineDockPointer>,
    mut capture: Local<Option<Capture>>,
) {
    let window = windows.single().ok().filter(|(_, window)| window.focused);
    let wheel: f32 = wheels.read().filter(|event| window.is_some_and(|(id, _)| id == event.window) && event.y.is_finite())
        .map(|event| match event.unit { MouseScrollUnit::Line => event.y, MouseScrollUnit::Pixel => event.y / 27.0 }).sum();
    let wheel = if wheel.is_finite() { wheel } else { 0.0 };
    let cancel = keys.as_ref().is_some_and(|keys| keys.just_pressed(KeyCode::Escape));
    let ctrl = keys.as_ref().is_some_and(|keys| keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]));
    let shift = keys.as_ref().is_some_and(|keys| keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]));

    for (entity, mut target, node, cursor, visible, scroll, children) in &mut targets {
        target.changed = false;
        target.wheel_owned = false;
        target.mouse_owned = false;
        target.panning = false;
        target.pan_finished = false;
        let identity_changed = target.last_identity != target.identity;
        if identity_changed {
            target.last_identity = target.identity;
            target.remainder = 0.0;
            target.projected_y = None;
        }
        let available = window.is_some() && target.available && visible.get() && !node.is_empty();
        let scrollbar_allowed = available && target.can_start && !cancel && !identity_changed
            && capture.is_none() && !guard.blocked();
        if !scrollbar_allowed && let Some(children) = children {
            // 切片段仍沿用同一实体时，也要断开上一片段留下的原生拖动。
            for track in children.iter() {
                let Ok(children) = scrollbars.get(track) else { continue; };
                for thumb in children.iter() {
                    if let Ok(mut drag) = thumbs.get_mut(thumb) && drag.dragging { drag.dragging = false; }
                }
            }
        }
        if let Some(active) = *capture {
            if active.target != entity { continue; }
            target.mouse_owned = true;
            ownership.owned_this_frame = true;
            guard.advance(true, false, false);
            let lane = lanes.get(active.lane).ok().filter(|(_, node, _, visible)| !node.is_empty() && visible.get());
            if cancel || window.is_none() || !target.available || !target.can_start
                || !visible.get() || node.is_empty() || target.identity != active.identity || lane.is_none() {
                *capture = None;
                target.pan_finished = true;
                continue;
            }
            if let Some(x) = lane.and_then(|(_, _, cursor, _)| cursor.normalized).map(|at| at.x) {
                let mut view = target.viewport;
                view.start = active.start;
                view.pan(target.duration, target.fps, active.origin - x);
                target.changed = view != target.viewport;
                target.viewport = view;
            }
            target.panning = mouse.as_ref().is_some_and(|mouse| mouse.pressed(MouseButton::Middle));
            if !target.panning { *capture = None; target.pan_finished = true; }
            continue;
        }
        if !available { continue; }
        let Some(owner) = root(entity, &parents, &roots) else { continue; };
        let matching = |lane: Entity| root(lane, &parents, &roots) == Some(owner);
        let hovered = lanes.iter().find(|(lane, node, cursor, visible)| matching(*lane)
            && visible.get() && !node.is_empty() && cursor.cursor_over());
        let over_list = cursor.cursor_over();
        let over_panel = over_list || hovered.is_some();
        // 原生滑块捕获后允许拖出轨道，滚轮和快捷键仍按原来的悬停区域分派。
        let row_offset = scroll.filter(|scroll| scrollbar_allowed && scroll.y.is_finite()
            && target.projected_y.is_some_and(|top| scroll.y != top)).map(|scroll| scroll.y);
        if !over_panel && row_offset.is_none() { continue; }
        target.wheel_owned = over_panel;
        if guard.blocked() { continue; }
        let fit_requested = over_panel && target.allow_shortcuts && keys.as_ref().is_some_and(|keys|
            EditorKeyBinding::plain(KeyCode::Home).just_pressed(keys, key_events.as_deref()));
        // 忙碌的时间轴仍消费已归属的 Home，避免其他使用同一快捷键的工具收到按键。
        if fit_requested && let Some(keys) = keys.as_mut() {
            keys.clear_just_pressed(KeyCode::Home);
        }
        if !target.can_start { continue; }
        let before = target.viewport;
        let mut view = before;
        let height = node.size().y * node.inverse_scale_factor();
        if let Some(offset) = row_offset {
            view.page_size = target.page_size(height);
            let after_first = ((offset - target.first_row_extra) / ROW_HEIGHT).round().max(1.0) as usize;
            view.page = if offset >= target.top_for_page(1) * 0.5 { after_first } else { 0 };
            view.clamp_page(target.rows);
            target.remainder = 0.0;
        }
        if over_panel && wheel != 0.0 {
            if ctrl && !shift {
                let anchor = hovered.and_then(|(_, _, cursor, _)| cursor.normalized)
                    .map_or(0.5, |at| (at.x + 0.5).clamp(0.0, 1.0));
                view.zoom(target.duration, target.fps, wheel, anchor);
            } else if shift && !ctrl {
                view.pan(target.duration, target.fps, -wheel * 0.1);
            } else if over_list && !ctrl && !shift {
                view.page_size = target.page_size(height);
                view.scroll(wheel, target.rows, &mut target.remainder);
            }
        }
        if fit_requested {
            view.fit(target.duration, target.fps);
        }
        target.changed = view != before;
        target.viewport = view;
        if over_panel && mouse.as_ref().is_some_and(|mouse| mouse.just_pressed(MouseButton::Middle)) && !cancel
            && [MouseButton::Left, MouseButton::Right].into_iter().all(|button|
                mouse.as_ref().is_none_or(|mouse| !mouse.pressed(button) && !mouse.just_released(button)))
        {
            let lane = hovered.or_else(|| lanes.iter().find(|(lane, node, _, visible)| matching(*lane)
                && visible.get() && !node.is_empty()));
            if let Some((lane, _, cursor, _)) = lane && let Some(at) = cursor.normalized {
                *capture = Some(Capture { target: entity, identity: target.identity, lane, origin: at.x, start: view.start });
                target.mouse_owned = true;
                target.panning = true;
                ownership.owned_this_frame = true;
                guard.advance(true, false, false);
            }
        }
    }
    // 被卸载的容器也必须释放旧捕获，避免后续宿主永久无法取得鼠标。
    if capture.is_some_and(|active| targets.get(active.target).is_err()) {
        *capture = None;
        ownership.owned_this_frame = true;
        guard.advance(true, false, false);
    }
}
