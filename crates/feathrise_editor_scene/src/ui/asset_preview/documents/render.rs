//! 只交接当前文档的预览资格与共享页，构造、退役及字形身份由文档插件管理。
use super::resources::DocumentState;
use bevy::prelude::*;
use feathrise_editor_documents_model::visuals::{
    DocumentViews,
    preview::{PreviewFrame, PreviewPanel},
};

pub(super) fn sync(state: Res<DocumentState>, views: Res<DocumentViews>, panel: PreviewPanel) {
    let current = state.current().map(|doc| PreviewFrame {
        identity: doc.view_revision(),
        format: doc.format,
        preview: &doc.preview,
        preview_scroll: doc.preview_scroll,
        ready: state.visible && !state.editing() && doc.preview_revision == Some(doc.revision),
    });
    (views.preview)(current, panel);
}
