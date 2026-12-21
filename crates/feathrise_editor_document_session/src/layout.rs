//! 文档草稿与设计画布复用同一套历史和文件身份。独立工作台启用画布后才运行。
use super::{DocumentStage, SceneEditorSystemSet, resources::DocumentState, types::{Document, ViewMode}};
use bevy::{prelude::*, tasks::{AsyncComputeTaskPool, futures::check_ready}};
use feathrise_editor_documents_model::{
    session::{io, ui_layout::is_document},
    ui_layout::{Identity, Job, LayoutEditor, LayoutHeader, LayoutInput, LayoutSystems, Prepared, Request, UiLayouts},
};
use feathrise_ui_bsn::UiLayout;
use std::sync::Arc;

pub fn install(app: &mut App) {
    app.add_systems(Update, (
        capture.in_set(LayoutSystems::Capture).before(LayoutSystems::Input).in_set(SceneEditorSystemSet::Input),
        dispatch.in_set(LayoutSystems::Dispatch).after(LayoutSystems::Input).in_set(SceneEditorSystemSet::Input),
        sync.in_set(LayoutSystems::Adopt).after(DocumentStage::Drive).in_set(SceneEditorSystemSet::Tasks),
        header.after(DocumentStage::Present).before(LayoutSystems::Display).in_set(SceneEditorSystemSet::Presentation),
    ).run_if(resource_exists::<UiLayouts>));
}

fn active(docs: &DocumentState) -> Option<&Document> {
    docs.current().filter(|doc| docs.in_center() && doc.mode == ViewMode::Preview
        && is_document(&doc.path, &doc.source))
}

fn editable(state: &UiLayouts, docs: &DocumentState, doc: &Document) -> bool {
    state.job.is_none() && state.layout.is_some()
        && state.key.as_ref().is_some_and(|key| key.matches(doc.view_revision()))
        && !docs.file_change_pending(&doc.path) && !docs.is_loading(&doc.path)
}

fn mounted<'a>(input: &LayoutInput, docs: &'a DocumentState, header: &LayoutHeader) -> Option<&'a Document> {
    if !input.open || input.close_requested { return None; }
    let target = header.target.as_ref()?;
    active(docs).filter(|doc| target.matches(doc.view_revision()))
}

fn capture(docs: Res<DocumentState>, state: Res<UiLayouts>,
    header: Res<LayoutHeader>, mut input: ResMut<LayoutInput>) {
    let doc = mounted(&input, &docs, &header);
    input.active = doc.is_some();
    input.editable = doc.is_some_and(|doc| editable(&state, &docs, doc));
}

/// 只把本帧按钮或画布松手交回同一文档。切换标签、重开同名文件或修改源码都不能复用旧命令。
fn dispatch(mut docs: ResMut<DocumentState>, mut state: ResMut<UiLayouts>, mut input: ResMut<LayoutInput>,
    header: Res<LayoutHeader>, layout_editor: Res<LayoutEditor>) {
    let Some(request) = input.bypass_change_detection().request.take() else { return; };
    let Some(doc) = mounted(&input, &docs, &header) else { return; };
    match request {
        Request::KeepDraft | Request::Reload => {
            let path = doc.path.clone();
            if matches!(request, Request::KeepDraft) { docs.keep_draft(&path); }
            else { docs.reload_document(&path, false); }
        }
        Request::Source => {
            if let Some(doc) = docs.current_mut() { doc.mode = ViewMode::Edit; }
        }
        Request::Edit(edit) if editable(&state, &docs, doc) => {
            let key = doc.view_revision().into();
            let (before, pages, crlf) = (doc.source.clone(), doc.pages.clone(), doc.disk.crlf);
            let original = state.layout.clone().expect("当前画布已采用");
            let selected = state.selected.clone();
            let prepare = layout_editor.edit;
            state.notice.clear();
            // 布局变更与源文本分块共用一个后台槽，沿用源码编辑保留混合换行的算法。
            state.job = Some(Job {
                key,
                editing: true,
                task: AsyncComputeTaskPool::get().spawn(async move {
                    let Some((layout, source, selected)) = prepare(&original, &before, selected, edit)? else {
                        return Ok(Prepared { layout: original, document: None });
                    };
                    let raw = io::edited_source(&pages, &before, &source, crlf);
                    Ok(Prepared { layout, document: Some((source, io::source_pages(&raw), selected)) })
                }),
            });
        }
        Request::Edit(_) => {}
    }
}

fn header(docs: Res<DocumentState>, state: Res<UiLayouts>, mut header: ResMut<LayoutHeader>) {
    let doc = active(&docs);
    let same = match (&header.target, doc) {
        (Some(key), Some(doc)) => key.matches(doc.view_revision()),
        (None, None) => true,
        _ => false,
    };
    let current = doc.is_some_and(|doc| state.key.as_ref().is_some_and(|key| key.matches(doc.view_revision())));
    let conflict = doc.is_some_and(|doc| doc.external.warning);
    let confirm_reload = doc.is_some_and(|doc| doc.confirm_reload);
    let receipt = doc.map_or("", |doc| doc.status.as_str());
    // 保持相同回执与修订时不重建控件树，保留未提交字段、焦点和滚动位置。
    if !same || header.current != current || header.conflict != conflict
        || header.confirm_reload != confirm_reload || header.receipt != receipt {
        *header = LayoutHeader { target: doc.map(|doc| doc.view_revision().into()),
            current, conflict, confirm_reload, receipt: receipt.to_owned() };
    }
}

fn sync(
    mut state: ResMut<UiLayouts>,
    mut docs: ResMut<DocumentState>,
    input: Res<LayoutInput>,
) {
    let result = state
        .bypass_change_detection()
        .job
        .as_mut()
        .and_then(|job| check_ready(&mut job.task));
    if let Some(result) = result {
        let job = state.job.take().expect("回执属于当前后台任务");
        let current = active(&docs).is_some_and(|doc| input.open && job.key.matches(doc.view_revision()));
        if let Some(doc) = docs.documents.iter_mut().find(|doc| job.key.matches(doc.view_revision())) {
            match result {
                Ok(ready) => {
                    let mut chosen = state.selected.clone();
                    if let Some((source, pages, selected)) = ready.document {
                        doc.replace_content(source, pages, default());
                        chosen = selected;
                    }
                    if current {
                        let same = state.key.as_ref().is_some_and(|key| {
                            key.path == job.key.path && key.generation == job.key.generation
                        });
                        if !same || ready.layout.root.find(&chosen).is_none() {
                            chosen = ready.layout.root.id.clone();
                        }
                        state.selected = chosen;
                        state.key = Some(Identity {
                            revision: doc.revision,
                            ..job.key
                        });
                        state.layout = Some(ready.layout);
                        state.notice.clear();
                    }
                }
                Err(error) if current => {
                    state.notice = error;
                    if !job.editing {
                        state.key = Some(job.key);
                        state.layout = None;
                    }
                }
                Err(_) => {}
            }
        }
    }
    let current = active(&docs).filter(|_| input.open);
    if state.job.is_some() { return; }
    if let Some(doc) = current {
        if state.key.as_ref().is_some_and(|key| key.matches(doc.view_revision())) { return; }
        let key = doc.view_revision().into();
        // 文件或源码修订采用前隐藏上一个界面，避免异步结果落到别的标签。
        state.layout = None;
        state.interactive = false;
        state.notice = "正在读取界面…".into();
        let source = doc.source.clone();
        state.job = Some(Job {
            key,
            editing: false,
            task: AsyncComputeTaskPool::get().spawn(async move {
                Ok(Prepared {
                    layout: Arc::new(UiLayout::parse_document(&source)?),
                    document: None,
                })
            }),
        });
    } else if state.key.is_some() {
        state.key = None;
        state.layout = None;
    }
}
