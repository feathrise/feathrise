//! 目录和摆放树共用拖动预览。文字完成换行之后才有可用的避让尺寸。
use bevy::{prelude::*, window::PrimaryWindow};
use feathrise_editor_scene_model::{
    browser::components::{SceneBrowserDragPreview, SceneBrowserDragPreviewText}, workbench::SceneEditorRoot,
};

/// 使用本帧真实文本尺寸贴近鼠标；物理坐标计算避让，写UI平移时才除一次最终倍率。
pub fn position_scene_browser_drag_preview(
    windows: Query<&Window, With<PrimaryWindow>>,
    roots: Query<
        (&ComputedNode, &UiGlobalTransform),
        (
            With<SceneEditorRoot>,
            Without<SceneBrowserDragPreview>,
            Without<SceneBrowserDragPreviewText>,
        ),
    >,
    mut previews: Query<
        (
            &Node,
            &ComputedNode,
            &mut UiTransform,
            &mut UiGlobalTransform,
        ),
        (
            With<SceneBrowserDragPreview>,
            Without<SceneBrowserDragPreviewText>,
        ),
    >,
    mut texts: Query<
        &mut UiGlobalTransform,
        (
            With<SceneBrowserDragPreviewText>,
            Without<SceneBrowserDragPreview>,
        ),
    >,
) {
    let Ok((node, computed, mut transform, mut global)) = previews.single_mut() else {
        return;
    };
    if node.display == Display::None {
        return;
    }
    let (Ok(window), Ok((root, root_transform))) = (windows.single(), roots.single()) else {
        return;
    };
    let Some(cursor) = window.physical_cursor_position() else {
        return;
    };
    let inverse = root.inverse_scale_factor();
    if root.size().min_element() <= 0.0
        || computed.size().min_element() <= 0.0
        || !inverse.is_finite()
        || inverse <= 0.0
    {
        return; // 首次根布局尚未完成时不猜测UiScale或把窗口逻辑坐标当成编辑器坐标。
    }
    let bounds = Rect::from_center_size(root_transform.translation, root.size());
    let gap = Vec2::splat(12.0 * window.scale_factor()); // 与鼠标保持12窗口逻辑像素距离，不随编辑器倍率漂移。
    let size = computed.size(); // 已包含本帧中文换行和拒绝原因的实际物理尺寸。
    let mut position = cursor + gap;
    for axis in 0..2 {
        if position[axis] + size[axis] > bounds.max[axis] {
            position[axis] = cursor[axis] - gap[axis] - size[axis]; // 右/下空间不足就翻到鼠标另一侧。
        }
    }
    position = position.clamp(bounds.min, (bounds.max - size).max(bounds.min)); // 同时尊重F12根的实际偏移和窗口边界。
    let delta = position + size * 0.5 - global.translation;
    if delta.length_squared() <= 0.0001 {
        return;
    }
    let previous = match (transform.translation.x, transform.translation.y) {
        (Val::Px(x), Val::Px(y)) => Vec2::new(x, y),
        _ => Vec2::ZERO,
    };
    let translation = previous + delta * inverse;
    transform.translation = Val2::px(translation.x, translation.y);
    let mut affine = global.affine();
    affine.translation += delta;
    *global = affine.into();
    for mut text in &mut texts {
        let mut affine = text.affine();
        affine.translation += delta;
        *text = affine.into(); // 布局后同步两个固定节点，同帧文字与铜边一起移动。
    }
}
