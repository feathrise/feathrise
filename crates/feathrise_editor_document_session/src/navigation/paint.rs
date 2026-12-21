//! 先用当前草稿、查询票据和选区验证索引，文档插件只接收仍可见的匹配。
use super::super::{resources::DocumentState, types::ViewMode};
use super::{index, resources::DocumentNavigation};
use bevy::prelude::*;
use feathrise_editor_documents_model::visuals::{DocumentViews, navigation::NavigationPanel};

pub(super) fn sync(
    documents: Res<DocumentState>,
    navigation: Res<DocumentNavigation>,
    views: Res<DocumentViews>,
    panel: NavigationPanel,
) {
    let current = documents
        .current()
        .filter(|doc| documents.visible && doc.mode == ViewMode::Edit)
        .and_then(|doc| {
            navigation
                .index
                .as_deref()
                .filter(|result| index::current(&result.key, doc, &navigation))
        });
    (views.navigation)(current, navigation.mode.searching(), panel);
}
