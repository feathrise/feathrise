//! 所有三维视口实例共用的鼠标控制器；内容来源只通过 Views 提供数据和可用性。

use super::{
    components::{ViewportCanvas, ViewportHost},
    context::Views,
};
use crate::{
    resources::SceneEditorNumericScrubMouseGuard,
    ui::asset_preview::types::{
        AssetPreviewAction, AssetPreviewDrag, AssetPreviewNavigationButton,
    },
};
use bevy::{
    ecs::system::SystemParam,
    input::mouse::{MouseMotion, MouseScrollUnit, MouseWheel},
    input_focus::InputFocus,
    prelude::*,
    ui::RelativeCursorPosition,
    window::PrimaryWindow,
};
use feathrise_editor_ui::{
    ActiveNumericInput, ActiveNumericInputScrub, EditorButtonClick, UiInteraction,
};

/// 一个鼠标只能捕获一个实例，移出画布后继续处理原手势，松键帧仍归原实例。
#[derive(Resource, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ViewportNavigationState {
    drag: Option<ViewportDrag>,
    captured: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ViewportDrag {
    canvas: Entity,
    host: ViewportHost,
    button: MouseButton,
    generation: u64,
}

impl ViewportNavigationState {
    pub(crate) fn owns_mouse(&self) -> bool {
        self.drag.is_some() || self.captured
    }

    #[cfg(any(test, feature = "validation"))]
    pub(crate) fn drag_target(&self) -> Option<(Entity, MouseButton)> {
        self.drag.map(|drag| (drag.canvas, drag.button))
    }
}

#[derive(SystemParam)]
pub(crate) struct NavigationGate<'w, 's> {
    numeric: Res<'w, SceneEditorNumericScrubMouseGuard>,
    external: crate::authoring::mesh_edit::SharedExternalOwners<'w>,
    active_numeric: Option<Res<'w, ActiveNumericInput>>,
    scrub: Option<Res<'w, ActiveNumericInputScrub>>,
    water: Option<Res<'w, crate::authoring::WaterNetworkEditState>>,
    domain: Option<Res<'w, crate::game_authoring::scene_interaction::SceneInteractionState>>,
    scene_drag: Option<Res<'w, crate::resources::SceneBrowserDragState>>,
    weights: Option<Res<'w, crate::ui::asset_preview::weights::WeightEditor>>,
    courtyard: Option<Res<'w, crate::ui::courtyard::CourtyardUiState>>,
    transform: Option<Res<'w, crate::ui::placement_transform::PlacementTransformInputState>>,
    layout: Option<Res<'w, crate::resources::SceneEditorLayoutState>>,
    session: Option<Res<'w, crate::authoring::EditorAuthoringSession>>,
    text: Option<Res<'w, crate::ui::text_input::EditorTextInputGuard>>,
    focus: Option<Res<'w, InputFocus>>,
    fields: Query<'w, 's, (), With<crate::ui::text_input::EditorTextInput>>,
}

impl NavigationGate<'_, '_> {
    pub(crate) fn blocked(&self) -> bool {
        self.external.owns_mouse()
            || self
                .active_numeric
                .as_ref()
                .is_some_and(|numeric| numeric.entity.is_some())
            || self
                .scrub
                .as_ref()
                .is_some_and(|scrub| scrub.owns_mouse())
            || self.water.as_ref().is_some_and(|state| state.dragging())
            || self.domain.as_ref().is_some_and(|state| state.owns_mouse())
            || self
                .scene_drag
                .as_ref()
                .is_some_and(|state| state.blocks_other_mouse() || state.press.is_some())
            || self
                .weights
                .as_ref()
                .is_some_and(|state| state.owns_mouse())
            || self.courtyard.as_ref().is_some_and(|state| {
                state.mode != crate::ui::courtyard::CourtyardViewportMode::Idle
            })
            || self
                .transform
                .as_ref()
                .is_some_and(|state| state.relocation_armed())
            || self
                .layout
                .as_ref()
                .is_some_and(|state| state.drag.is_some() || state.owns_mouse_this_frame)
            || self.session.as_ref().is_some_and(|state| state.saving)
            || self
                .text
                .as_ref()
                .is_some_and(|state| state.block_shortcuts)
            || self
                .focus
                .as_ref()
                .and_then(|focus| focus.get())
                .is_some_and(|entity| self.fields.contains(entity))
    }
}

/// 独立比较所有权字段，不能覆盖同帧由取景按钮更新的观察快照。
fn publish_asset_capture(
    views: &mut Views,
    capture: Option<(bool, bool, Option<AssetPreviewDrag>)>,
) {
    if let Some((mouse, wheel, drag)) = capture
        && let Some(asset) = views.navigation.as_mut()
    {
        if (asset.mouse_captured, asset.wheel_captured, asset.drag) != (mouse, wheel, drag) {
            asset.mouse_captured = mouse;
            asset.wheel_captured = wheel;
            asset.drag = drag;
        }
    }
}

fn canvas_ready(node: &ComputedNode) -> bool {
    !node.is_empty() && node.size().is_finite()
}

pub(crate) fn control_editor_viewport(
    mut motions: MessageReader<MouseMotion>,
    mut wheels: MessageReader<MouseWheel>,
    mouse: Res<ButtonInput<MouseButton>>,
    mut views: Views,
    gate: NavigationGate,
    mut navigation: ResMut<ViewportNavigationState>,
    canvases: Query<(
        Entity,
        &ViewportCanvas,
        &ComputedNode,
        &RelativeCursorPosition,
        &UiInteraction,
    )>,
    overlays: Query<(&ViewportHost, &Node, &RelativeCursorPosition), Without<ViewportCanvas>>,
    weight_tools: Query<
        (&Node, &RelativeCursorPosition),
        With<crate::ui::asset_preview::weights::panel::BoneToolRail>,
    >,
    buttons: Query<
        (&EditorButtonClick, &AssetPreviewAction),
        (
            With<AssetPreviewNavigationButton>,
            Changed<EditorButtonClick>,
        ),
    >,
    windows: Query<Entity, With<PrimaryWindow>>,
) {
    let motion = motions
        .read()
        .filter(|event| event.delta.is_finite())
        .fold(Vec2::ZERO, |sum, event| sum + event.delta);
    let window = windows.single().ok();
    let wheel: f32 = wheels
        .read()
        .filter(|event| Some(event.window) == window && event.y.is_finite())
        .map(|event| match event.unit {
            MouseScrollUnit::Line => event.y,
            MouseScrollUnit::Pixel => event.y / 27.0,
        })
        .sum();
    let mut next = *navigation;
    next.captured = false;
    // 拖动及松键帧的滚轮跟随实际画布，即使两张画布共用场景相机。
    let mut wheel_owner = next.drag.map(|drag| drag.canvas);
    // 二维图片的所有权由图片适配发布；模型默认归还所有权，命中后才重新捕获。
    let mut asset_capture = views
        .preview
        .as_ref()
        .is_some_and(|preview| {
            matches!(
                preview.content,
                crate::ui::asset_preview::types::AssetPreviewContent::Model { .. }
            )
        })
        .then_some((false, false, None));
    let generation = views
        .preview
        .as_ref()
        .and_then(|preview| preview.model.as_ref())
        .map_or(0, |model| model.generation);
    if gate.blocked()
        || views.rigging_owns_mouse()
        || next.drag.is_some_and(|drag| {
            !views.available(drag.host)
                || (drag.host == ViewportHost::Asset && generation != drag.generation)
                || !canvases.get(drag.canvas).is_ok_and(|(_, canvas, node, _, _)| {
                    canvas.0 == drag.host && canvas_ready(node)
                })
        })
    {
        // 画布消失或换代时结束原手势，共用鼠标门继续拦截该手势的释放帧。
        next.captured = next.drag.take().is_some();
        navigation.set_if_neq(next);
        publish_asset_capture(&mut views, asset_capture);
        return;
    }
    for (entity, canvas, node, cursor, interaction) in &canvases {
        let host = canvas.0;
        if !views.available(host) || !canvas_ready(node) {
            continue;
        }
        let over_controls = overlays.iter().any(|(owner, node, at)| {
            *owner == host && node.display != Display::None && at.cursor_over()
        }) || host == ViewportHost::Asset
            && weight_tools
                .iter()
                .any(|(node, at)| node.display != Display::None && at.cursor_over());
        let hovered = cursor.cursor_over() && *interaction != UiInteraction::None && !over_controls;
        let held = next.drag.filter(|drag| drag.canvas == entity);
        let Some(mut view) = views.view(host) else {
            continue;
        };
        if host == ViewportHost::Asset && next.drag.is_none() {
            for (click, action) in &buttons {
                if !click.is_clicked() {
                    continue;
                }
                match action {
                    AssetPreviewAction::Reset => {
                        views.set_view(
                            host,
                            feathrise_editor_core::viewport::ViewportView::default(),
                        );
                        views.focus(host, false);
                        view = views.view(host).unwrap_or(view);
                    }
                    AssetPreviewAction::ZoomIn => view.zoom(1.25_f32.ln() / 0.11),
                    AssetPreviewAction::ZoomOut => view.zoom(-1.25_f32.ln() / 0.11),
                    _ => continue,
                }
            }
        }
        if held.is_none() && gate.numeric.blocked() {
            continue;
        }
        if next.drag.is_none() && hovered {
            let pressed = [MouseButton::Left, MouseButton::Right, MouseButton::Middle];
            for button in [MouseButton::Right, MouseButton::Middle] {
                if mouse.just_pressed(button)
                    && !pressed.into_iter().any(|other| {
                        other != button && (mouse.pressed(other) || mouse.just_released(other))
                    })
                {
                    next.drag = Some(ViewportDrag { canvas: entity, host, button, generation });
                    wheel_owner = Some(entity);
                }
            }
        }
        let drag = next.drag.filter(|drag| drag.canvas == entity);
        let wheel_owned = wheel_owner.map_or(hovered, |owner| owner == entity);
        if wheel_owned {
            view.zoom(wheel);
        }
        if let Some(held) = held
            && (mouse.pressed(held.button) || mouse.just_released(held.button))
        {
            match held.button {
                MouseButton::Right => view.orbit(motion),
                MouseButton::Middle => view.pan(motion, node.size().y),
                _ => {}
            }
        }
        views.set_view(host, view);
        if host == ViewportHost::Asset {
            let asset_drag = drag.filter(|drag| mouse.pressed(drag.button)).map(|drag| {
                if drag.button == MouseButton::Right {
                    AssetPreviewDrag::ModelOrbit
                } else {
                    AssetPreviewDrag::ModelPan
                }
            });
            asset_capture = Some((drag.is_some(), wheel_owned, asset_drag));
        }
        if let Some(drag) = drag {
            next.captured = true;
            if !mouse.pressed(drag.button) {
                next.drag = None;
            }
        }
    }
    navigation.set_if_neq(next);
    publish_asset_capture(&mut views, asset_capture);
}
