//! 文本恢复只接回已确认的正文。原文档加载器负责建立磁盘基线，正式保存仍走同一份冲突检查。

use super::{components::DocumentSource, resources::DocumentState, session, types::ViewMode};
use bevy::{prelude::World, text::EditableText};
use feathrise_editor_core::recovery::{ApplyDraft, DraftAdapter, DraftCapture, DraftPayload};
use feathrise_editor_documents_model::session::io::decode_body;
use std::hash::{DefaultHasher, Hash, Hasher};

pub(super) const ADAPTER: DraftAdapter = DraftAdapter {
    kind: "text", collect, prepare,
    opened: |world, key| world.resource::<DocumentState>().documents.iter().any(|doc| doc.path == key),
};

fn digest_hex(bytes: &[u8; 32]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn collect(world: &mut World, out: &mut Vec<DraftCapture>) {
    let state = world.resource::<DocumentState>();
    // 关闭标签的草稿仍在同一文档缓存中。与正式保存一样，主帧只冻结有界页的 Arc。
    for doc in &state.documents {
        if state.is_loading(&doc.path) || state.is_saving(&doc.path) || state.file_writes.blocks(&doc.disk.path) {
            continue; // 在途时既不覆盖也不清除上个完整副本。
        }
        // 保存途中继续编辑时，回执能单独改变基线。只看正文修订会一直沿用旧摘要。
        let mut revision = DefaultHasher::new();
        (doc.generation, doc.revision, doc.disk.digest).hash(&mut revision);
        let mut capture = DraftCapture { key: doc.path.clone(), revision: revision.finish(), encode: None };
        if doc.dirty() {
            let pages = doc.pages.clone();
            let path = doc.disk.path.clone();
            let digest = doc.disk.digest;
            capture.encode = Some(Box::new(move || Ok(DraftPayload {
                bytes: pages.iter().map(AsRef::as_ref).collect::<String>().into_bytes(),
                sources: vec![(path, Some(digest_hex(&digest)))],
            })));
        }
        out.push(capture);
    }
}

fn prepare(key: &str, payload: DraftPayload) -> Result<ApplyDraft, String> {
    let [(path, Some(digest))] = payload.sources.as_slice() else {
        return Err("文本草稿缺少唯一的原文件和载入摘要".into());
    };
    let (key, path, digest) = (key.to_owned(), path.clone(), digest.clone());
    let cinematic = feathrise_cinematic::is_cinematic_path(&path);
    let mut body = Some(decode_body(&payload.bytes, cinematic)?.0);
    Ok(Box::new(move |world| {
        let state = world.resource::<DocumentState>();
        let Some(index) = state.documents.iter().position(|doc| doc.path == key) else { return Ok(false); };
        let doc = &state.documents[index];
        if state.io.is_some() || state.is_loading(&key) || state.is_saving(&key) || state.external.ready.is_some()
            || state.file_change_pending(&key) || state.json.edits_path(&key) {
            return Ok(false);
        }
        // 后台检查与实际打开之间可能有外改。只认原加载器给出的真实路径和包含 BOM 的字节摘要。
        if doc.disk.path != path || digest_hex(&doc.disk.digest) != digest || doc.external.observed.is_some() {
            return Err("文本原文件已变化，保留当前文件和恢复副本".into());
        }
        if doc.revision != 0 || doc.dirty() || state.has_pending_form(doc) {
            return Err("文本已在当前会话编辑，保留现有内容和恢复副本".into());
        }
        let binding = doc.source_key();
        let disk = doc.disk.clone();
        if world.query::<(&DocumentSource, &EditableText)>().iter(world).any(|(source, input)| {
            source.key.as_ref() == Some(&binding) && session::input_busy(input)
        }) {
            return Ok(false);
        }
        let mut state = world.resource_mut::<DocumentState>();
        let doc = session::replace_loaded(&mut state, index, disk, body.take().ok_or("文本草稿已采用")?);
        doc.revision = 1; // 新会话保存点仍为 0，恢复正文是可继续编辑的起点，不产生撤销记录。
        if !cinematic { doc.mode = ViewMode::Edit; }
        doc.status = "已恢复文本草稿，尚未保存".into();
        Ok(true)
    }))
}

#[cfg(all(test, feature = "test-support"))]
mod tests;
