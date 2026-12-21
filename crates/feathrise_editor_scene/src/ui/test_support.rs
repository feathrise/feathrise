//! 场景 UI 离屏验收使用的真实指针输入。

use bevy::{
    camera::RenderTarget,
    input::{ButtonState, mouse::MouseButtonInput},
    prelude::*,
    window::{CursorMoved, WindowEvent, WindowRef},
};

/// 非原生窗口同时投递按键状态与聚合窗口消息，拾取与原 UI 控件共用同一次手势。
pub(super) fn provide_gpu_pointer(
    world: &mut World, window: Entity, camera: Entity, position: Vec2,
    button: Option<(MouseButton, ButtonState)>,
) -> RenderTarget {
    let position = {
        let mut window = world.get_mut::<Window>(window).unwrap();
        window.set_physical_cursor_position(Some(position.as_dvec2()));
        position / window.scale_factor()
    };
    let moved = CursorMoved { window, position, delta: None };
    world.write_message(moved.clone());
    world.write_message(WindowEvent::CursorMoved(moved));
    if let Some((button, state)) = button {
        let message = MouseButtonInput { window, button, state };
        world.write_message(message);
        world.write_message(WindowEvent::MouseButtonInput(message));
    }
    let mut target = world.get_mut::<RenderTarget>(camera).unwrap();
    std::mem::replace(&mut *target, RenderTarget::Window(WindowRef::Entity(window)))
}

/// 只在拾取时借用测试窗口，执行正式输入链，布局和渲染仍使用原离屏图像。
pub(super) fn gpu_pointer_frame(
    app: &mut App, window: Entity, camera: Entity, position: Vec2,
    button: Option<(MouseButton, ButtonState)>,
) {
    let world = app.world_mut();
    let target = provide_gpu_pointer(world, window, camera, position, button);
    world.run_schedule(First);
    world.run_schedule(PreUpdate);
    *world.get_mut::<RenderTarget>(camera).unwrap() = target;
}
