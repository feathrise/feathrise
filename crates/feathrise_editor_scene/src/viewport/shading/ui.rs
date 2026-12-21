//! 交互只在工作台仲裁焦点和手势，设置仍随当前文档保存。
use super::{components::*, resources::ShadingMenuState,types::ShadingAction};
use crate::viewport::{components::ViewportHost,context::Views,navigation::NavigationGate};
use bevy::{ecs::system::SystemParam,prelude::*};
use feathrise_editor_ui::EditorButtonClick;
#[cfg(test)]
pub(super) use feathrise_editor_viewport_session::testing::{setup,style,place_overlays};

#[derive(SystemParam)]
pub(crate) struct ShadingClicks<'w, 's> {
    buttons: Query<
        'w, 's,
        (Entity, &'static ShadingButton, &'static EditorButtonClick, Option<&'static ViewportHost>),
        Changed<EditorButtonClick>,
    >,
    nodes: Query<'w, 's, (&'static Node, Option<&'static ChildOf>)>,
}

impl ShadingClicks<'_, '_> {
    fn action(&self) -> Option<(ViewportHost, ShadingAction)> {
        self.buttons.iter().find_map(|(entity, button, click, owner)| {
            (click.is_clicked() && super::super::modes::controls_visible(entity, &self.nodes))
                .then_some((owner.copied().unwrap_or_default(), button.0))
        })
    }
}

pub(super) fn close_menu_escape(
    mut menu: ResMut<ShadingMenuState>,
    mut keyboard: Option<ResMut<ButtonInput<KeyCode>>>,
    views: Views,
    toolbar: Query<&ViewportHost, With<ShadingToolbarRoot>>,
) {
    let Some(owner) = menu.owner else { return; };
    if !views.available(owner) || !toolbar.iter().any(|host| *host == owner) {
        menu.owner = None;
    } else if let Some(keys) = keyboard.as_deref_mut() && keys.just_pressed(KeyCode::Escape) {
        menu.owner = None;
        keys.clear_just_pressed(KeyCode::Escape);
    }
}

pub(super) fn input(
    mut menu: ResMut<ShadingMenuState>,
    mut views: Views,
    gate: NavigationGate,
    mesh: Option<Res<crate::authoring::mesh_edit::MeshEditState>>,
    clicks: ShadingClicks,
) {
    if gate.blocked()
        || mesh.as_ref().is_some_and(|mesh| mesh.moving())
    {
        return;
    }
    if let Some((owner, action)) = clicks.action() && views.available(owner)
        && let Some(mut view) = views.view(owner)
    {
        menu.apply(owner, &mut view.shading, action);
        views.set_view(owner, view);
        views.capture_click(owner);
    }
}
