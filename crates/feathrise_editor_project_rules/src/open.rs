//! 首次进入准备同一个主资产根内的规则文件，切页复用已有读盘任务。
use bevy::{
    prelude::*,
    tasks::{IoTaskPool, Task, futures::check_ready},
};
use feathrise_editor_documents_model::session::{DocumentNotice, DocumentState, rules::*};
use feathrise_editor_file_manager_model::project_files::EditorProjectFileCatalog;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(PartialEq, Eq)]
struct Context {
    project: PathBuf,
    assets: PathBuf,
    generation: Option<u64>,
}

impl Context {
    fn current(catalog: Option<&EditorProjectFileCatalog>) -> Option<Self> {
        let bound = feathrise_editor_core::editor_project_paths();
        Some(Self {
            project: catalog
                .and_then(|c| c.project_root())
                .or_else(|| bound.map(|p| p.project_root()))?
                .to_owned(),
            assets: catalog
                .and_then(|c| c.asset_root())
                .or_else(|| bound.map(|p| p.asset_root()))?
                .to_owned(),
            generation: catalog.and_then(|c| c.source_context()),
        })
    }
}

pub(super) struct OpenTask {
    context: Context,
    cancelled: Arc<AtomicBool>,
    work: Task<Result<(PathBuf, bool), String>>,
}

pub(super) fn drive(
    mut job: Local<Option<OpenTask>>,
    mut request: ResMut<RuleOpenRequest>,
    catalog: Option<Res<EditorProjectFileCatalog>>,
    mut status: MessageWriter<DocumentNotice>,
    mut documents: ResMut<DocumentState>,
) {
    let current = || Context::current(catalog.as_deref());
    let shown = documents.rules_in_sidebar();
    if let Some(active) = job.as_mut() {
        let valid = shown && current().as_ref() == Some(&active.context);
        if !valid {
            active.cancelled.store(true, Ordering::Release);
        } else if !active.cancelled.load(Ordering::Acquire) {
            request.0 = false; // 同一个文件正在准备，回执按当前工具选择表单。
        }
        let Some(result) = check_ready(&mut active.work) else {
            return;
        };
        if valid && !active.cancelled.load(Ordering::Acquire) {
            match result {
                Ok((path, created)) => {
                    // 加载与当前属性/交互页分离，后台文件回执不会改变中央文档或已选作用域。
                    let message = match load_sidebar_project_rules_document(&mut documents, &path) {
                        Ok(()) if created => "已创建工程规则文件".into(),
                        Ok(()) => "已找到工程规则文件".into(),
                        Err(error) => {
                            set_sidebar_project_rules_error(&mut documents, error.clone());
                            error
                        }
                    };
                    status.write(DocumentNotice(message));
                }
                Err(error) => {
                    set_sidebar_project_rules_error(&mut documents, error.clone());
                    status.write(DocumentNotice(error));
                }
            }
        }
        *job = None;
    }
    if !std::mem::take(&mut request.0) || !shown {
        return;
    }
    // 同一个工程中选择其他表单直接复用已读的文档，首次读取才走磁盘。
    if sidebar_project_rules_ready(&documents) {
        set_sidebar_project_rules_error(&mut documents, String::new());
        return;
    }
    let Some(context) = current() else {
        let message: String = "请先打开要编辑规则的独立工程".into();
        set_sidebar_project_rules_error(&mut documents, message.clone());
        status.write(DocumentNotice(message));
        return;
    };
    set_sidebar_project_rules_error(&mut documents, String::new());
    let root = context.project.clone();
    let assets = context.assets.clone();
    let cancelled = Arc::new(AtomicBool::new(false));
    let cancel = cancelled.clone();
    status.write(DocumentNotice("正在打开工程规则…".into()));
    *job = Some(OpenTask {
        context,
        cancelled,
        work: IoTaskPool::get().spawn(async move { open_or_create(&root, &assets, &cancel) }),
    });
}
