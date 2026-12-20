//! 场景根据活动工作区授予可见性，插件负责轮廓收集、核验与绘制。

use super::super::{components::*, constants::*, resources::*, types::*};
use bevy::prelude::*;
use feathrise_editor_documents_model::visuals::{
    DocumentViews,
    minimap::{MinimapOutline, MinimapViewport},
};

pub(super) fn sync_visibility(
    documents: Res<DocumentState>,
    mut state: ResMut<DocumentMinimapState>,
    areas: Query<&ComputedNode, With<DocumentEditArea>>,
    mut roots: Query<&mut Node, With<DocumentMinimapRoot>>,
) {
    let shown = documents.visible
        && documents.in_center()
        && documents
            .current()
            .is_some_and(|doc| doc.mode == ViewMode::Edit)
        && areas.single().is_ok_and(|node| {
            node.size().x * node.inverse_scale_factor() >= MINIMAP_MIN_EDITOR_WIDTH
        });
    if state.shown != shown {
        state.shown = shown;
    }
    for mut node in &mut roots {
        let display = if shown { Display::Flex } else { Display::None };
        if node.display != display {
            node.display = display;
        }
    }
}

pub(super) fn update_outline(
    documents: Res<DocumentState>,
    views: Res<DocumentViews>,
    panel: MinimapOutline,
) {
    let identity = documents
        .current()
        .filter(|doc| documents.visible && documents.in_center() && doc.mode == ViewMode::Edit)
        .map(Document::view_revision);
    (views.outline)(identity, panel);
}

pub(super) fn sync_viewport(
    documents: Res<DocumentState>,
    views: Res<DocumentViews>,
    panel: MinimapViewport,
) {
    (views.viewport)(documents.current().map(Document::view_revision), panel);
}
