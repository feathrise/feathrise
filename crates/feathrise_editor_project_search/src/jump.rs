//! 只读搜索结果通过既有文档标签加载，完整身份验证后选择并露出真实匹配。

use feathrise_editor_documents_model::{
    components::{DocumentScrollState, DocumentSource},
    navigation::reveal::reveal_selection,
    session::{DocumentContext, DocumentState, types::{Document, ViewMode}},
};
use super::{
    components::SearchLabel,
    control::SearchGate,
    resources::AssetSearchState,
    types::*,
    workspace::ReferenceWorkspace,
};
use feathrise_editor_documents_model::ui_layout::input_pending;
use bevy::{
    input_focus::{FocusCause, InputFocus},
    prelude::*,
    text::{EditableText, FontCx, LayoutCx, TextLayoutInfo},
};

pub(super) fn identity_matches(identity: &ContentIdentity, doc: &Document) -> bool {
    match identity {
        ContentIdentity::Draft(stamp) => {
            doc.source_key() == stamp.key && doc.revision == stamp.revision
        }
        ContentIdentity::Disk(digest) => &doc.disk.digest == digest && doc.revision == 0,
        ContentIdentity::ProjectSource(_) | ContentIdentity::SceneGlb => false,
    }
}

fn session<'a>(
    browser: Mut<'a, AssetSearchState>,
    center: Option<Mut<'a, ReferenceWorkspace>>,
    pending: impl Fn(&AssetSearchState) -> bool,
) -> Mut<'a, AssetSearchState> {
    center.filter(|tab| pending(&tab.search))
        .map_or(browser, |tab| tab.map_unchanged(|tab| &mut tab.search))
}

const SOURCE_CHANGED: &str = "文件在搜索后已变化，请重新检查或搜索，当前草稿已保留";

fn reject_source(state: &mut AssetSearchState, hint: &str) {
    // 首次打开的磁盘文件不在草稿快照里。回读不符时同时撤销缺失报告的定位票据。
    if state.missing_assets {
        state.mark_stale(hint);
    } else {
        state.hint = hint.into();
        state.jump = None;
    }
}

pub(super) fn prepare(
    editor: Res<DocumentContext>,
    gate: SearchGate,
    mut documents: ResMut<DocumentState>,
    mut state: ResMut<AssetSearchState>,
    mut references: Option<ResMut<ReferenceWorkspace>>,
) {
    let mut state = session(state.reborrow(), references.as_mut().map(ResMut::reborrow), |state| state.jump.is_some());
    let Some(jump) = &state.jump else {
        return;
    };
    if gate.followup_blocked(&editor, state.diagnostic)
        || documents
            .expanded
            .as_ref()
            .is_none_or(|tab| tab.path != jump.path)
    {
        state.jump = None;
        return;
    }
    if documents.is_loading(&jump.path) {
        return; // 保留定位意图，载入成功后再校验新正文；不得把待丢弃的旧正文切回编辑。
    }
    let Some(doc) = documents.current_mut().filter(|doc| doc.path == jump.path) else {
        if !documents.error.is_empty() {
            reject_source(&mut state, &documents.error);
        }
        return;
    };
    if !identity_matches(&jump.identity, doc) || doc.source.get(jump.range.clone()).is_none() {
        reject_source(&mut state, SOURCE_CHANGED);
        return;
    }
    if doc.mode != ViewMode::Edit {
        doc.mode = ViewMode::Edit;
    } // 预览和Markdown结果也进入同一个源码输入，不创建第二套编辑器。
}

pub(super) fn select(
    editor: Res<DocumentContext>,
    gate: SearchGate,
    documents: Res<DocumentState>,
    mut state: ResMut<AssetSearchState>,
    mut references: Option<ResMut<ReferenceWorkspace>>,
    inputs: Query<&EditableText, Without<DocumentSource>>,
    mut sources: Query<(Entity, &DocumentSource, &mut EditableText)>,
    mut labels: Query<(&SearchLabel, &mut Text)>,
    mut font: ResMut<FontCx>,
    mut layout: ResMut<LayoutCx>,
    mut focus: ResMut<InputFocus>,
) {
    let mut state = session(state.reborrow(), references.as_mut().map(ResMut::reborrow), |state| state.jump.is_some());
    if state.jump.is_none() {
        return;
    }
    if gate.followup_blocked(&editor, state.diagnostic) || focus.get().is_some()
        || inputs.iter().any(|input| input.is_composing() || input.pending_paste.is_some())
    {
        state.jump = None;
        return;
    }
    let jump = state.jump.as_ref().unwrap();
    let Some(doc) = documents
        .current()
        .filter(|doc| documents.visible && doc.mode == ViewMode::Edit && doc.path == jump.path)
    else {
        return;
    };
    let Ok((entity, binding, mut text)) = sources.single_mut() else {
        return;
    };
    if binding.key.as_ref() != Some(&doc.source_key()) {
        return;
    }
    if !identity_matches(&jump.identity, doc) {
        reject_source(&mut state, SOURCE_CHANGED);
        return;
    }
    if text.is_composing() || text.pending_paste.is_some() {
        state.jump = None;
        return;
    }
    // 切换文档会排队清空导航栏并将正文移到开头。等待这些编辑落地，下一帧再核对
    // 焦点和内容身份，避免把控件初始化当成作者接管输入，或让初始化覆盖匹配选区。
    if !text.pending_edits.is_empty() || inputs.iter().any(|input| !input.pending_edits.is_empty()) {
        return;
    }
    let range = jump.range.clone();
    text.editor
        .driver(&mut font.context, &mut layout.0)
        .select_byte_range(range.start, range.end);
    focus.set(entity, FocusCause::Navigated);
    state.reveal = Some(JumpReveal {
        source: entity,
        document: doc.source_key(),
        revision: doc.revision,
        range,
    });
    // 中央文档激活会重排同一F12根；未变的结果文案也需刷新原生文字测量，
    // 避免沿用激活前的排版缓存而漏绘。仅成功定位时更新固定16行，不在稳定帧刷新。
    for (label, mut text) in &mut labels {
        if matches!(label, SearchLabel::Row(_)) {
            text.set_changed();
        }
    }
    state.jump = None;
    state.hint = "已在中央定位匹配 · 搜索结果保持只读".into();
}

pub(super) fn reveal(
    documents: Res<DocumentState>,
    mut state: ResMut<AssetSearchState>,
    mut references: Option<ResMut<ReferenceWorkspace>>,
    mut sources: Query<(
        Entity,
        &DocumentSource,
        &mut EditableText,
        &ComputedNode,
        &TextLayoutInfo,
        &mut DocumentScrollState,
    )>,
) {
    let mut state = session(state.reborrow(), references.as_mut().map(ResMut::reborrow), |state| state.reveal.is_some());
    if state.reveal.is_none() {
        return;
    }
    let target = state.reveal.take().unwrap();
    let Some(doc) = documents.current().filter(|doc| {
        documents.visible && doc.source_key() == target.document && doc.revision == target.revision
    }) else {
        return;
    };
    let Ok((entity, binding, mut text, node, layout, mut preservation)) =
        sources.single_mut()
    else {
        return;
    };
    if entity == target.source
        && binding.key.as_ref() == Some(&doc.source_key())
        && !input_pending(&text)
        && text.editor.raw_selection().text_range() == target.range
    {
        reveal_selection(node, layout, &mut text.viewport, &mut preservation);
    }
}
