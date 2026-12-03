//! 将多行输入的实际排版范围接到公共原生滑块，文字输入和选区仍由 EditableText 管理。

use bevy::{
    input_focus::{AcquireFocus, InputFocus},
    math::BVec2,
    picking::Pickable,
    prelude::*,
    text::{EditableText, TextLayoutInfo},
    ui::{FocusPolicy, IgnoreScroll, RelativeCursorPosition},
    ui_widgets::Scrollbar,
};

use super::EditorScrollArea;

/// 装在纵向滚动的输入框外壳上，直接子节点提供 `EditableText` 及原有视区尺寸。
#[derive(Component, Clone, Default)]
#[require(EditorScrollArea, TextScrollState, RelativeCursorPosition)]
pub struct EditorTextScrollArea;

#[derive(Component, Default)]
pub(super) struct TextScrollState {
    extent: Option<Entity>,
    mirrored_y: f32,
}

pub(super) fn keep_input_focus(
    mut request: On<AcquireFocus>,
    focus: Option<Res<InputFocus>>,
    tracks: Query<&Scrollbar>,
    areas: Query<(), With<EditorTextScrollArea>>,
    texts: Query<&ChildOf, With<EditableText>>,
) {
    // 文字滚动槽属于同一次输入；拖动或翻页时保留该输入的光标、选区和 IME。
    if let Ok(track) = tracks.get(request.focused_entity)
        && areas.contains(track.target)
        && let Some(input) = focus.as_deref().and_then(InputFocus::get)
        && texts.get(input).is_ok_and(|parent| parent.parent() == track.target)
    {
        request.propagate(false);
    }
}

pub(super) fn sync(
    mut commands: Commands,
    mut areas: Query<
        (Entity, &Children, &ComputedNode, &mut ScrollPosition, &mut TextScrollState),
        With<EditorTextScrollArea>,
    >,
    mut texts: Query<(
        &TextLayoutInfo,
        &mut EditableText,
        Option<&IgnoreScroll>,
    )>,
    mut extents: Query<&mut Node>,
) {
    for (entity, children, computed, mut scroll, mut area) in &mut areas {
        if computed.is_empty() {
            continue;
        }
        let inverse_scale = computed.inverse_scale_factor();
        let input = children.iter().find(|&child| texts.contains(child));
        let (height, offset) = if let Some(input) = input
            && let Ok((info, mut text, ignore)) = texts.get_mut(input)
        {
            // 文本控件内部移动字形及光标，外壳的 ScrollPosition 只为滑块提供位置。
            if !ignore.is_some_and(|ignore| ignore.0.y) {
                commands.entity(input).insert(IgnoreScroll(BVec2::new(
                    ignore.is_some_and(|ignore| ignore.0.x),
                    true,
                )));
            }
            let maximum = (info.size.y - text.viewport.size.y).max(0.0);
            let offset = if scroll.y != area.mirrored_y {
                scroll.y / inverse_scale // 拖动或翻页写入逻辑像素。
            } else {
                text.viewport.offset.y // 滚轮、键盘或选区移动写入排版物理像素。
            }
            .clamp(0.0, maximum);
            if text.viewport.offset.y != offset {
                text.viewport.offset.y = offset;
            }
            // 原生滑块用外框尺寸计算范围，补入文字超出的距离以保留边框及留白。
            let height = if maximum > 0.0 {
                (computed.size().y + maximum) * inverse_scale
            } else {
                0.0
            };
            (height, offset * inverse_scale)
        } else {
            (0.0, 0.0)
        };
        if scroll.y != offset {
            scroll.y = offset;
        }
        if area.mirrored_y != offset {
            area.mirrored_y = offset;
        }
        if let Some(extent) = area.extent
            && let Ok(mut node) = extents.get_mut(extent)
        {
            if node.height != px(height) {
                node.height = px(height);
            }
        } else if height > 0.0 {
            // 占位只向布局报告全文范围，不参与排版、绘制或指针拾取。
            area.extent = Some(
                commands
                    .spawn((
                        ChildOf(entity),
                        Pickable::IGNORE,
                        FocusPolicy::Pass,
                        Node {
                            position_type: PositionType::Absolute,
                            top: px(0),
                            left: px(0),
                            width: px(1),
                            height: px(height),
                            ..default()
                        },
                    ))
                    .id(),
            );
        }
    }
}
