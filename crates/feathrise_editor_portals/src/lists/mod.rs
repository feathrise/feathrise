//! 传送点列表在属性表单移挂后补行，绑定身份后再回显文字和交互状态。
mod spawn;
use bevy::prelude::*;
use feathrise_editor_core::SceneEditorSystemSet;
use feathrise_editor_scene_model::portals::{
    PortalLists, PortalListsPrepared, PortalRowsBound, PortalRowCaption, components::*,
};
use feathrise_editor_ui::{EditorButtonClick, UiInteraction, colors};

pub fn install(app: &mut App) {
    app.init_resource::<PortalLists>()
        .add_systems(Update, spawn::spawn_portal_list_rows
            .after(PortalListsPrepared).before(PortalRowsBound).in_set(SceneEditorSystemSet::Presentation))
        .add_systems(Update, (present_panel, present_rows)
            .after(PortalRowsBound).in_set(SceneEditorSystemSet::Presentation));
}

#[allow(clippy::type_complexity)]
fn present_panel(
    lists: Res<PortalLists>,
    mut nodes: Query<
        (&mut Node, Has<SceneEditorPortalSelectionPanel>, Has<SceneEditorCurrentPortalActions>, Has<SceneEditorCurrentPortalList>),
        Or<(With<SceneEditorPortalSelectionPanel>, With<SceneEditorCurrentPortalActions>,
            With<SceneEditorCurrentPortalList>, With<SceneEditorTargetPortalList>)>>,
    mut texts: Query<
        (&mut Text, Has<SceneEditorCurrentPortalListTitle>, Has<SceneEditorTargetPortalListTitle>),
        Or<(With<SceneEditorCurrentPortalListTitle>, With<SceneEditorTargetPortalListTitle>, With<SceneEditorPortalTargetText>)>>,
    added: Query<(), Or<(Added<SceneEditorPortalSelectionPanel>, Added<SceneEditorCurrentPortalList>, Added<SceneEditorTargetPortalList>)>>,
) {
    if !lists.is_changed() && added.is_empty() { return; }
    for (mut node, panel, actions, current) in &mut nodes {
        if panel || actions {
            let display = if lists.visible && (panel || lists.current_count > 0) { Display::Flex } else { Display::None };
            if node.display != display { node.display = display; }
        } else if lists.visible {
            fit_portal_list(&mut node, if current { lists.current_count } else { lists.target_count });
        }
    }
    if !lists.visible { return; }
    for (mut text, current, target) in &mut texts {
        let value = if current { &lists.current_title } else if target { &lists.target_title } else { &lists.summary };
        if &text.0 != value { text.0.clone_from(value); }
    }
}

#[allow(clippy::type_complexity)]
fn present_rows(
    mut rows: Query<
        (Ref<PortalRowCaption>, &mut Node, &mut BackgroundColor, &Children, Option<&mut EditorButtonClick>, Option<&UiInteraction>),
        Or<(Changed<PortalRowCaption>, Changed<UiInteraction>)>>,
    mut texts: Query<(&mut Text, &mut TextColor), Or<(With<SceneEditorCurrentPortalRowText>, With<SceneEditorTargetPortalRowText>)>>,
) {
    for (caption, mut node, mut background, children, click, interaction) in &mut rows {
        if caption.is_changed() {
            if let Some(mut click) = click { click.invalidate(); }
            let Some(value) = &caption.text else {
                node.display = Display::None;
                continue;
            };
            node.display = Display::Flex;
            for child in children.iter() {
                if let Ok((mut text, mut color)) = texts.get_mut(child) {
                    text.0.clone_from(value);
                    color.0 = if caption.selected { colors::TEXT_ACCENT } else { colors::TEXT_PRIMARY };
                }
            }
        }
        background.0 = portal_row_background(interaction.copied().unwrap_or(UiInteraction::None), caption.selected);
    }
}

pub(super) const PORTAL_ROW_HEIGHT: f32 = feathrise_editor_ui::metrics::ROW_HEIGHT; // 24逻辑像素单行，窄栏不挤占下一标签。
const PORTAL_ROW_GAP: f32 = 2.0; // 两个真实端点之间保留可辨间距。
const PORTAL_LIST_PADDING_Y: f32 = 2.0; // 非空列表上下各保留两像素安全边距。

/// 让传送列表高度覆盖全部真实条目；列表整体溢出由左栏既有滚动视口承接。
pub(super) fn fit_portal_list(node: &mut Node, rows: usize) {
    node.display = if rows == 0 {
        Display::None // 零项不制造父级行距或空白高度。
    } else {
        Display::Flex // 一项起让完整列表参与左栏纵向布局。
    };
    node.height = px(if rows == 0 {
        0.0 // 空列表必须彻底退出布局。
    } else {
        rows as f32 * PORTAL_ROW_HEIGHT
            + rows.saturating_sub(1) as f32 * PORTAL_ROW_GAP
            + PORTAL_LIST_PADDING_Y * 2.0 // 高度随真实条目数增长，不再按四行封顶。
    });
    node.padding = if rows == 0 {
        UiRect::all(px(0)) // 隐藏时清除历史非空内边距。
    } else {
        UiRect::vertical(px(PORTAL_LIST_PADDING_Y)) // 非空列表保留上下点击安全距离。
    };
}

/// 返回行在按下、悬停、选中和普通状态下的统一背景色。
pub(super) fn portal_row_background(interaction: UiInteraction, selected: bool) -> Color {
    match (interaction, selected) {
        (UiInteraction::Pressed, _) => colors::SELECT_BG_PRESSED, // 按下反馈优先覆盖稳定选择。
        (UiInteraction::Hovered, _) => colors::SELECT_BG_HOVER,   // 悬停明确该行可作为操作对象。
        (UiInteraction::None, true) => colors::SELECT_BG,         // 已选端点松开后保留金棕底。
        (UiInteraction::None, false) => colors::SLOT_BG,          // 普通行回到低饱和暗墨槽位。
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portal_list_layout_keeps_every_real_row() {
        let mut node = Node::default(); // 使用真实Bevy节点验证完整列表高度。
        fit_portal_list(&mut node, 43); // 截图中的四十三项不得再被四行容量钳制。
        assert_eq!(node.display, Display::Flex); // 非空列表必须参与左栏滚动布局。
        assert_eq!(node.height, px(1120)); // 43×24px行高、42×2px间距和上下各2px内边距。
    }

}
