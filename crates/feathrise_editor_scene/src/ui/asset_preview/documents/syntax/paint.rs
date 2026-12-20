//! 只让当前已核验的分词结果参与可见字形着色。

use super::{super::resources::DocumentState, resources::SyntaxIndex};
use bevy::prelude::*;
use feathrise_editor_documents_model::visuals::{DocumentViews, syntax::SyntaxPanel};

pub(super) fn sync(
    documents: Res<DocumentState>,
    index: Res<SyntaxIndex>,
    views: Res<DocumentViews>,
    panel: SyntaxPanel,
) {
    let current = documents
        .current()
        .filter(|_| documents.visible)
        .and_then(|doc| {
            index
                .result
                .as_ref()
                .filter(|result| result.key.current(doc.view_revision()))
                .map(|result| (result, doc.mode))
        });
    (views.syntax)(current, panel);
}
