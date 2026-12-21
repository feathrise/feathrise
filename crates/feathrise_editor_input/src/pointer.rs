//! 鼠标由手势开始帧持有到全部按键释放后的首个空闲帧。

use bevy::prelude::*;
use feathrise_editor_core::SceneEditorNumericScrubMouseGuard;
use feathrise_editor_scene_model::workbench::WorkbenchHostPageState;

/// PreUpdate 即隔离浮层新手势和模态、文件键盘边沿，目录读者早于 Update 总鼠标门。
pub fn claim(guard: &mut SceneEditorNumericScrubMouseGuard, mouse: &ButtonInput<MouseButton>, hovered: bool, exclusive: bool) {
    guard.floating_panel_hovered = hovered;
    if exclusive || (hovered && mouse.get_just_pressed().next().is_some()) {
        guard.advance(true, false, false);
    }
}

pub fn advance(guard: &mut SceneEditorNumericScrubMouseGuard, mouse: &ButtonInput<MouseButton>, captured: bool) {
    let any_button_pressed = [MouseButton::Left, MouseButton::Right, MouseButton::Middle]
        .into_iter()
        .any(|button| mouse.pressed(button)); // 主键松开但第二键仍按住时继续阻塞。
    let any_button_released = [MouseButton::Left, MouseButton::Right, MouseButton::Middle]
        .into_iter()
        .any(|button| mouse.just_released(button)); // 最后一枚键的release帧仍丢弃UI与世界输入。
    guard.advance(captured, any_button_pressed, any_button_released);
}

/// 仅供没有`Changed`查询或`MessageReader`的世界作者系统使用的轻量运行条件。
pub fn scene_editor_numeric_scrub_mouse_available(
    guard: Res<SceneEditorNumericScrubMouseGuard>, // 读取本帧已经推进完成的统一门。
    host_page: Option<Res<WorkbenchHostPageState>>,
) -> bool {
    !guard.blocked() && !host_page.as_ref().is_some_and(|page| page.active || page.menu_open)
    // 开始页只阻断世界作者输入；不占模态鼠标门，原设置入口仍能正常打开。
}
