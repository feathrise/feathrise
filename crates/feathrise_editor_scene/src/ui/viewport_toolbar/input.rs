//! 视口方向、投影与取景对两种来源走同一控制器。

use bevy::{prelude::*, ui::InteractionDisabled};
use feathrise_editor_ui::EditorButtonClick;

use crate::{
    components::SceneEditorActionButton,
    resources::SceneEditorNumericScrubMouseGuard,
    types::{EditorAction, EditorView},
    ui::action_availability::EditorActionInputs,
    viewport::{components::ViewportHost, context::Views, navigation::NavigationGate},
};

pub(super) fn handle(
    mut views: Views,
    inputs: EditorActionInputs,
    gate: NavigationGate,
    guard: Option<Res<SceneEditorNumericScrubMouseGuard>>,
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
