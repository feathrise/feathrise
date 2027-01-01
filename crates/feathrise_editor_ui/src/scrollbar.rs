//! 作者窗口共用工程日志的灰阶滚动条，保留各视口已有的滚动位置与输入路由。

mod components;
mod text;
#[cfg(test)]
mod tests;

use bevy::{
    math::BVec2, picking::{events::PointerPress, hover::Hovered, pointer::PointerButton}, prelude::*,
    ui::{FocusPolicy, IgnoreScroll, RelativeCursorPosition, UiSystems},
    ui_widgets::{ControlOrientation, Scrollbar, ScrollbarDragState, ScrollbarThumb},
    window::PrimaryWindow,
};

use crate::EditorLiteralColor;
pub use components::{EditorScrollArea, EditorScrollbarPress};
pub use text::EditorTextScrollArea;
use components::{ScrollAreaTracks, Track};

impl EditorScrollArea {
    /// 关闭确认和恢复选择共用同一行高与像素滚动，模态层由宿主负责输入归属。
    pub fn dialog_wheel(cursor: &RelativeCursorPosition, scroll: &mut ScrollPosition, wheel: &bevy::input::mouse::MouseWheel) {
        if cursor.cursor_over() {
            let scale = if wheel.unit == bevy::input::mouse::MouseScrollUnit::Line { 24. } else { 1. };
            scroll.y = (scroll.y - wheel.y * scale).max(0.);
        }
    }
}

const RADIUS: f32 = 3.0;
const TRACK: Color = Color::srgb(0.118, 0.118, 0.118);
const NORMAL: Color = Color::srgb(0.27, 0.27, 0.27);
const HOVERED: Color = Color::srgb(0.42, 0.42, 0.42);
const DRAGGING: Color = Color::srgb(0.55, 0.55, 0.55);

pub struct EditorScrollbarPlugin;

impl Plugin for EditorScrollbarPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(PostUpdate, (text::sync, sync).chain().before(UiSystems::Prepare))
            .add_observer(report_press)
            .add_observer(text::keep_input_focus);
    }
}

fn sync(
    mut commands: Commands,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut areas: Query<(Entity, &ComputedNode, Option<&InheritedVisibility>, &mut Node, &mut ScrollAreaTracks), With<EditorScrollArea>>,
    mut tracks: Query<(&Hovered, &mut Node, &mut BackgroundColor), (With<Scrollbar>, Without<EditorScrollArea>)>,
    mut thumbs: Query<(&mut ScrollbarDragState, &mut BackgroundColor), (With<ScrollbarThumb>, Without<Scrollbar>)>,
) {
    let focused = windows.single().map_or(true, |window| window.focused);
    for (target, layout, visibility, mut area, mut slots) in &mut areas {
        let enabled = BVec2::new(area.overflow.x == OverflowAxis::Scroll, area.overflow.y == OverflowAxis::Scroll);
        let visible = visibility.is_none_or(|visibility| visibility.get()) && area.display != Display::None && !layout.is_empty();
        let overflowing = if visible { overflowing_axes(layout, enabled) } else { BVec2::FALSE };

        // 留出原生布局槽，按钮与正文不会被轨道盖住，也不必改写调用方的内边距。
        let gutter = if overflowing.any() { EditorScrollArea::THICKNESS } else { 0.0 };
        if area.scrollbar_width != gutter { area.scrollbar_width = gutter; }
        let ScrollAreaTracks { horizontal, vertical } = slots.bypass_change_detection();
        for (orientation, enabled, show, slot) in [
            (ControlOrientation::Horizontal, enabled.x, overflowing.x, horizontal),
            (ControlOrientation::Vertical, enabled.y, overflowing.y, vertical),
        ] {
            if let Some(track) = *slot
                && let Ok((hovered, mut node, mut track_color)) = tracks.get_mut(track.entity)
                && let Ok((mut drag, mut thumb_color)) = thumbs.get_mut(track.thumb)
            {
                let display = if show { Display::Flex } else { Display::None };
                if node.display != display { node.display = display; }
                if (!show || !focused) && drag.dragging { drag.dragging = false; }
                let active = show && focused && hovered.get();
                thumb_color.set_if_neq(BackgroundColor(if drag.dragging { DRAGGING } else if active { HOVERED } else { NORMAL }));
                track_color.set_if_neq(BackgroundColor(if active || drag.dragging { TRACK } else { Color::NONE }));
            } else {
                // 列表整批重建子项时也会移除轨道，沿原视口重新挂回。
                if let Some(old) = slot.take() && let Ok(mut old) = commands.get_entity(old.entity) { old.despawn(); }
                if enabled { *slot = Some(spawn_track(&mut commands, target, orientation, show)); }
            }
        }
    }
}

fn overflowing_axes(layout: &ComputedNode, enabled: BVec2) -> BVec2 {
    // 先以无滑条的空间判定，避免横纵轨道在内容收起后互相撑出溢出。
    let overflow = |size: Vec2| enabled & layout.content_size().cmpgt(size + Vec2::splat(0.5));
    let size = layout.size();
    let full = overflow(size);
    if !full.any() { return full; }
    let gutter = EditorScrollArea::THICKNESS / layout.inverse_scale_factor();
    let reserved = Vec2::new(if enabled.y { gutter } else { 0.0 }, if enabled.x { gutter } else { 0.0 });
    overflow(size - reserved)
}

fn spawn_track(commands: &mut Commands, target: Entity, orientation: ControlOrientation, show: bool) -> Track {
    let vertical = orientation == ControlOrientation::Vertical;
    let thickness = EditorScrollArea::THICKNESS;
    let edges = if vertical {
        Node { top: px(0), right: px(0), bottom: px(0), width: px(thickness), ..default() }
    } else {
        Node { left: px(0), right: px(0), bottom: px(0), height: px(thickness), ..default() }
    };
    let entity = commands.spawn((
        ChildOf(target), Scrollbar::new(target, orientation, 24.0), Hovered::default(), EditorLiteralColor,
        // 在布局中保持内容范围不变，仅将绘制与命中平移到对应原生槽。双轴启用时轨道在拐角相邻。
        IgnoreScroll(BVec2::TRUE), ZIndex(1), FocusPolicy::Block, RelativeCursorPosition::default(),
        UiTransform { translation: if vertical { Val2::px(thickness, 0.0) } else { Val2::px(0.0, thickness) }, ..default() },
        Node { display: if show { Display::Flex } else { Display::None }, position_type: PositionType::Absolute, overflow: Overflow::clip(),
            border_radius: BorderRadius::all(px(RADIUS)), ..edges },
        BackgroundColor(Color::NONE),
    )).id();
    // 滑块没有 Node。原生控件在布局后写入实际几何并管理点击与拖动捕获。
    let thumb = commands.spawn((
        ChildOf(entity), ScrollbarThumb { border_radius: BorderRadius::all(px(RADIUS)), ..default() },
        EditorLiteralColor, BackgroundColor(NORMAL),
    )).id();
    Track { entity, thumb }
}

fn report_press(
    press: On<PointerPress>,
    thumbs: Query<&ChildOf, With<ScrollbarThumb>>,
    tracks: Query<(&Scrollbar, &Node)>,
    areas: Query<(), With<EditorScrollArea>>,
    mut commands: Commands,
) {
    if press.button != PointerButton::Primary || press.entity != press.original_event_target() { return; }
    let track = thumbs.get(press.entity).map_or(press.entity, ChildOf::parent);
    if let Ok((track, node)) = tracks.get(track)
        && node.display != Display::None && areas.contains(track.target)
    {
        commands.trigger(EditorScrollbarPress { entity: track.target });
    }
}
