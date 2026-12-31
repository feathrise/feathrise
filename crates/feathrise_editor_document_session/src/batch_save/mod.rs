//! 单文件和批量只采用本次、同根、同代次的保存回执。
use super::resources::DocumentState;
use feathrise_editor_documents_model::{batch_save::components, session::batch_save::{types, resources}};
use resources::DocumentBatchSaveState;
use types::{FileOutcome, SaveReply};
use bevy::prelude::default;
use feathrise_editor_core::save_report::{SaveOwner, SaveState};

mod worker;
mod presentation;
pub(super) use presentation::sync;
pub(super) use worker::save_sources;

pub(super) fn adopt(
    documents: &mut DocumentState,
    state: Option<&mut DocumentBatchSaveState>,
    reply: SaveReply,
) {
    if documents.save_ticket != reply.ticket { return; }
    let mut state = state.filter(|state| documents.last_save_batch && state.ticket == reply.ticket);
    let same_roots = documents.root == reply.roots.assets && documents.project_root == reply.roots.project;
    // 主线程只更新原有限文件行，替换整笔快照，读取方可继续持有之前的清单。
    let mut files = documents.save_files.take();
    if !same_roots { files = None; }
    for receipt in reply.files {
        let doc = documents.documents.iter_mut().find(|doc| {
            same_roots
                && doc.path == receipt.key.path
                && doc.generation == receipt.key.generation
        });
        let (outcome, save_state, detail) = match receipt.result {
            Ok(disk) => {
                if let Some(doc) = doc {
                    doc.history.note_save_result(true);
                    doc.disk = disk;
                    doc.saved_revision = receipt.revision;
                    doc.external = default();
                    let text = if !doc.dirty() {
                        "已保存完整文档"
                    } else if documents.last_save_batch {
                        "已保存点击时的草稿；之后的修改仍未保存"
                    } else {
                        "已保存提交时的完整文档；之后的新增改动仍为草稿"
                    };
                    doc.status = text.into();
                    (FileOutcome::Saved, SaveState::Written, text.into())
                } else {
                    // 磁盘已更新，但新会话即使干净，也不能替旧会话确认采用或允许关闭。
                    (FileOutcome::NotAdopted, SaveState::PendingAdoption, "原文件已写入，当前会话已变化，未采用本次结果".into())
                }
            }
            Err(error) => {
                if let Some(doc) = doc {
                    if error.reached_disk_check { doc.history.note_save_result(false); }
                    doc.status = error.message.clone();
                }
                (FileOutcome::Failed, error.state, error.message)
            }
        };
        if let Some(file) = files.as_mut().and_then(|rows| std::sync::Arc::make_mut(rows).get_mut(receipt.index))
            .filter(|file| file.document.key.as_os_str() == receipt.key.path.as_str()
                && file.document.owner == SaveOwner::Generation(receipt.key.generation)
                && file.document.revision == receipt.revision && file.document.ticket == reply.ticket)
        {
            file.state = save_state;
            file.detail = Some(detail.clone());
        }
        if let Some(state) = state.as_deref_mut()
            && let Some(report) = state
                .files
                .get_mut(receipt.index)
                .filter(|file| file.path == receipt.key.path)
        {
            report.outcome = outcome;
            report.detail = detail;
        }
    }
    documents.save_files = files;
    if let Some(state) = state {
        state.running = false;
        state.hint = if state.files.iter().any(|file| file.outcome == FileOutcome::NotAdopted) {
            "部分文件已写入但未采用，请核对文件和当前会话"
        } else if state.files.iter().any(|file| file.outcome == FileOutcome::Failed) {
            "保存已完成；失败项保留草稿，修正后可重试"
        } else {
            "保存已完成；已写入点击时的草稿快照"
        }
        .into();
    }
}
