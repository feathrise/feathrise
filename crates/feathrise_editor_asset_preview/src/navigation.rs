//! 图片手势与显示矩阵由同一个画布处理，所有宿主都消费本帧输入。
use bevy::input::mouse::{MouseMotion, MouseScrollUnit, MouseWheel};
use bevy::prelude::*;
use bevy::ui::{RelativeCursorPosition, Val2};
use feathrise_editor_ui::{EditorButtonClick, UiInteraction};
use feathrise_editor_animation_model::{media::*, view_math::*};
use feathrise_editor_scene_model::preview::ImageInput;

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
pub fn control_asset_preview(
    mut motions: MessageReader<MouseMotion>,
    mut wheels: MessageReader<MouseWheel>,
    mouse: Res<ButtonInput<MouseButton>>,
    context: Res<ImageInput>,
    state: Res<AssetPreviewState>,
    mut navigation: ResMut<AssetPreviewNavigation>,
    canvases: Query<(&ComputedNode, &RelativeCursorPosition, &UiInteraction), With<AssetPreviewCanvas>>,
    image_nodes: Query<&ComputedNode, With<AssetPreviewImage>>,
    buttons: Query<(&EditorButtonClick, &AssetPreviewAction), (With<AssetPreviewNavigationButton>, Changed<EditorButtonClick>)>,
) {
    // 即使当前不是图片也推进事件游标，避免切换后积累旧输入。
    let motion = motions.read().filter(|event| event.delta.is_finite()).fold(Vec2::ZERO, |sum, event| sum + event.delta);
    let window = context.window;
    let wheel: f32 = wheels.read().filter(|event| window.is_some_and(|entity| entity == event.window) && event.y.is_finite())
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
    let canvas = canvases.single().ok().filter(|(node, _, _)| node.size().is_finite() && node.size().min_element() > 0.0);
    if !context.enabled || canvas.is_none() || (context.blocked && next.drag.is_none()) {
        next.drag = None;
        navigation.set_if_neq(next);
        return;
    }
    let (canvas, cursor, interaction) = canvas.expect("已确认有效的图片预览画布必须存在");
    let hovered = cursor.cursor_over() && *interaction != UiInteraction::None;
    let image_size = image_nodes.single().map(ComputedNode::size).unwrap_or(Vec2::ZERO);
    next.image.pan = clamp_image_pan(next.image.pan, next.image.zoom, image_size, canvas.size());
    let previous_drag = next.drag;
    if next.drag.is_none() && hovered && !context.blocked {
        next.drag = begin_preview_drag(&mouse);
    }
    next.mouse_captured = next.drag.is_some();
    next.wheel_captured = hovered;
    let mut zoom_lines = if hovered || next.drag.is_some() { wheel } else { 0.0 };
    if next.drag.is_none() && !context.blocked {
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
pub fn sync_asset_preview_view(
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
