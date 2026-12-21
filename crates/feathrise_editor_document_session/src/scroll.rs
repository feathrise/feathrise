//! 记录与恢复唯一原生输入视区，避免静止重排使滚动跳回光标。
use super::components::{DocumentScrollState, DocumentSource};
use bevy::{input_focus::InputFocus, prelude::*};

/// 原生排版和光标跟随完成后读取视区，静止时保留手动浏览位置。
pub(super) fn capture_source_scroll(
    focus: Option<Res<InputFocus>>,
    mut sources: Query<(
        Entity,
        &bevy::text::EditableTextGeneration,
        &bevy::text::EditableText,
        &mut DocumentScrollState,
    ), With<DocumentSource>>,
) {
    for (entity, generation, scroll, mut state) in &mut sources {
        let focused = focus.as_ref().is_some_and(|focus| focus.get() == Some(entity));
        // Bevy排版每帧借用EditableText为可变组件，Changed不足以证明输入发生了变化。
        // 滚动条显隐会改变软换行宽度和排版代次。尺寸变化时沿用 Bevy 已处理的视区，避免再次追随旧光标。
        let same_content_or_resized = state.generation == Some(*generation) || state.viewport_size != scroll.viewport.size;
        state.preserved = state.restore.take().or_else(||
            (same_content_or_resized && (state.focused == focused || !focused)).then_some(scroll.viewport.offset));
        state.generation = Some(*generation);
        state.focused = focused;
        state.viewport_size = scroll.viewport.size;
    }
}

/// 静止帧恢复手动视区，真实编辑帧保留原生结果；在IME定位前完成，避免候选框读到旧偏移。
pub(super) fn restore_source_scroll(
    mut sources: Query<(
        &mut DocumentScrollState,
        &ComputedNode,
        &bevy::text::TextLayoutInfo,
        &mut bevy::text::EditableText,
    ), With<DocumentSource>>,
) {
    for (mut state, node, layout, mut scroll) in &mut sources {
        let view = node.content_box().size();
        let (offset, extent) = if let Some(offset) = state.preserved.take() {
            (offset, layout.size)
        } else if state.focused && view.cmpgt(Vec2::ZERO).all()
            && let Some((_, cursor)) = layout.cursor
        {
            // 原生跟随按行框滚动，中文光标可能超出行框几像素；仅真实输入/重排帧补齐光标边缘。
            let minimum = (cursor.max - view).max(Vec2::ZERO);
            let offset = scroll.viewport.offset.max(minimum).min(cursor.min.max(Vec2::ZERO));
            (offset, layout.size.max(cursor.max))
        } else {
            continue;
        };
        let maximum = (extent - view).max(Vec2::ZERO);
        let offset = offset.clamp(Vec2::ZERO, maximum);
        if scroll.viewport.offset != offset { scroll.viewport.offset = offset; }
    }
}
