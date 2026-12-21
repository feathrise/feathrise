//! 传送点徽标跟随当前场景的选择缓存。
use bevy::prelude::*;
use super::SelectedPortalViewportState;
use crate::components::{SceneEditorSelectedPortalBadge, SceneEditorSelectedPortalBadgeText};

/// 原位显隐中央徽标，并只在真实文案变化时触发Text布局。
pub(super) fn sync_badge(
    visible: bool,
    desired_text: Option<String>,
    state: &mut SelectedPortalViewportState,
    badges: &mut Query<&mut Visibility, With<SceneEditorSelectedPortalBadge>>,
    texts: &mut Query<&mut Text, With<SceneEditorSelectedPortalBadgeText>>,
) {
    if let Ok(mut visibility) = badges.single_mut() {
        let desired_visibility = if visible {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        if *visibility != desired_visibility {
            *visibility = desired_visibility;
        }
    }
    let Some(desired_text) = desired_text else {
        return; // 隐藏时保留上次字符串，下一有效选择再比较。
    };
    if state.badge_text.as_deref() == Some(desired_text.as_str()) {
        return; // 稳定帧不反复触发文字布局。
    }
    let Ok(mut text) = texts.single_mut() else {
        return; // setup命令尚未可见时下一帧自然重试。
    };
    text.0 = desired_text.clone();
    state.badge_text = Some(desired_text);
}
