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
    prelude::*,
    ui::RelativeCursorPosition,
    window::PrimaryWindow,
};
use feathrise_editor_ui::{EditorButtonClick, UiInteraction};
use crate::ui::input_ownership::{FieldFocus, PointerCapture, TimelineInput};

pub(crate) use feathrise_editor_core::viewport::ViewportNavigationState;
use feathrise_editor_core::viewport::{NavigationCanvas, NavigationFrame, ViewportControls};

#[derive(SystemParam)]
pub(crate) struct NavigationGate<'w, 's> {
    guard: Res<'w, SceneEditorNumericScrubMouseGuard>,
    capture: PointerCapture<'w, 's>,
    fields: FieldFocus<'w, 's>,
    water: Option<Res<'w, crate::authoring::WaterNetworkEditState>>,
    domain: Option<Res<'w, crate::game_authoring::scene_interaction::SceneInteractionState>>,
    courtyard: Option<Res<'w, crate::ui::courtyard::CourtyardUiState>>,
    transform: Option<Res<'w, crate::ui::placement_transform::PlacementTransformInputState>>,
    session: Option<Res<'w, crate::authoring::EditorAuthoringSession>>,
}

impl NavigationGate<'_, '_> {
    pub(crate) fn blocked(&self) -> bool {
        self.blocked_for(false)
    }

    // 拖动画布和已展开的浮层都会占用公共鼠标门。持有者只响应外部中断，其他入口仍须等待释放。
    pub(crate) fn blocked_for(&self, owns_pointer: bool) -> bool {
        (!owns_pointer && self.guard.blocked())
            || self.capture.active() || self.capture.scene_press() || self.fields.occupied()
            || self.water.as_ref().is_some_and(|state| state.dragging())
            || self.domain.as_ref().is_some_and(|state| state.owns_mouse())
            || self.courtyard.as_ref().is_some_and(|state| {
                state.mode != crate::ui::courtyard::CourtyardViewportMode::Idle
            })
            || self.transform.as_ref().is_some_and(|state| state.relocation_armed())
            || self.session.as_ref().is_some_and(|state| state.saving)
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
    controls: Res<ViewportControls>,
    mut motions: MessageReader<MouseMotion>,
    mut wheels: MessageReader<MouseWheel>,
    mouse: Res<ButtonInput<MouseButton>>,
    mut views: Views,
    gate: NavigationGate,
    timelines: TimelineInput,
    mut navigation: ResMut<ViewportNavigationState>,
    canvases: Query<(
        Entity,
        &ViewportCanvas,
        &ComputedNode,
        &RelativeCursorPosition,
        &UiInteraction,
    )>,
    overlays: Query<(&ViewportHost, &Node, &RelativeCursorPosition), Without<ViewportCanvas>>,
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
    // 文档与预览滚动回执在视口之后更新。这里只读取前置时间轴系统本帧的归属，
    // 不从上一帧的文档或动画回执推断光标位置。
    let timeline_wheel = wheel != 0.0 && timelines.over_panel();
    let mut next = *navigation;
    next.captured = false;
    next.wheel_captured = false;
    // 拖动及松键帧的滚轮跟随实际画布，即使两张画布共用场景相机。
    let wheel_owner = next.drag.map(|drag| drag.canvas);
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
    if gate.blocked_for(next.drag.is_some())
        || next.drag.is_some_and(|drag| {
            !views.available(drag.host)
                // 同一代模型也能在两次输入间换成材质球或恢复原目标。旧拖动不再属于新视角。
                || (drag.host == ViewportHost::Asset && (generation != drag.generation
                    || views.navigation.as_ref().is_none_or(|asset| asset.drag.is_none())))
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
    let mut frame = NavigationFrame { state: next, wheel_owner, mouse: &mouse, motion, wheel, timeline_wheel };
    for (entity, canvas, node, cursor, interaction) in &canvases {
        let host = canvas.0;
        if !views.available(host) || !canvas_ready(node) {
            continue;
        }
        let over_controls = overlays.iter().any(|(owner, node, at)| {
            *owner == host && node.display != Display::None && at.cursor_over()
        });
        let hovered = cursor.cursor_over() && *interaction != UiInteraction::None && !over_controls;
        let Some(mut view) = views.view(host) else {
            continue;
        };
        if host == ViewportHost::Asset && frame.state.drag.is_none() {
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
        let capture = (controls.navigate)(&mut frame, NavigationCanvas {
            entity, host, generation, hovered, height: node.size().y,
        }, &mut view);
        views.set_view(host, view);
        if host == ViewportHost::Asset {
            let asset_drag = capture.button.filter(|button| mouse.pressed(*button)).map(|button| {
                if button == MouseButton::Right {
                    AssetPreviewDrag::ModelOrbit
                } else {
                    AssetPreviewDrag::ModelPan
                }
            });
            asset_capture = Some((capture.button.is_some(), capture.wheel_owned, asset_drag));
        }
    }
    navigation.set_if_neq(frame.state);
    publish_asset_capture(&mut views, asset_capture);
}
