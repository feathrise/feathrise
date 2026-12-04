//! 视口方向、投影与取景对两种来源走同一控制器。

use bevy::{ecs::{resource::IsResource, world::EntityRef}, prelude::*, ui::InteractionDisabled};
use feathrise_editor_ui::EditorButtonClick;

use crate::{
    components::{SceneEditorActionButton, SceneEditorCamera},
    resources::SceneEditorNumericScrubMouseGuard,
    types::{EditorAction, EditorView},
    ui::action_availability::EditorActionInputs,
    viewport::{
        author_wind_preview, author_wind_preview_playing, components::ViewportHost, context::Views,
        navigation::NavigationGate,
    },
};

pub(super) fn handle(
    mut commands: Commands,
    mut views: Views,
    inputs: EditorActionInputs,
    gate: NavigationGate,
    guard: Option<Res<SceneEditorNumericScrubMouseGuard>>,
    // Bevy 将资源存为实体组件，整实体读取须排除 Views 借用的可变资源。
    cameras: Query<EntityRef, (With<SceneEditorCamera>, Without<IsResource>)>,
    buttons: Query<
        (
            &SceneEditorActionButton,
            &ViewportHost,
            &EditorButtonClick,
            Has<InteractionDisabled>,
        ),
        Changed<EditorButtonClick>,
    >,
) {
    if gate.blocked()
        || views.rigging_owns_mouse()
        || guard.as_ref().is_some_and(|guard| guard.blocked())
    {
        return;
    }
    let availability = inputs.snapshot(views.editor(), views.scene_viewport());
    for (button, host, click, disabled) in &buttons {
        if disabled
            || !click.is_clicked()
            || !views.available(*host)
            || (*host == ViewportHost::Scene && availability.reason(button.0).is_some())
        {
            continue;
        }
        let direction = match button.0 {
            EditorAction::ViewPerspective => Some(EditorView::Perspective),
            EditorAction::ViewTop => Some(EditorView::Top),
            EditorAction::ViewFront => Some(EditorView::Front),
            EditorAction::ViewSide => Some(EditorView::Side),
            EditorAction::ToggleOrthographic => {
                if let Some(mut view) = views.view(*host) {
                    view.orthographic = !view.orthographic;
                    views.set_view(*host, view);
                }
                None
            }
            EditorAction::ToggleWindPreview if *host == ViewportHost::Scene => {
                let Some(camera) = views.camera(*host).and_then(|camera| cameras.get(camera).ok())
                else { continue; };
                let Some(playing) = author_wind_preview_playing(camera) else { continue; };
                // 只切换当前作者相机的播放标记，保留风摆相位，让关停时停在当前画面。
                commands.entity(camera.id()).try_insert(author_wind_preview(!playing));
                None
            }
            EditorAction::FocusSelected => {
                views.focus(*host, true);
                None
            }
            EditorAction::FrameScene => {
                views.focus(*host, false);
                None
            }
            _ => continue,
        };
        if let Some(direction) = direction
            && let Some(mut view) = views.view(*host)
        {
            view.set_direction(direction, views.front_yaw(*host));
            views.set_view(*host, view);
        }
        views.capture_click(*host);
        return;
    }
}
