//! 显式导航一次性露出完整原生选区；同一匹配的光标代次不变时也能返回其位置。

use super::super::{
    components::{DocumentScrollState, DocumentSource},
    resources::DocumentState,
    types::ViewMode,
};
use super::{index, resources::DocumentNavigation};
use super::reveal_selection;
use bevy::{
    prelude::*,
    text::{EditableText, TextLayoutInfo},
};

pub(super) fn sync(
    documents: Res<DocumentState>,
    mut navigation: ResMut<DocumentNavigation>,
    mut sources: Query<(
        Entity,
        &DocumentSource,
        &mut EditableText,
        &ComputedNode,
        &TextLayoutInfo,
        &mut DocumentScrollState,
    )>,
) {
    let Some(target) = navigation.reveal.take() else {
        return;
    };
    let Some(doc) = documents
        .current()
        .filter(|doc| documents.visible && doc.mode == ViewMode::Edit)
    else {
        return;
    };
    if !index::current(&target.key, doc, &navigation) {
        return;
    }
    let Ok((entity, binding, mut native, node, layout, mut preservation)) =
        sources.single_mut()
    else {
        return;
    };
    if entity != target.source
        || binding.key.as_ref() != Some(&target.key.document)
        || native.is_composing()
        || native.editor.raw_selection().text_range() != target.selection
    {
        return; // 新文字、候选或手工选区已接管时不能用迟到定位覆盖当前视区。
    }
    reveal_selection(node, layout, &mut native.viewport, &mut preservation);
}
