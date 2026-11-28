//! 图片预览的二维缩放和平移；三维模型由公共视口控制器处理。

use bevy::ecs::system::SystemParam;
use bevy::input::mouse::{MouseMotion, MouseScrollUnit, MouseWheel};
use bevy::prelude::*;
use bevy::ui::{RelativeCursorPosition, Val2};
use bevy::window::PrimaryWindow;
use feathrise_editor_ui::{ActiveNumericInputScrub, EditorButtonClick, UiInteraction};

use super::resources::AssetPreviewNavigation;
use super::types::*;
use super::view_math::{clamp_image_pan, image_pan_after_zoom, zoom_after_scroll};
use crate::authoring::TerrainExternalChangeState;
use crate::resources::{SceneBrowserDragState, SceneBrowserState, SceneDeletionTask, SceneEditorNumericScrubMouseGuard, SceneEditorState};
use crate::ui::sidebars::{EditorRightSidebarTab, SceneEditorSidebarState};

#[derive(SystemParam)]
pub(super) struct PreviewInputContext<'w, 's> {
    animation: Option<Res<'w, super::animation::AnimationEditorState>>,
    rigging: Option<Res<'w, super::rigging::RiggingState>>,
    external: Option<Res<'w, crate::game_authoring::ExternalAssetPreviewRequest>>,
    tool_hosts: Query<'w, 's, &'static crate::game_authoring::DomainToolPreviewHost>,
    editor: Res<'w, SceneEditorState>,
    sidebar: Res<'w, SceneEditorSidebarState>,
    layout: Option<Res<'w, crate::resources::SceneEditorLayoutState>>,
    central: Option<Res<'w, super::AssetPreviewWorkspace>>,
    workspace: Option<Res<'w, crate::ui::vegetation_preset_editor::VegetationPresetEditorState>>,
    settings: Option<Res<'w, crate::resources::SceneEditorSettingsState>>,
    numeric: Res<'w, SceneEditorNumericScrubMouseGuard>,
    active_numeric: Res<'w, ActiveNumericInputScrub>,
    scene_drag: Res<'w, SceneBrowserDragState>,
    browser: Res<'w, SceneBrowserState>,
    deletion: Res<'w, SceneDeletionTask>,
    conflict: Res<'w, TerrainExternalChangeState>,
    windows: Query<'w, 's, (Entity, &'static Window), With<PrimaryWindow>>,
}

/// 手势必须从画布内按下，其他鼠标键仍持有时不能接力。
fn begin_preview_drag(mouse: &ButtonInput<MouseButton>) -> Option<AssetPreviewDrag> {
    let buttons = [MouseButton::Left, MouseButton::Right, MouseButton::Middle];
    for button in buttons {
        if mouse.just_pressed(button) {
            return (!buttons.into_iter().any(|other| other != button && (mouse.pressed(other) || mouse.just_released(other))))
                .then_some(AssetPreviewDrag::ImagePan(button));
        }
    }
    None
}

/// 只处理图片；模型手势和所有权属于公共三维控制器。
pub(super) fn control_asset_preview(
    mut motions: MessageReader<MouseMotion>,
    mut wheels: MessageReader<MouseWheel>,
    mouse: Res<ButtonInput<MouseButton>>,
    context: PreviewInputContext,
    state: Res<AssetPreviewState>,
    mut navigation: ResMut<AssetPreviewNavigation>,
    canvases: Query<(&ComputedNode, &RelativeCursorPosition, &UiInteraction), With<AssetPreviewCanvas>>,
    image_nodes: Query<&ComputedNode, With<AssetPreviewImage>>,
    buttons: Query<(&EditorButtonClick, &AssetPreviewAction), (With<AssetPreviewNavigationButton>, Changed<EditorButtonClick>)>,
) {
    // 即使当前不是图片也推进事件游标，避免切换后积累旧输入。
    let motion = motions.read().filter(|event| event.delta.is_finite()).fold(Vec2::ZERO, |sum, event| sum + event.delta);
    let window = context.windows.single().ok();
    let wheel: f32 = wheels.read().filter(|event| window.is_some_and(|(entity, _)| entity == event.window) && event.y.is_finite())
        .map(|event| match event.unit { MouseScrollUnit::Line => event.y, MouseScrollUnit::Pixel => event.y / 27.0 }).sum();
    if !matches!(state.content, AssetPreviewContent::Image { .. }) {
        return; // 非图片时不能清除公共控制器发布的三维手势所有权。
    }
    let mut next = *navigation;
    next.wheel_captured = false;
    next.mouse_captured = false;
    if next.drag.is_some_and(|drag| !matches!(drag, AssetPreviewDrag::ImagePan(_))) {
        next.drag = None; // 切到图片后不能沿用上一模型的三维手势。
    }
    let ready = matches!(state.content, AssetPreviewContent::Image { phase: AssetPreviewPhase::Ready, .. });
    let central = context.central.as_ref().zip(context.workspace.as_ref()).is_some_and(|(media, workspace)| {
        media.active(workspace.active_tab) && media.expanded.as_ref().is_some_and(|entry| state.selected_path.as_deref() == Some(entry.path.as_str()))
    });
    let tool_page = context.external.as_ref().filter(|external| external.active)
        .and_then(|external| external.host).and_then(|host| context.tool_hosts.get(host).ok());
    let preview_page_visible = tool_page.map_or(context.sidebar.right == EditorRightSidebarTab::Scene,
        |host| context.sidebar.tool_page_visible(crate::ui::sidebars::EditorLeftSidebarTab::Domain(host.0)));
    let enabled = context.editor.open
        && (central || context.layout.as_ref().is_none_or(|layout| layout.inspector_shown()))
        && (central || if state.external_preview.is_some() { preview_page_visible } else { context.sidebar.right == EditorRightSidebarTab::Assets })
        && (central || state.selected_path == context.editor.selected_asset || state.external_preview.is_some())
        && ready && (!central || context.central.as_ref().is_none_or(|media| !media.restore_view))
        && !context.editor.close_requested && context.editor.pending_scene_transition.is_none()
        && context.settings.as_ref().is_none_or(|state| !state.open)
        && !context.editor.new_scene_dialog_open && context.browser.dialog.is_none()
        && context.deletion.confirmation.is_none() && !context.conflict.modal_open()
        && !context.scene_drag.blocks_other_mouse() && context.scene_drag.press.is_none()
        && context.active_numeric.entity.is_none() && window.is_some_and(|(_, window)| window.focused);
    let canvas = canvases.single().ok().filter(|(node, _, _)| node.size().is_finite() && node.size().min_element() > 0.0);
    if !enabled || canvas.is_none() || context.animation.as_ref().is_some_and(|state| state.owns_mouse())
        || context.rigging.as_ref().is_some_and(|state| state.owns_mouse())
        || (context.numeric.blocked() && next.drag.is_none()) {
        next.drag = None;
        navigation.set_if_neq(next);
        return;
    }
    let (canvas, cursor, interaction) = canvas.expect("已确认有效的图片预览画布必须存在");
    let hovered = cursor.cursor_over() && *interaction != UiInteraction::None;
    let image_size = image_nodes.single().map(ComputedNode::size).unwrap_or(Vec2::ZERO);
    next.image.pan = clamp_image_pan(next.image.pan, next.image.zoom, image_size, canvas.size());
    let previous_drag = next.drag;
    if next.drag.is_none() && hovered && !context.numeric.blocked() {
        next.drag = begin_preview_drag(&mouse);
    }
    next.mouse_captured = next.drag.is_some();
    next.wheel_captured = hovered;
    let mut zoom_lines = if hovered || next.drag.is_some() { wheel } else { 0.0 };
    if next.drag.is_none() && !context.numeric.blocked() {
        for (click, action) in &buttons {
            if !click.is_clicked() { continue; }
            match action {
                AssetPreviewAction::Reset => next.image = default(),
                AssetPreviewAction::ZoomIn => zoom_lines += 1.25_f32.ln() / 0.12,
                AssetPreviewAction::ZoomOut => zoom_lines -= 1.25_f32.ln() / 0.12,
                _ => {},
            }
        }
    }
    if zoom_lines != 0.0 {
        let zoom = zoom_after_scroll(next.image.zoom, zoom_lines);
        let anchor = if hovered { cursor.normalized.unwrap_or(Vec2::ZERO) } else { Vec2::ZERO };
        next.image.pan = image_pan_after_zoom(next.image.pan, anchor, next.image.zoom, zoom);
        next.image.zoom = zoom;
    }
    if let Some(AssetPreviewDrag::ImagePan(button)) = next.drag {
        if previous_drag.is_some() && (mouse.pressed(button) || mouse.just_released(button)) {
            next.image.pan += motion / canvas.size();
        }
        if !mouse.pressed(button) { next.drag = None; }
    }
    next.image.pan = clamp_image_pan(next.image.pan, next.image.zoom, image_size, canvas.size());
    navigation.set_if_neq(next);
}

/// 只更新图片视觉矩阵，模型相机由公共视口同步。
pub(super) fn sync_asset_preview_view(
    state: Res<AssetPreviewState>,
    navigation: Res<AssetPreviewNavigation>,
    canvases: Query<Ref<ComputedNode>, With<AssetPreviewCanvas>>,
    mut images: Query<(Ref<ComputedNode>, &mut UiTransform), With<AssetPreviewImage>>,
) {
    if !matches!(state.content, AssetPreviewContent::Image { phase: AssetPreviewPhase::Ready, .. }) { return; }
    let Ok(canvas) = canvases.single() else { return; };
    let Ok((image, mut transform)) = images.single_mut() else { return; };
    if !state.is_changed() && !navigation.is_changed() && !canvas.is_changed() && !image.is_changed() { return; }
    let pan = clamp_image_pan(navigation.image.pan, navigation.image.zoom, image.size(), canvas.size());
    let translation = pan * canvas.size() * canvas.inverse_scale_factor();
    transform.set_if_neq(UiTransform {
        translation: Val2::px(translation.x, translation.y),
        scale: Vec2::splat(navigation.image.zoom),
        ..default()
    });
}

#[cfg(test)]
#[path = "navigation_tests.rs"]
mod tests;
