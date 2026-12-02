//! 场景树各滚动区域绑定同一个原生滚动条组件，继续使用原来的滚动位置和可见行池。

use bevy::{
    prelude::*,
    ui::FocusPolicy,
    ui_widgets::{ControlOrientation, Scrollbar, ScrollbarDragState, ScrollbarThumb},
};

use crate::{SceneEditorSystemSet, ui::{list_layout::SCENE_OBJECT_ROW_PITCH, theme}};

const TRACK_WIDTH: f32 = 7.0;

#[derive(Component, Clone, Default)]
pub(super) struct TreeScrollbarTrack;

/// 轨道覆盖滚动视口右缘。出现时只为轨道留宽，滚轮仍通过原视口命中区域。
pub(crate) fn scroll_pane(fill: bool, viewport: impl Scene) -> impl Scene {
    let pane = Node {
        width: percent(100), min_width: px(0), min_height: px(0), flex_shrink: 0.0,
        flex_direction: FlexDirection::Column,
        flex_grow: if fill { 1.0 } else { 0.0 },
        flex_basis: if fill { px(SCENE_OBJECT_ROW_PITCH) } else { Val::Auto },
        ..default()
    };
    bsn! { ~{pane} Children [
        @viewport--
        TreeScrollbarTrack FocusPolicy::Block ZIndex(1)
        Node { display: Display::None, position_type: PositionType::Absolute,
            top: px(0), bottom: px(0), right: px(0), width: px(TRACK_WIDTH), border_radius: BorderRadius::all(px(3)) }
        BackgroundColor(theme::PANEL_BG_SECTION)
        Children [
            ~{ScrollbarThumb { border_radius: BorderRadius::all(px(3)), ..default() }}
            BackgroundColor(theme::COPPER_BORDER)
        ]
    ] }
}

pub(crate) fn install(app: &mut App) {
    app.add_systems(Update, sync.in_set(SceneEditorSystemSet::Presentation));
}

pub(super) fn sync(
    mut commands: Commands,
    mut tracks: Query<(Entity, &ChildOf, &Children, Option<&Scrollbar>, &mut Node), With<TreeScrollbarTrack>>,
    panes: Query<&Children>,
    mut viewports: Query<(&ComputedNode, &InheritedVisibility, &mut Node), (With<ScrollPosition>, Without<TreeScrollbarTrack>)>,
    mut thumbs: Query<&mut ScrollbarDragState>,
) {
    for (entity, parent, children, scrollbar, mut track) in &mut tracks {
        let Some(viewport) = panes.get(parent.parent()).ok().and_then(|pane|
            pane.iter().find(|child| viewports.contains(*child))) else { continue; };
        let Ok((layout, visible, mut body)) = viewports.get_mut(viewport) else { continue; };
        if scrollbar.is_none_or(|bar| bar.target != viewport) {
            commands.entity(entity).insert(Scrollbar::new(viewport, ControlOrientation::Vertical, 24.0));
        }
        let overflowing = visible.get() && body.display != Display::None && layout.size().y > 0.0
            && layout.content_size().y > layout.size().y - layout.scrollbar_size.y + 0.5;
        let display = if overflowing { Display::Flex } else { Display::None };
        if track.display != display { track.display = display; }
        let gutter = px(if overflowing { TRACK_WIDTH } else { 0.0 });
        if body.padding.right != gutter { body.padding.right = gutter; }
        if !overflowing {
            // 折叠、切换标签或扩大窗口时，已经消失的滑块应立即交还拖动。
            for child in children.iter() {
                if let Ok(mut thumb) = thumbs.get_mut(child) && thumb.dragging { thumb.dragging = false; }
            }
        }
    }
}
