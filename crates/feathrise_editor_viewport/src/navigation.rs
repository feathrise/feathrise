//! 三维画布共用捕获、旋转、平移和缩放。文档只负责判断当前画布能否接收事件。

use bevy::prelude::*;
use feathrise_editor_core::viewport::{
    NavigationCanvas, NavigationCapture, NavigationFrame, ViewportDrag, ViewportView,
};

pub(super) fn navigate(frame: &mut NavigationFrame, canvas: NavigationCanvas, view: &mut ViewportView) -> NavigationCapture {
    let NavigationCanvas { entity, host, generation, hovered, height } = canvas;
    let next = &mut frame.state;
    let mouse = frame.mouse;
    let held = next.drag.filter(|drag| drag.canvas == entity);
    if next.drag.is_none() && hovered {
        let pressed = [MouseButton::Left, MouseButton::Right, MouseButton::Middle];
        for button in [MouseButton::Right, MouseButton::Middle] {
            if mouse.just_pressed(button)
                && !pressed.into_iter().any(|other| {
                    other != button && (mouse.pressed(other) || mouse.just_released(other))
                })
            {
                next.drag = Some(ViewportDrag { canvas: entity, host, button, generation });
                frame.wheel_owner = Some(entity);
            }
        }
    }
    let drag = next.drag.filter(|drag| drag.canvas == entity);
    let wheel_owned = frame.wheel_owner.map_or(hovered && !frame.timeline_wheel, |owner| owner == entity);
    if wheel_owned && frame.wheel != 0.0 {
        next.wheel_captured = true;
        frame.wheel_owner = Some(entity);
        view.zoom(frame.wheel);
    }
    if let Some(held) = held
        && (mouse.pressed(held.button) || mouse.just_released(held.button))
    {
        match held.button {
            MouseButton::Right => view.orbit(frame.motion),
            MouseButton::Middle => view.pan(frame.motion, height),
            _ => {}
        }
    }
    if let Some(drag) = drag {
        next.captured = true;
        if !mouse.pressed(drag.button) {
            next.drag = None;
        }
    }
    NavigationCapture { button: drag.map(|drag| drag.button), wheel_owned }
}
