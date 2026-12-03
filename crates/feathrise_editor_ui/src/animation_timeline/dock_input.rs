//! 分隔条唯一输入控制器：按真实按下位置捕获，逐个采用有序移动及释放，兼容一帧内完整拖动。

use bevy::{
    camera::RenderTarget,
    picking::pointer::{PointerAction, PointerButton, PointerId, PointerInput},
    prelude::*,
    window::PrimaryWindow,
};
use feathrise_editor_core::{SceneEditorNumericScrubMouseGuard, animation_timeline::DockLayout};
use super::{Dock, DockSplitter, DockTarget};
use super::resources::{Capture, TimelineDockPointer};

#[cfg(test)]
mod tests;

pub struct TimelineDockInputPlugin;

impl Plugin for TimelineDockInputPlugin {
    fn build(&self, app: &mut App) {
        super::panel::install(app);
        app.init_resource::<DockLayout>()
            .init_resource::<TimelineDockPointer>()
            .init_resource::<SceneEditorNumericScrubMouseGuard>()
            .add_message::<PointerInput>()
            .add_message::<bevy::input::mouse::MouseWheel>()
            .add_systems(PreUpdate, input
                .after(bevy::ui::UiSystems::Focus)
                .after(crate::UiInteractionSystems::Sync)
                .before(crate::update_editor_button_clicks))
            .configure_sets(Update, (super::TimelineViewInputSet::Prepare,
                super::TimelineViewInputSet::Input, super::TimelineViewInputSet::Apply).chain())
            .add_systems(Update, super::view_input::input
                .in_set(super::TimelineViewInputSet::Input)
                .in_set(feathrise_editor_core::SceneEditorSystemSet::Input))
            .add_systems(PostUpdate, super::sync_ruler_gutter
                .after(bevy::ui::UiSystems::Prepare).before(bevy::ui::UiSystems::Layout));
    }
}

fn input(
    mut events: MessageReader<PointerInput>,
    mut pointer: ResMut<TimelineDockPointer>,
    mut layout: ResMut<DockLayout>,
    mut guard: ResMut<SceneEditorNumericScrubMouseGuard>,
    mouse: Option<Res<ButtonInput<MouseButton>>>,
    keys: Option<Res<ButtonInput<KeyCode>>>,
    numeric: Option<Res<crate::ActiveNumericInputScrub>>,
    windows: Query<(Entity, &Window), With<PrimaryWindow>>,
    hit: crate::UiPointerHit,
    splitters: Query<(Entity, &DockTarget, &ChildOf), With<DockSplitter>>,
    docks: Query<&ComputedNode, With<Dock>>,
) {
    pointer.owned_this_frame = pointer.capture.is_some();
    let window = windows.single().ok().filter(|(_, window)| window.focused);
    let canceled = keys.as_ref().is_some_and(|keys| keys.just_pressed(KeyCode::Escape));
    let valid = |capture: Capture| {
        window.is_some_and(|(id, window)| id == capture.window && window.scale_factor() == capture.window_scale)
            && splitters.get(capture.splitter).is_ok_and(|(_, target, parent)| {
                target.owner == Some(capture.owner) && target.revision == capture.revision
                    && parent.parent() == capture.dock && target.available.is_finite() && target.available > 0.0
            })
            && hit.has_visible_layout(capture.splitter)
            && docks.get(capture.dock).is_ok_and(|dock| !dock.is_empty() && dock.inverse_scale_factor() == capture.scale)
    };
    if pointer.capture.is_some_and(|capture| canceled || !valid(capture)) {
        pointer.capture = None;
        layout.cancel();
    }
    for event in events.read().filter(|event| event.pointer_id == PointerId::Mouse) {
        if let Some(capture) = pointer.capture {
            let Some((_, window)) = window else { continue; };
            let target = RenderTarget::Window(bevy::window::WindowRef::Entity(capture.window)).normalize(Some(capture.window));
            if target.as_ref() != Some(&event.location.target) || matches!(event.action, PointerAction::Cancel) {
                pointer.capture = None;
                layout.cancel();
                continue;
            }
            if matches!(event.action, PointerAction::Move { .. } | PointerAction::Release(PointerButton::Primary)) {
                let released = matches!(event.action, PointerAction::Release(_));
                let available = splitters.get(capture.splitter).unwrap().1.available;
                let y = event.location.position.y * window.scale_factor() as f32;
                if !layout.update(capture.owner, y, capture.scale, available, !released) || released {
                    pointer.capture = None;
                }
            }
        } else if !pointer.owned_this_frame && !canceled && !guard.blocked()
            && numeric.as_ref().is_none_or(|numeric| numeric.entity.is_none())
            && mouse.as_ref().is_none_or(|mouse| [MouseButton::Right, MouseButton::Middle].into_iter()
                .all(|button| !mouse.pressed(button) && !mouse.just_released(button)))
            && matches!(event.action, PointerAction::Press(PointerButton::Primary))
            && let Some((window_id, window)) = window
            // 普通点击只检查两个分隔条，落在候选区域内才沿 UI 栈核对遮挡。
            && splitters.iter().any(|(entity, target, _)| target.can_start && target.owner.is_some() && hit.contains(&event.location, entity))
            && let Some(splitter) = hit.target_at(&event.location, |entity| splitters.contains(entity))
            && let Ok((_, target, parent)) = splitters.get(splitter)
            && target.can_start && target.available.is_finite() && target.available > 0.0
            && let Some(owner) = target.owner
            && let Ok(dock) = docks.get(parent.parent())
        {
            let scale = dock.inverse_scale_factor();
            if !scale.is_finite() || scale <= 0.0 || dock.is_empty() { continue; }
            layout.begin(owner, event.location.position.y * window.scale_factor() as f32, dock.size().y * scale, scale);
            pointer.capture = Some(Capture { splitter, dock: parent.parent(), owner, revision: target.revision,
                window: window_id, window_scale: window.scale_factor(), scale });
            pointer.owned_this_frame = true;
        }
    }
    // 窗口后端丢失 release 时也要收口，不能留下永远捕获的分隔条。
    if pointer.capture.is_some() && mouse.as_ref().is_some_and(|mouse| !mouse.pressed(MouseButton::Left)) {
        pointer.capture = None;
        layout.cancel();
    }
    if pointer.owned_this_frame { guard.advance(true, false, false); }
}
