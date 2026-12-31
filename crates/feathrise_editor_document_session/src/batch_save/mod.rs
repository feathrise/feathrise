//! 只采用本批、同根、同代次的保存回执。
use super::resources::DocumentState;
use feathrise_editor_documents_model::{batch_save::components, session::batch_save::{types, resources}};
use resources::DocumentBatchSaveState;
use types::{FileOutcome, SaveReply};
use bevy::prelude::default;

mod worker;
mod presentation;
pub(super) use presentation::sync;
pub(super) use worker::save_sources;

pub(super) fn adopt(
    documents: &mut DocumentState,
    state: Option<&mut DocumentBatchSaveState>,
    reply: SaveReply,
) {
    let mut state = state.filter(|state| state.ticket == reply.ticket);
    for receipt in reply.files {
        let doc = documents.documents.iter_mut().find(|doc| {
            documents.root == reply.root
                && doc.path == receipt.key.path
                && doc.generation == receipt.key.generation
        });
        let (outcome, detail) = match receipt.result {
            Ok(disk) => {
                let detail = if let Some(doc) = doc {
                    doc.history.note_save_result(true);
                    doc.disk = disk;
                    doc.saved_revision = receipt.revision;
                    doc.external = default();
                    let text = if doc.dirty() {
                        "已保存点击时的草稿；之后的修改仍未保存"
                    } else {
                        "已保存完整文档"
                    };
                    doc.status = text.into();
                    text
                } else {
                    "已保存原文件；当前不同代次的会话保持"
                };
                (FileOutcome::Saved, detail.into())
            }
            Err(error) => {
                if let Some(doc) = doc {
                    if error.reached_disk_check { doc.history.note_save_result(false); }
                    doc.status = error.message.clone();
                }
                (FileOutcome::Failed, error.message)
            }
        };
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
    if let Some(state) = state {
        state.running = false;
        state.hint = if state
            .files
            .iter()
            .any(|file| file.outcome == FileOutcome::Failed)
        {
            "保存已完成；失败项保留草稿，修正后可重试"
        } else {
            "保存已完成；已写入点击时的草稿快照"
        }
        .into();
    }
}
