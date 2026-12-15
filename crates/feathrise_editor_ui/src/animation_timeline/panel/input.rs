//! 两个动画入口的按钮、快捷键与左键手势。只有已确认的编辑意图交给当前文档。

use bevy::{
    ecs::system::SystemParam,
    picking::pointer::{Location, PointerAction, PointerButton, PointerId, PointerInput},
    prelude::*,
    ui::InteractionDisabled,
    window::PrimaryWindow,
};
use feathrise_editor_core::{
    EditorKeyBinding, EditorKeyBindings, EditorSettings, EditorShortcutAction,
    SceneEditorNumericScrubMouseGuard, animation_timeline::ROW_HEIGHT,
};
use crate::{EditorButtonClick, UiPointerHit, animation_timeline::{TimelineDockPointer, cursor_time}};
use super::{Action, Button, Command, DragPreview, Host, Lane, Marker, PanelInput, PanelState, RowButton, RowId, Target};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy)]
enum Gesture { Scrub, Move, Deselect, Box { first: usize, additive: bool } }

#[derive(Clone, Copy)]
pub(super) struct Capture {
    panel: Entity,
    lane: Entity,
    target: Target,
    gesture: Gesture,
    origin: Vec2,
    size: Vec2,
}

#[derive(SystemParam)]
pub(super) struct Controls<'w, 's> {
    key_events: Option<Res<'w, bevy::ecs::message::Messages<bevy::input::keyboard::KeyboardInput>>>,
    lanes: Query<'w, 's, (Entity, &'static Host, &'static Lane, &'static Target, &'static ComputedNode)>,
    buttons: Query<'w, 's, (&'static Host, &'static Target, &'static EditorButtonClick, Option<&'static Button>, Option<&'static RowButton>),
        (Changed<EditorButtonClick>, Without<InteractionDisabled>)>,
    parents: Query<'w, 's, &'static ChildOf>,
    markers: Query<'w, 's, &'static Marker>,
    hit: UiPointerHit<'w, 's>,
}

impl Controls<'_, '_> {
    fn lane_of(&self, entity: Entity) -> Option<Entity> {
        std::iter::once(entity).chain(self.parents.iter_ancestors(entity)).find(|id| self.lanes.contains(*id))
    }

    fn lane_at(&self, location: &Location) -> Option<(Entity, Option<Marker>)> {
        if !self.lanes.iter().any(|(entity, ..)| self.hit.contains(location, entity)) { return None; }
        // 菱形和文字位于轨道上方。只把这些子节点归还给自己的轨道，覆盖的菜单仍拦截输入。
        let hit = self.hit.target_at(location, |entity| self.lane_of(entity).is_some())?;
        let marker = std::iter::once(hit).chain(self.parents.iter_ancestors(hit))
            .find_map(|entity| self.markers.get(entity).ok().copied());
        Some((self.lane_of(hit)?, marker))
    }
}

fn valid_row(panel: &PanelState, lane: Lane, target: Target) -> bool {
    panel.identity.is_some() && target.identity == panel.identity && match lane.0 {
        Some(slot) => panel.rows.get(slot).is_some_and(|row| Some(row.id) == target.row && row.selectable),
        None => target.row.is_none(),
    }
}

fn snap(value: f32, fps: u32) -> f32 {
    let fps = fps.max(1) as f32;
    (value * fps).round() / fps
}

impl Capture {
    fn cancel(self, host: Host, commands: &mut MessageWriter<PanelInput>) {
        if host == Host::Cinematic && matches!(self.gesture, Gesture::Move) {
            commands.write(PanelInput { host, identity: self.target.identity.unwrap(), command: Command::PreviewMove(None) });
        }
    }

    fn update(self, host: Host, panel: &PanelState, preview: &mut DragPreview, at: Vec2, release: bool) -> Option<Command> {
        let view = panel.viewport;
        let time = cursor_time(view.start, view.span, at.x).max(0.0);
        let seconds = host == Host::Cinematic;
        let round = |value| if seconds { value } else { snap(value, panel.fps) };
        match self.gesture {
            Gesture::Scrub => Some(Command::Seek(round(time))),
            Gesture::Deselect => None,
            Gesture::Move => {
                // 以逻辑像素过滤点击抖动。编帧使用整帧，演出保持秒级位置与持续时间。
                let delta = at.x - self.origin.x;
                let next = if (delta * self.size.x).abs() < 4.0 { 0.0 } else { round(delta * view.span) };
                let changed = next != preview.delta;
                preview.delta = next;
                if release && next != 0.0 { Some(Command::MoveKeys(next)) }
                else if seconds && (release || changed) { Some(Command::PreviewMove((!release).then_some(next))) }
                else { None }
            }
            Gesture::Box { first, additive } => {
                let end_row = (first as f32 + 0.5 + at.y * self.size.y / ROW_HEIGHT)
                    .floor().clamp(0.0, panel.rows.len().saturating_sub(1) as f32) as usize;
                let (top, bottom) = (first.min(end_row), first.max(end_row));
                let origin = cursor_time(view.start, view.span, self.origin.x).max(0.0);
                let (start, end) = (origin.min(time), origin.max(time));
                preview.area = Some((top, bottom, start, end));
                release.then(|| Command::SelectRange {
                    rows: panel.rows[top..=bottom].iter().filter(|row| row.selectable && matches!(row.id, RowId::Track(_))
                        && row.keys.as_ref().is_some_and(|keys| !keys.visible(start, end).is_empty()))
                        .map(|row| row.id).collect(),
                    start, end, additive,
                })
            }
        }
    }
}

const SHORTCUTS: [(KeyCode, bool, bool, Action); 5] = [
    (KeyCode::KeyC, true, false, Action::Copy), (KeyCode::KeyV, true, false, Action::Paste),
    (KeyCode::Delete, false, false, Action::DeleteKeys), (KeyCode::KeyI, false, false, Action::InsertKey),
    (KeyCode::Space, false, false, Action::Play),
];

fn document_shortcut(
    keys: &ButtonInput<KeyCode>,
    events: Option<&bevy::ecs::message::Messages<bevy::input::keyboard::KeyboardInput>>,
    settings: Option<&EditorSettings>,
    shared: bool,
) -> Option<(KeyCode, EditorShortcutAction)> {
    use EditorShortcutAction::{Redo, Save, Undo};
    let defaults = EditorKeyBindings::default();
    let bindings = settings.map_or(&defaults, |settings| &settings.editor_keybindings);
    for action in [Save, Undo, Redo] {
        if action == Save && !shared {
            continue;
        }
        if let Some(binding) = bindings.get(action).filter(|binding| binding.just_pressed(keys, events)) {
            return Some((binding.key, action));
        }
    }
    // 仅在默认重做键仍生效且没有其他命令占用时兼容 Ctrl+Shift+Z。
    let legacy_redo = EditorKeyBinding { key: KeyCode::KeyZ, control: true, shift: true, alt: false };
    (legacy_redo.just_pressed(keys, events) && bindings.get(Redo) == defaults.get(Redo)
        && EditorShortcutAction::ALL.into_iter().all(|action| bindings.get(action) != Some(legacy_redo)))
        .then_some((legacy_redo.key, Redo))
}

pub(super) fn interact(
    mut panels: Query<(Entity, &Host, &mut PanelState, &mut DragPreview, &InheritedVisibility)>,
    controls: Controls,
    mut events: MessageReader<PointerInput>,
    mut keys: Option<ResMut<ButtonInput<KeyCode>>>,
    settings: Option<Res<EditorSettings>>,
    mouse: Option<Res<ButtonInput<MouseButton>>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut guard: ResMut<SceneEditorNumericScrubMouseGuard>,
    mut ownership: ResMut<TimelineDockPointer>,
    mut capture: Local<Option<Capture>>,
    mut commands: MessageWriter<PanelInput>,
) {
    let focused = windows.single().is_ok_and(|window| window.focused);
    let escape = keys.as_ref().is_some_and(|keys| keys.just_pressed(KeyCode::Escape));
    let ctrl = keys.as_ref().is_some_and(|keys| keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]));
    let blocked = ownership.owned_this_frame || guard.blocked();
    let mut occupied = capture.is_some();

    // 在没有鼠标消息的帧也检查片段、轨道及编辑权限。失焦、切标签或行复用会撤销临时预览。
    if let Some(active) = *capture {
        let keep = panels.get_mut(active.panel).is_ok_and(|(_, host, mut panel, mut preview, visible)| {
            let keep = focused && !escape && visible.get() && panel.can_start && panel.can_seek
                && (panel.editable || matches!(active.gesture, Gesture::Scrub))
                && controls.hit.has_visible_layout(active.lane)
                && controls.lanes.get(active.lane).is_ok_and(|(_, _, lane, target, node)|
                    *target == active.target && valid_row(&panel, *lane, *target)
                        && node.size() * node.inverse_scale_factor() == active.size);
            if !keep {
                active.cancel(*host, &mut commands);
                *preview = DragPreview::default();
            }
            panel.mouse_owned = true;
            panel.held |= keep;
            keep
        });
        if !keep { *capture = None; }
    }

    if focused && !escape {
        for (_, host, mut panel, _, visible) in &mut panels {
            let Some(identity) = panel.identity.filter(|_| visible.get()) else { continue; };
            let mut send = |command| { commands.write(PanelInput { host: *host, identity, command }); };
            // 导航已按真实可见的帧尺、名称列和轨道判定悬停。姿势工具与属性栏保留自己的按键。
            if panel.allow_shortcuts && panel.wheel_owned && let Some(keys) = keys.as_deref_mut() {
                if *host != Host::Cinematic
                    && let Some((key, action)) = document_shortcut(keys, controls.key_events.as_deref(), settings.as_deref(), panel.shared_document_commands) {
                    // 空历史、只读或忙碌时仍消费边沿，保护同屏场景的历史。
                    keys.clear_just_pressed(key);
                    if !blocked && !occupied {
                        if panel.shared_document_commands {
                            send(Command::DocumentShortcut(action));
                        } else if panel.can_start {
                            let history = if action == EditorShortcutAction::Undo { Action::Undo } else { Action::Redo };
                            if let Some(command) = panel.action_command(history) {
                                send(command);
                            }
                        }
                    }
                }
                for (key, control, shift, action) in SHORTCUTS {
                    if (*host != Host::Cinematic || action == Action::Play)
                        && (EditorKeyBinding { key, control, shift, alt: false }).just_pressed(keys, controls.key_events.as_deref()) {
                        // 忙碌或只读的时间轴也消费本地按键，防止 Delete 或撤销落入场景。
                        keys.clear_just_pressed(key);
                        if !blocked && !occupied && panel.can_start && let Some(cmd) = panel.action_command(action) {
                            send(cmd);
                        }
                    }
                }
            }
            if blocked || occupied || !panel.can_start { continue; }
            for (_, target, click, button, row_button) in controls.buttons.iter().filter(|(id, ..)| *id == host) {
                if !click.is_clicked() || target.identity != Some(identity) { continue; }
                let command = if let Some(button) = button {
                    panel.action_command(button.0)
                } else if let Some(button) = row_button && let Some(row) = panel.rows.get(button.slot)
                    && target.row == Some(row.id) && button.row == target.row
                    && (row.selectable || button.disclosure)
                    && (!button.disclosure || row.expanded.is_some()) {
                    Some(Command::SelectRow { row: row.id, disclosure: button.disclosure, additive: ctrl })
                } else { None };
                if let Some(cmd) = command {
                    send(cmd);
                    // 释放按钮仍属于面板，场景拾取和同帧其他鼠标入口须等下一次独立点击。
                    panel.mouse_owned = true;
                    occupied = true;
                    break;
                }
            }
        }
    }

    for event in events.read().filter(|event| event.pointer_id == PointerId::Mouse) {
        if let Some(active) = *capture {
            let Ok((_, host, mut panel, mut preview, ..)) = panels.get_mut(active.panel) else { continue; };
            let release = matches!(event.action, PointerAction::Release(PointerButton::Primary));
            if matches!(event.action, PointerAction::Cancel) {
                active.cancel(*host, &mut commands);
                *preview = DragPreview::default();
                panel.held = false;
                *capture = None;
            } else if release || matches!(event.action, PointerAction::Move { .. }) {
                let at = controls.hit.normalized(&event.location, active.lane);
                if let Some(at) = at && let Some(command) = active.update(*host, &panel, &mut preview, at, release) {
                    commands.write(PanelInput { host: *host, identity: active.target.identity.unwrap(), command });
                }
                if at.is_none() { active.cancel(*host, &mut commands); }
                if release || at.is_none() {
                    *preview = DragPreview::default();
                    panel.held = false;
                    *capture = None;
                }
            }
            continue;
        }
        if !focused || escape || blocked || occupied || !matches!(event.action, PointerAction::Press(PointerButton::Primary))
            || mouse.as_ref().is_some_and(|mouse| [MouseButton::Right, MouseButton::Middle].into_iter()
                .any(|button| mouse.pressed(button) || mouse.just_released(button))) { continue; }
        let Some((entity, hit)) = controls.lane_at(&event.location) else { continue; };
        let Ok((_, host, lane, target, node)) = controls.lanes.get(entity) else { continue; };
        let Some((panel_entity, _, mut panel, mut preview, visible)) = panels.iter_mut().find(|(_, id, ..)| *id == host) else { continue; };
        if !visible.get() || !panel.can_start || !panel.can_seek || !valid_row(&panel, *lane, *target) { continue; }
        let Some(origin) = controls.hit.normalized(&event.location, entity) else { continue; };
        let size = node.size() * node.inverse_scale_factor();
        let time = cursor_time(panel.viewport.start, panel.viewport.span, origin.x).max(0.0);
        let identity = target.identity.unwrap();
        let mut send = |command| { commands.write(PanelInput { host: *host, identity, command }); };
        let cinematic = *host == Host::Cinematic;
        let gesture = if let Some(slot) = lane.0.filter(|_| panel.editable) {
            let row = &panel.rows[slot];
            let key = row.keys.as_ref().and_then(|keys| {
                // 持续条、动作标签和分镜可以直接命中已显示的标记，仍核对当前行与数据身份。
                let drawn = if cinematic { hit.filter(|marker| marker.row_id == Some(row.id))
                    .and_then(|marker| marker.index.filter(|&i| i < keys.len() && marker.time == Some(keys.time(i)))) }
                    else { None };
                let i = drawn.or_else(|| keys.nearest(time, 8.0 / size.x * panel.viewport.span))?;
                Some((i, keys.time(i), keys.selected(i)))
            });
            if let Some((index, time, selected)) = key {
                let additive = ctrl && !cinematic;
                send(Command::PickKey { row: row.id, index, time, additive });
                // Ctrl 减选后仍占有该次鼠标，但拖开不能带走留在选区的其他键。
                if additive && selected { Gesture::Deselect } else { Gesture::Move }
            } else if cinematic {
                Gesture::Scrub
            } else {
                if panel.playing { send(Command::Seek(panel.position)); }
                Gesture::Box { first: slot, additive: ctrl }
            }
        } else { Gesture::Scrub };
        let active = Capture { panel: panel_entity, lane: entity, target: *target, origin, size, gesture };
        if let Some(command) = active.update(*host, &panel, &mut preview, origin, false) { send(command); }
        preview.holding = true;
        panel.held = true;
        panel.mouse_owned = true;
        occupied = true;
        *capture = Some(active);
    }
    // 丢失原始 release 的窗口不提交批量移动，下一次点击可以重新捕获。
    if mouse.as_ref().is_some_and(|mouse| !mouse.pressed(MouseButton::Left)) && let Some(active) = capture.take()
        && let Ok((_, host, mut panel, mut preview, ..)) = panels.get_mut(active.panel) {
        active.cancel(*host, &mut commands);
        *preview = DragPreview::default();
        panel.held = false;
    }
    if occupied {
        ownership.owned_this_frame = true;
        guard.advance(true, false, false);
    }
}
