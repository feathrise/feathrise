//! 固定文件栏、文件窗口和专业文档共用真实窗口输入。只有验收和测试构建可调用。
pub mod evidence;

use crate::fixed::{components::ProjectBrowserContent, resources::ProjectBrowserState};
use bevy::{
    input::{ButtonState, keyboard::{Key, KeyboardInput}, mouse::MouseButtonInput},
    math::DVec2,
    prelude::*,
    window::{PrimaryWindow, WindowEvent, WindowFocused},
};
use feathrise_editor_ui::UiInteraction;

pub fn key_state(world: &mut World, window: Entity, key_code: KeyCode, logical_key: Key, state: ButtonState) {
    window_event(world, KeyboardInput { window, key_code, logical_key, state, repeat: false, text: None });
}

/// 与真实窗口后端一致，验收输入同时投递独立输入事件和聚合窗口事件。
pub fn window_event(world: &mut World, event: impl Message + Clone + Into<WindowEvent>) {
    let window_event: WindowEvent = event.clone().into();
    world.write_message(window_event);
    world.write_message(event);
}

pub fn fixture_focus(world: &mut World) {
    let mut windows = world.query_filtered::<(Entity, &mut Window), With<PrimaryWindow>>();
    let Ok((entity, mut window)) = windows.single_mut(world) else { return; };
    if !window.focused {
        // 内部键鼠走正式焦点门。恢复夹具窗口状态时与窗口后端一样同时投递两种焦点事件。
        window.focused = true;
        window_event(world, WindowFocused { window: entity, focused: true });
    }
}

pub fn fixed_blank_position(world: &mut World) -> Option<DVec2> {
    let view = world.get_resource::<ProjectBrowserState>()?.view;
    let entity = visible(world, |page: &ProjectBrowserContent| page.0 == view)?;
    let node = world.get::<ComputedNode>(entity)?;
    let center = world.get::<UiGlobalTransform>(entity)?.translation;
    // 路径栏在滚动区外，正文顶部摘要没有行交互，可用于验证空白右键。
    Some((center - node.size() * 0.5 + Vec2::new(18., 8.)).as_dvec2())
}

pub fn right_click(world: &mut World, pending: &mut Option<(DVec2, u8)>, window: Entity, position: DVec2) -> bool {
    pointer_click(world, pending, window, position, MouseButton::Right)
}

pub fn pointer_click(
    world: &mut World, pending: &mut Option<(DVec2, u8)>, window: Entity, position: DVec2, button: MouseButton,
) -> bool {
    let (position, frame) = *pending.get_or_insert((position, 0));
    move_cursor(world, window, position);
    match frame {
        0 => {}
        1 => window_event(world, MouseButtonInput { window, button, state: ButtonState::Pressed }),
        2 => window_event(world, MouseButtonInput { window, button, state: ButtonState::Released }),
        _ => { *pending = None; return true; }
    }
    *pending = Some((position, frame + 1));
    false
}

pub fn visible<C: Component>(world: &mut World, predicate: impl Fn(&C) -> bool) -> Option<Entity> {
    world.query::<(Entity, &C, &ComputedNode, &InheritedVisibility)>().iter(world)
        .find(|(_, component, node, visibility)| predicate(component) && node.size().min_element() > 1. && visibility.get())
        .map(|(entity, ..)| entity)
}

pub fn click(world: &mut World, pending: &mut Option<(Entity, bool)>, window: Entity, target: Option<Entity>) -> bool {
    let Some(entity) = target else { release_pending_click(world, pending, window); return false; };
    if pending.is_some_and(|(previous, _)| previous != entity) {
        release_pending_click(world, pending, window);
        return false;
    }
    let Some(position) = world.get::<UiGlobalTransform>(entity).map(|transform| transform.translation.as_dvec2()) else {
        release_pending_click(world, pending, window);
        return false;
    };
    move_cursor(world, window, position);
    match *pending {
        None => *pending = Some((entity, false)),
        Some((_, false)) if world.get::<UiInteraction>(entity) == Some(&UiInteraction::Hovered) => {
            mouse(world, window, ButtonState::Pressed); *pending = Some((entity, true));
        }
        Some((_, true)) if world.get::<UiInteraction>(entity) == Some(&UiInteraction::Pressed) => {
            mouse(world, window, ButtonState::Released); *pending = None; return true;
        }
        _ => {}
    }
    false
}

pub fn raw_click(world: &mut World, pending: &mut Option<(Entity, bool)>, window: Entity, entity: Entity) -> bool {
    if pending.is_some_and(|(previous, _)| previous != entity) {
        release_pending_click(world, pending, window);
        return false;
    }
    let Some(position) = world.get::<UiGlobalTransform>(entity).map(|transform| transform.translation.as_dvec2()) else {
        release_pending_click(world, pending, window);
        return false;
    };
    move_cursor(world, window, position);
    match *pending {
        None => *pending = Some((entity, false)),
        Some((_, false)) => { mouse(world, window, ButtonState::Pressed); *pending = Some((entity, true)); }
        Some((_, true)) => { mouse(world, window, ButtonState::Released); *pending = None; return true; }
    }
    false
}

fn release_pending_click(world: &mut World, pending: &mut Option<(Entity, bool)>, window: Entity) {
    // 布局重挂或目标换绑不能遗留内部按住状态；先收口旧Press，再允许后续帧重新定位。
    if pending.take().is_some_and(|(_, pressed)| pressed) { mouse(world, window, ButtonState::Released); }
}

pub fn mouse(world: &mut World, window: Entity, state: ButtonState) {
    window_event(world, MouseButtonInput { window, button: MouseButton::Left, state });
}

pub fn move_cursor(world: &mut World, window: Entity, physical: DVec2) {
    // 窗口后端只能把光标放到物理像素。先取整再同时发布窗口值和事件，
    // 避免半像素合成 Press 随后的系统回报被误认为用户移动（高 DPI 分隔条复验）。
    let physical = physical.round();
    let mut target = world.get_mut::<Window>(window).unwrap();
    // 验收只回放 Bevy 的输入。写入命中坐标时不触发 Changed<Window>，避免后端请求移动系统光标。
    target.bypass_change_detection().set_physical_cursor_position(Some(physical));
    let position = physical.as_vec2() / target.scale_factor();
    window_event(world, CursorMoved { window, position, delta: None });
}

#[test]
fn replayed_cursor_updates_ui_without_requesting_a_system_warp() {
    let mut app = App::new();
    app.add_message::<CursorMoved>().add_message::<WindowEvent>();
    let world = app.world_mut();
    let window = world.spawn(Window::default()).id();
    world.clear_trackers();
    move_cursor(world, window, DVec2::new(12.4, 22.6));

    let target = world.entity(window).get_ref::<Window>().unwrap();
    let point = Vec2::new(12.0, 23.0);
    assert_eq!(target.physical_cursor_position(), Some(point));
    let expected = point / target.scale_factor();
    assert!(world.resource::<Messages<CursorMoved>>().iter_current_update_messages()
        .any(|e| e.window == window && e.position == expected));
    assert!(world.resource::<Messages<WindowEvent>>().iter_current_update_messages()
        .any(|e| matches!(e, WindowEvent::CursorMoved(m) if m.window == window && m.position == expected)));
    assert!(!target.is_changed(), "回放事件不能让窗口后端移动系统鼠标");
}
