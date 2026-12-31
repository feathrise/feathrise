//! 批保存认领请求时冻结逐文件内容和保存点，写入与回执由会话插件处理。
mod messages;
pub mod resources;
pub mod types;
pub use messages::SaveAllDocuments;
pub use resources::DocumentBatchSaveState;
pub use types::{SaveReply, SaveScope};
use super::{resources::DocumentState, types::{IoSlot, SaveRequest}};
use crate::constants::MAX_DOCUMENTS;
use feathrise_editor_core::save_report::SaveState;
use types::{FileReport, FileOutcome, SaveInput};

pub fn request(
    state: &mut DocumentBatchSaveState,
    documents: &mut DocumentState,
    scope: SaveScope,
    content: crate::DocumentContentOperations,
) {
    state.shown = true;
    if documents.io.is_some()
        || documents.pending_load.is_some()
        || super::json::save_busy(documents)
    {
        state.hint = "文件保存、载入或JSON格式化进行中，请完成后再保存".into();
        return; // 单飞背压：保留当前结果与在途票据，不积压用户动作。
    }
    let (label, keys) = match scope {
        SaveScope::All => (
            "全部草稿",
            documents
                .documents
                .iter()
                .filter(|doc| doc.dirty() || doc.has_cinematic_form(&documents.cinematic_forms))
                .map(|doc| doc.source_key())
                .collect::<Vec<_>>(),
        ),
        SaveScope::Batch(keys) => ("最近替换本批的当前草稿", keys),
    };
    if keys.len() > MAX_DOCUMENTS {
        state.hint = "一次最多保存8份文档，范围超限，未启动保存".into();
        return;
    }
    state.scope = label.into();
    state.files.clear();
    state.reset_scroll = true;
    let mut inputs = Vec::with_capacity(keys.len());
    let mut files = Vec::with_capacity(keys.len());
    for key in keys {
        if state.files.iter().any(|file| file.path == key.path) {
            continue;
        }
        let index = state.files.len();
        let mut report = FileReport {
            path: key.path.clone(), // 去重和回执匹配使用完整命名空间；展示时才移除project://。
            outcome: FileOutcome::Pending,
            detail: "正在保存点击时的草稿…".into(),
        };
        let file = match documents
            .documents
            .iter_mut()
            .find(|doc| doc.path == key.path && doc.generation == key.generation)
        {
            Some(doc) => {
                let file = doc.planned_save(&documents.cinematic_forms);
                if doc.has_cinematic_form(&documents.cinematic_forms) {
                    report.outcome = FileOutcome::Failed;
                    report.detail = super::cinematic::FORM_NOTICE.into();
                } else if doc.dirty() {
                    doc.confirm_reload = false;
                    doc.history.break_group(); // 后续连续输入必须另成一步，不能藏在提交保存点内。
                    doc.status = report.detail.clone();
                    inputs.push(SaveInput {
                        index,
                        key,
                        revision: doc.content_revision(),
                        disk: doc.disk.clone(),
                        pages: doc.pages.clone(),
                        source: doc.source.clone(),
                    });
                } else {
                    report.outcome = FileOutcome::Unmodified;
                    report.detail = "没有未保存改动".into();
                }
                file
            }
            None => {
                // 旧替换范围可能已被重载。只展示旧键对应的位置，不借用新会话的修订或写入许可。
                let mut file = key.save_file(documents.physical_path(&key.path).unwrap_or_default(), 0);
                report.outcome = FileOutcome::Failed;
                report.detail = "本批文档已重载或离开会话，请确认当前文件后单独保存".into();
                file.state = SaveState::Skipped;
                file.detail = Some(report.detail.clone());
                file
            }
        };
        files.push(file);
        state.files.push(report);
    }
    state.ticket = documents.begin_save_files(files, true);
    state.running = !inputs.is_empty();
    state.hint = if state.running {
        "后台逐文件校验和保存，失败文件保留草稿"
    } else {
        "此范围没有可保存的修改"
    }
    .into();
    if inputs.is_empty() {
        return;
    }
    let roots = documents.source_roots();
    let ticket = state.ticket;
    documents.saving_batch = inputs.iter().map(|input| input.key.clone()).collect();
    documents.saving = inputs.first().map(|input| input.key.path.clone());
    documents.io = Some(IoSlot::Save {
        roots,
        request: SaveRequest::Batch { ticket, inputs, content },
    });
}
