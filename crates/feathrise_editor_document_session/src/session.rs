//! 后台读写、按身份采用回执及确认原生输入。
use super::{components::DocumentSource, io, resources::DocumentState, types::*};
use feathrise_editor_documents_model::{types::DocumentFormat, document_format};
use bevy::{
    prelude::*,
    tasks::{AsyncComputeTaskPool, IoTaskPool, futures::check_ready},
    text::EditableText,
};
use std::sync::Arc;

/// 本帧官方输入先应用，然后捕获完整业务值，最后才允许保存或切换资产。
pub fn capture_edits(
    mut state: ResMut<DocumentState>,
    capture: Option<Res<super::history::HistoryCapture>>,
    sources: Query<(&DocumentSource, &EditableText), Changed<EditableText>>,
) {
    if sources.is_empty() {
        return;
    } // 稳定帧不复制全文，也不标记草稿资源Changed。
    if state.active.as_deref().is_some_and(|path| state.is_loading(path)) {
        return; // 即使其他入口切回Edit，旧绑定的本帧残余输入也不能写进待替换正文。
    }
    for (binding, text) in &sources {
        let Some(doc) = state.current().filter(|doc| doc.mode == ViewMode::Edit && !state.file_writes.blocks(&doc.disk.path)) else {
            return;
        };
        if !text.is_composing()
            && binding.key.as_ref() == Some(&doc.source_key())
            && text.value() != doc.source_text()
        {
            let confirmed = text.value().to_string(); // 只复制实际变化的已确认全文；光标与IME候选不复制缓冲。
            let after = super::history::Selection::read(text);
            let context = capture.as_ref().map_or(
                super::history::EditContext { after, ..default() },
                |capture| capture.context(&doc.source_key(), after),
            );
            state.current_mut().unwrap().edit_with(&confirmed, context);
        }
    }
}

/// 状态层在受理保存时已经冻结快照并占用唯一 IO 槽。启动时原位接管，绝不重新读取当前标签。
fn poll_io(state: &mut DocumentState) -> Option<IoResult> {
    if let Some(IoSlot::Running(task)) = &mut state.io {
        return check_ready(task);
    }
    let Some(IoSlot::Save { roots, request }) = state.io.take() else { return None; };
    state.io = Some(IoSlot::Running(IoTaskPool::get().spawn(async move {
        match request {
            SaveRequest::One { path, generation, revision, disk, pages } => IoResult::Saved {
                result: io::save_source(&roots, &path, &disk, &pages),
                path, generation, revision,
            },
            SaveRequest::Batch { ticket, inputs, content } => {
                IoResult::SavedBatch(super::batch_save::save_sources(ticket, roots, inputs, content).await)
            }
        }
    })));
    None
}

/// IO和解析各一个槽；结果只在路径、文档代次及内容修订仍一致时原子采用。
pub fn drive_tasks(
    mut state: ResMut<DocumentState>,
    ui_layouts: Option<Res<feathrise_editor_documents_model::ui_layout::UiLayouts>>,
    content: Res<feathrise_editor_documents_model::DocumentContentOperations>,
    mut batch: Option<ResMut<feathrise_editor_documents_model::session::DocumentBatchSaveState>>,
    sources: Query<&EditableText, With<DocumentSource>>,
) {
    if state.io.is_some()
        && let Some(result) = poll_io(&mut state)
    {
        state.io = None;
        state.loading = None; // 成功、失败及旧票据均结清读取身份，失败后原草稿可以重新编辑。
        let sidebar_load = std::mem::take(&mut state.sidebar_rules.loading);
        state.saving = None;
        state.saving_batch.clear();
        match result {
            IoResult::Checked(reply) => state.external.ready = Some(reply),
            IoResult::SavedBatch(reply) => super::batch_save::adopt(&mut state, batch.as_deref_mut(), reply),
            IoResult::Loaded(request, result) => {
                let central = state.active.as_deref() == Some(&request.path);
                if (sidebar_load && state.sidebar_rules.path.as_deref() == Some(&request.path))
                    || (!sidebar_load && central && request.ticket == state.load_ticket) {
                    let current = state.documents.iter().find(|doc| doc.path == request.path)
                        .map(|doc| (doc.source_key(), doc.revision));
                    match result {
                        Ok(_) if current != request.expected_document => {
                            // 输入解绑之外仍复核完整旧会话身份，不能覆盖确认后发生的撤销或业务改字。
                            let error = "重新载入期间文档已变化，已取消载入；当前草稿和历史已保留";
                            state.load_error(&request.path, error.into(), central, sidebar_load);
                        }
                        Ok((disk, pages)) => {
                            let format =
                                document_format(&request.path).expect("IO只采用白名单文本文档");
                            let document = Document {
                                path: request.path.clone(),
                                format,
                                generation: request.ticket,
                                disk,
                                pages: pages.pages,
                                source: pages.text,
                                revision: 0,
                                saved_revision: 0,
                                history: default(),
                                mode: ViewMode::Preview,
                                preview_scroll: Vec2::ZERO,
                                preview: Arc::new(Vec::new()),
                                preview_revision: None,
                                preview_clipped: false,
                                confirm_reload: false,
                                external: default(),
                                status: if super::cinematic::is_path(&request.path) {
                                    ""
                                } else if format == DocumentFormat::Markdown {
                                    "Markdown排版预览 · UTF-8 · 保存写回完整文件"
                                } else {
                                    "原文预览 · UTF-8 · 保存写回完整文件"
                                }
                                .into(),
                            };
                            if let Some(old) = state
                                .documents
                                .iter_mut()
                                .find(|doc| doc.path == request.path)
                            {
                                *old = document;
                            } else {
                                state.documents.push(document);
                            }
                            if central { state.error.clear(); }
                            if state.sidebar_rules.path.as_deref() == Some(&request.path) {
                                state.sidebar_rules.error.clear();
                            }
                        }
                        Err(error) => {
                            state.load_error(&request.path, error, central, sidebar_load);
                        }
                    }
                }
            }
            IoResult::Saved {
                path,
                generation,
                revision,
                result,
            } => {
                // 保存是用户显式发出的文件动作，即使已切资产也要结清原文档，不污染新文档。
                if let Some(doc) = state
                    .documents
                    .iter_mut()
                    .find(|doc| doc.path == path && doc.generation == generation)
                {
                    match result {
                        Ok(disk) => {
                            doc.disk = disk;
                            doc.saved_revision = revision;
                            doc.external = default();
                            doc.status = if doc.dirty() {
                                "已保存提交时的完整文档；之后的新增改动仍为草稿"
                            } else {
                                "已保存完整文档"
                            }
                            .into();
                        }
                        Err(error) => doc.status = error,
                    }
                }
            }
        }
    }
    // 先采用已完成核对，再启动新加载；刷新代次不能使本帧刚启动的加载票据失效。
    if state.external.ready.is_some() || (state.external.available && state.external.requested && state.io.is_none()) {
        let busy = sources.iter().any(|text| text.is_composing()
            || text.pending_paste.is_some() || !text.pending_edits.is_empty());
        super::external::drive(&mut state, busy);
    }
    if state.io.is_none() {
        let request = state.pending_load.take().or_else(|| state.sidebar_load_request());
        if let Some(request) = request {
            let roots = state.source_roots();
            state.loading = Some(request.clone());
            state.io = Some(IoSlot::Running(IoTaskPool::get().spawn(async move {
                let result = feathrise_editor_documents_model::session::io::load_source(&roots, &request.path);
                IoResult::Loaded(request, result)
            })));
        }
    }
    if state.parser.is_some()
        && let Some(result) = state.parser.as_mut().and_then(check_ready)
    {
        state.parser = None;
        if let Some(doc) = state.documents.iter_mut().find(|doc| {
            doc.path == result.path
                && doc.generation == result.generation
                && doc.revision == result.revision
        }) {
            doc.preview = result.pages;
            doc.preview_clipped = result.clipped;
            doc.preview_revision = Some(result.revision);
        }
    }
    if state.parser.is_none() && state.visible {
        if let Some(doc) = state.current().filter(|doc| {
            !state.editing() && doc.preview_revision != Some(doc.revision)
                && !(state.in_center() && (super::animation_controller::owns_document(&doc.path, doc.mode)
                    || ui_layouts.is_some() && super::ui_layout::is_document(&doc.path, &doc.source)))
        }) {
            let path = doc.path.clone();
            let generation = doc.generation;
            let revision = doc.revision;
            let pages = doc.pages.clone();
            let format = doc.format;
            let parse = content.parse_preview; // 后台仅捕获静态操作，不捕获World或另一份会话。
            state.parser = Some(AsyncComputeTaskPool::get().spawn(async move {
                let parsed = parse(format, &pages);
                PreviewResult {
                    path,
                    generation,
                    revision,
                    pages: parsed.pages,
                    clipped: parsed.clipped,
                }
            }));
        }
    }
}
