//! 问号与侧栏共用同一帮助窗口，选择与业务模态抑制由原调用者在输入当帧提供。

pub mod components;
pub mod resources;
mod scene;
pub mod systems;
pub mod types;

pub use resources::EditorContextHelpState;
pub use scene::{help_button, popup, section_header};

use bevy::prelude::*;
use components::{ContextHelpButton, ContextHelpPopup};
use feathrise_editor_scene_model::{sidebars::SceneEditorSidebarHelpButton, workbench::SceneEditorRoot};
use types::HelpTarget;

/// 打开首帧就按根的真实UI/DPI倍率定位；上方使用bottom锚定，正文高度变化也不需要跳回固定角落。
pub fn position_popup(
    state: Res<EditorContextHelpState>,
    roots: Query<(&ComputedNode, &UiGlobalTransform), With<SceneEditorRoot>>,
    buttons: Query<
        (Entity, &ComputedNode, &UiGlobalTransform, Option<&SceneEditorSidebarHelpButton>),
        Or<(With<ContextHelpButton>, With<SceneEditorSidebarHelpButton>)>,
    >,
    mut popups: Query<&mut Node, With<ContextHelpPopup>>,
) {
    let Some(target) = state.active else { return };
    let Ok((root, transform)) = roots.single() else { return };
    let inverse = root.inverse_scale_factor();
    let viewport = root.size() * inverse;
    if !viewport.is_finite() || viewport.min_element() <= 0.0 { return; }
    let root_min = transform.translation - root.size() * 0.5;
    let pointer = state.pointer.or_else(|| {
        buttons.iter().find_map(|(entity, node, transform, legacy)| {
            let matches = match target {
                HelpTarget::Section(source) => entity == source,
                HelpTarget::Sidebar(source) => legacy.is_some_and(|button| button.0 == source),
            };
            (matches && node.size().min_element() > 0.0).then_some(transform.translation)
        })
    }).unwrap_or(root_min);
    let anchor = ((pointer - root_min) * inverse).clamp(Vec2::ZERO, viewport);
    let margin = Vec2::splat(6.0).min(viewport * 0.5);
    let gap = 12.0;
    let width = 420.0_f32.min((viewport.x - margin.x * 2.0).max(0.0));
    // 优先放在点击位置右边，空间不足则翻到左边；窄窗内收，保持全部内容可达。
    let preferred_left = if anchor.x + gap + width <= viewport.x - margin.x {
        anchor.x + gap
    } else {
        anchor.x - gap - width
    };
    let left = preferred_left.clamp(margin.x, (viewport.x - margin.x - width).max(margin.x));
    let below = (viewport.y - margin.y - anchor.y - gap).max(0.0);
    let above = (anchor.y - gap - margin.y).max(0.0);
    let upwards = above > below;
    let max_height = (viewport.y * 0.65).min(if upwards { above } else { below });
    let (top, bottom) = if upwards {
        (Val::Auto, px((viewport.y - anchor.y + gap).max(margin.y)))
    } else {
        (px((anchor.y + gap).min(viewport.y - margin.y)), Val::Auto)
    };
    for mut popup in &mut popups {
        let next = (px(left), top, Val::Auto, bottom, px(width), px(max_height));
        if (popup.left, popup.top, popup.right, popup.bottom, popup.width, popup.max_height) != next {
            (popup.left, popup.top, popup.right, popup.bottom, popup.width, popup.max_height) = next;
        }
    }
}
