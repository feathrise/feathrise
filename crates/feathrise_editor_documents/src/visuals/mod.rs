//! 文档私有绘制的单一实现，场景在原输入及布局系统中分别传入当帧身份。
mod extract;
mod minimap;
mod navigation;
mod preview;
mod syntax;

use bevy::{
    prelude::*,
    render::{ExtractSchedule, RenderApp},
    ui_render::RenderUiSystems,
};
use feathrise_editor_documents_model::visuals::{DocumentViews, syntax::SyntaxPaint};

pub(super) fn install(app: &mut App) {
    app.init_resource::<SyntaxPaint>()
        .init_resource::<feathrise_editor_ui::EditorPalette>()
        .insert_resource(DocumentViews {
            preview: preview::sync,
            navigation: navigation::sync,
            syntax: syntax::sync,
            outline: minimap::update_outline,
            viewport: minimap::sync_viewport,
            pointer: minimap::handle_input,
        });
    if let Some(render) = app.get_sub_app_mut(RenderApp) {
        render
            .init_resource::<extract::SyntaxExtraction>()
            .add_systems(
                ExtractSchedule,
                extract::invalidate
                    .after(RenderUiSystems::ExtractChanges)
                    .before(RenderUiSystems::ExtractCameraViews),
            )
            .add_systems(
                ExtractSchedule,
                extract::begin
                    .after(RenderUiSystems::ExtractTextShadows)
                    .before(RenderUiSystems::ExtractText),
            )
            .add_systems(
                ExtractSchedule,
                extract::color
                    .after(RenderUiSystems::ExtractText)
                    .before(RenderUiSystems::ExtractCursor),
            );
    }
}

/// 导航和语法着色按同一原生视觉行二分，不随滚动位置线性扫描全文。
fn lower_line(count: usize, mut after: impl FnMut(usize) -> bool) -> usize {
    let (mut start, mut end) = (0, count);
    while start < end {
        let mid = start + (end - start) / 2;
        if after(mid) {
            start = mid + 1;
        } else {
            end = mid;
        }
    }
    start
}
