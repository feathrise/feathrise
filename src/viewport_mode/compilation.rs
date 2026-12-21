//! 两种3D模式共用原启动按钮的停止交互与表现；工程3D可在真实收口后明确切回作者3D。

use super::{RequestViewportMode, ViewportMode, ViewportModeState, components::{LaunchStatus, LaunchStopDisabled},
    resources::CompilationReturn};
use bevy::{prelude::*, ui::InteractionDisabled};
use feathrise_editor_core::{ProjectLaunchButton, ProjectLaunchIcon, ProjectLaunchInterruption, ProjectLaunchLabel, ProjectLaunchSettings};
use feathrise_editor_embedded_preview::cancel_waiting_saved_play;
use feathrise_editor_scene::standalone::{StandaloneEditorMode, current_saved_play_request};
use feathrise_editor_ui::{EditorButtonClick, colors};

pub(super) fn stop_and_return(world: &mut World) -> bool {
    stop(world, true)
}

fn stop(world: &mut World, return_to_editor: bool) -> bool {
    if world.resource::<ViewportModeState>().selected != ViewportMode::EmbeddedWorld
        || world.get_resource::<crate::native_plugins::management::PluginManagerState>().is_some_and(|plugins|plugins.captures_input())
        || world.get_resource::<crate::workspace_ui::AboutState>().is_some_and(|about|about.captures_input())
        || crate::project_export::ui::captures_input(world) { return false; }
    let revision = world.resource::<ViewportModeState>().revision;
    let pending = world.get_resource::<CompilationReturn>().is_some_and(|intent|intent.selection_revision == Some(revision));
    if !pending && !crate::embedded_viewport::stop_compilation(world) { return false; }
    let mut intent = world.resource_mut::<CompilationReturn>();
    if !pending { *intent = CompilationReturn { selection_revision:Some(revision), return_to_editor }; }
    // 停止过程中仍可明确选择编辑器3D；升级原意图即可，不能对已取消的控制牌再次启动任务。
    intent.return_to_editor |= return_to_editor;
    let returning = intent.return_to_editor;
    world.resource_mut::<ViewportModeState>().status = if returning {
        "正在停止编译；后台任务退出后返回编辑器 3D"
    } else { "正在停止编译；后台任务退出后保留工程 3D" }.into();
    true
}

/// 必须先于原场景按钮分派消费边沿，否则同一按钮会把停止误作预览或关闭作者界面。
pub(super) fn input(world: &mut World) {
    use ProjectLaunchInterruption::*;
    let projected = world.get_resource::<ProjectLaunchInterruption>().copied().unwrap_or_default();
    // 已显示的停止按钮固定表达取消意图，同帧出现进程回执或任务结束也不能把它当作启动。
    let phase = match projected {
        CanStopWaitingLaunch(_) | CanStopLaunch | StoppingLaunch => projected,
        _ => project_compilation_phase(world),
    };
    if phase == None { return; }
    let buttons: Vec<_> = world.query_filtered::<(Entity, &EditorButtonClick), With<ProjectLaunchButton>>()
        .iter(world).filter_map(|(entity, click)| click.is_clicked().then_some(entity)).collect();
    let blocked = world.get_resource::<feathrise_editor_core::EditorHostOverlay>().is_some_and(|overlay|overlay.active)
        || world.get_resource::<crate::native_project_close::NativeProjectCloseState>().is_some_and(|close|close.captures_input())
        || world.get_resource::<crate::project_export::ui::ExportOverlayState>().is_some_and(|export|export.captures_input())
        || world.get_resource::<crate::native_plugins::management::PluginManagerState>().is_some_and(|plugins|plugins.captures_input())
        || world.get_resource::<crate::workspace_ui::AboutState>().is_some_and(|about|about.captures_input())
        || world.get_resource::<super::BuildProfileMenuState>().is_some_and(|menu|menu.captures_input());
    let mut clicked = false;
    for button in buttons {
        let allowed = visible(world, button) && world.get::<InteractionDisabled>(button).is_none();
        if let Some(mut click) = world.get_mut::<EditorButtonClick>(button) { click.invalidate(); }
        clicked |= allowed;
    }
    if !clicked || blocked { return; }
    match phase {
        CanStopCompilation => { stop(world, false); }
        CanStopWaitingLaunch(revision) => cancel_waiting_saved_play(world, revision),
        CanStopLaunch => {
            let mut request = current_saved_play_request(world, world.resource::<ProjectLaunchSettings>().profile);
            request.stop_only = true;
            world.write_message(request);
        }
        _ => {}
    }
}

/// 只停止时不发布模式请求；明确切回才重放目标，清理失败继续由原门阻止。
pub(super) fn return_when_stopped(world: &mut World) {
    let Some(revision) = world.resource::<CompilationReturn>().selection_revision else { return; };
    let state = world.resource::<ViewportModeState>();
    if state.selected != ViewportMode::EmbeddedWorld || state.revision != revision {
        *world.resource_mut::<CompilationReturn>() = default();
        return;
    }
    if world.get_resource::<crate::embedded_viewport::EmbeddedStatus>().is_some_and(|status| status.active)
        || super::systems::blocked_reason(world, ViewportMode::SavedWorld).is_some() { return; }
    let returning = world.resource::<CompilationReturn>().return_to_editor;
    *world.resource_mut::<CompilationReturn>() = default();
    if returning {
        world.write_message(RequestViewportMode(ViewportMode::SavedWorld));
    } else {
        world.resource_mut::<ViewportModeState>().status = "工程3D编译已停止；点击“预览”可重试".into();
    }
}

fn project_compilation_phase(world: &World) -> ProjectLaunchInterruption {
    use ProjectLaunchInterruption::*;
    if world.resource::<ViewportModeState>().selected != ViewportMode::EmbeddedWorld { return None; }
    if world.resource::<CompilationReturn>().selection_revision.is_some() { StoppingCompilation }
    else if crate::embedded_viewport::can_stop_compilation(world) { CanStopCompilation }
    else { None }
}

/// 原64像素按钮复用同一个图标槽；四字文案沿用不带图标的紧凑布局。
pub(super) fn present(world: &mut World) {
    use ProjectLaunchInterruption::*;
    let interruption = match world.resource::<ViewportModeState>().selected {
        ViewportMode::EmbeddedWorld => project_compilation_phase(world),
        ViewportMode::SavedWorld => {
            if world.get_resource::<crate::native_play::NativePlayStatus>()
                .is_some_and(|status| status.active && status.stopping_preparation) { StoppingLaunch }
            else if crate::native_play::saved_launch_preparing(world) { CanStopLaunch }
            else {
                world.get_resource::<StandaloneEditorMode>()
                    .and_then(StandaloneEditorMode::pending_launch_revision)
                    .map_or(None, CanStopWaitingLaunch)
            }
        }
    };
    let stopping = matches!(interruption, StoppingLaunch | StoppingCompilation);
    let changed = *world.resource::<ProjectLaunchInterruption>() != interruption;
    world.resource_mut::<ProjectLaunchInterruption>().set_if_neq(interruption);
    let label = interruption.action_label().unwrap_or_else(||world.resource::<ProjectLaunchSettings>().action_label());
    let label = world.get_resource::<feathrise_editor_ui::localization::EditorLocale>()
        .copied().unwrap_or_default().editor_label(label);
    for mut text in world.query_filtered::<&mut Text, With<ProjectLaunchLabel>>().iter_mut(world) {
        if text.as_str() != label { **text = label.into(); }
    }
    let buttons: Vec<_> = world.query_filtered::<Entity, With<ProjectLaunchButton>>().iter(world).collect();
    for button in buttons {
        // 同一按钮的动作或目标换代后，作废此前按下，释放只能对应原动作和目标。
        if changed && let Some(mut click) = world.get_mut::<EditorButtonClick>(button) { click.invalidate(); }
        let owned = world.get::<LaunchStopDisabled>(button).is_some();
        if stopping && world.get::<InteractionDisabled>(button).is_none() {
            // 原场景表现系统可在Update撤销Close按钮的禁用；每帧布局前重投影，输入仍独立消费。
            world.entity_mut(button).insert((InteractionDisabled, LaunchStopDisabled));
        } else if !stopping && owned {
            world.entity_mut(button).remove::<(InteractionDisabled, LaunchStopDisabled)>();
        }
    }
    let (symbol, display, tint) = match interruption {
        None => ("▶", Display::Flex, colors::TEXT_GREEN),
        CanStopWaitingLaunch(_) | CanStopLaunch => ("■", Display::Flex, colors::TEXT_PRIMARY),
        _ => ("■", Display::None, colors::TEXT_PRIMARY),
    };
    for (mut text, mut node, mut color) in world
        .query_filtered::<(&mut Text, &mut Node, &mut TextColor), With<ProjectLaunchIcon>>().iter_mut(world) {
        if text.as_str() != symbol { **text = symbol.into(); }
        if node.display != display { node.display = display; }
        if color.0 != tint { color.0 = tint; }
    }
    // 等待亮段与停止按钮使用同一个启动阶段，代码采用不会点亮普通启动入口。
    let display = if matches!(interruption, CanStopWaitingLaunch(_) | CanStopLaunch) { Display::Flex } else { Display::None };
    for mut node in world.query_filtered::<&mut Node, With<LaunchStatus>>().iter_mut(world) {
        if node.display != display { node.display = display; }
    }
}

fn visible(world: &World, mut entity: Entity) -> bool {
    for _ in 0..128 {
        if world.get::<InheritedVisibility>(entity).is_some_and(|visibility|!visibility.get())
            || world.get::<Node>(entity).is_some_and(|node|node.display == Display::None) { return false; }
        let Some(parent) = world.get::<ChildOf>(entity) else { return true; };
        entity = parent.parent();
    }
    false
}

#[cfg(test)]
#[path = "compilation_tests.rs"]
mod tests;
