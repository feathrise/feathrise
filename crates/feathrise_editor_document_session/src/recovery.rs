//! 文本恢复只接回已确认的正文。原文档加载器负责建立磁盘基线，正式保存仍走同一份冲突检查。

use super::{cinematic, components::DocumentSource, resources::DocumentState, session, types::{Document, DocumentVersion, ViewMode}};
use bevy::{ecs::system::RunSystemOnce, prelude::{Mut, Resource, World}, text::EditableText};
use feathrise_editor_core::recovery::{ApplyDraft, DraftAdapter, DraftCapture, DraftPayload, DraftProgress, DraftStep};
use feathrise_editor_documents_model::session::io::decode_body;
use std::{collections::BTreeMap, sync::{Arc, Weak}};

pub(super) const ADAPTER: DraftAdapter = DraftAdapter {
    kind: "text", collect, prepare,
    bind: |world, key| {
        let (_, doc) = opened(world.resource(), key)?;
        let version = Identity::of(doc);
        Some(Box::new(move |world, key| {
            let (_, current) = opened(world.resource(), key)?;
            Some(version.matches(current))
        }))
    },
};

/// 停放标签仍持有文档。关签后的缓存只供继续编辑与保存，不能凭缓存接管旧稿。
fn opened<'a>(state: &'a DocumentState, key: &str) -> Option<(usize, &'a Document)> {
    let active = state.active.as_deref() == Some(key) && (state.visible || cinematic::in_scene(state));
    let rules = state.rules_in_sidebar() && state.rules_sidebar_document().is_some_and(|doc| doc.path == key);
    if !active && !rules && !state.has_tab_path(key) { return None; }
    state.documents.iter().enumerate().find(|(_, doc)| doc.path == key)
}

// 改名后同路径、同代次、同修订和相同磁盘摘要仍可能来自不同的正文。
// 接管与采集都用原文身份，不在主帧拼接或哈希全文。
struct Identity {
    version: DocumentVersion,
    source: Weak<str>,
    disk: [u8; 32],
}

impl Identity {
    fn of(doc: &Document) -> Self {
        Self { version: DocumentVersion::of(doc), source: Arc::downgrade(&doc.source), disk: doc.disk.digest }
    }

    fn matches(&self, doc: &Document) -> bool {
        self.version.matches(doc) && self.disk == doc.disk.digest
            && self.source.upgrade().is_some_and(|original| Arc::ptr_eq(&original, &doc.source))
    }
}

fn digest_hex(bytes: &[u8; 32]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// 只跟踪本会话采过的脏正文和已接管的副本。上次退出后未接管的副本仍由用户决定。
#[derive(Default, Resource)]
struct Tracked {
    serial: u64,
    dirty: BTreeMap<String, (Identity, u64)>,
}

impl Tracked {
    fn revision(&mut self, doc: &Document) -> u64 {
        if let Some((last, serial)) = self.dirty.get(&doc.path) && last.matches(doc) {
            return *serial;
        }
        self.serial = self.serial.wrapping_add(1);
        self.dirty.insert(doc.path.clone(), (Identity::of(doc), self.serial));
        self.serial
    }
}

fn collect(world: &mut World, out: &mut Vec<DraftCapture>) {
    let mut tracked = std::mem::take(&mut *world.get_resource_or_init::<Tracked>());
    let state = world.resource::<DocumentState>();
    // 缓存淘汰和文件整理只移除干净文档。撤销或保存后若在下次采样前移出，仍要退役旧副本。
    tracked.dirty.retain(|key, _| {
        if state.documents.iter().any(|doc| &doc.path == key) || state.is_loading(key)
            || state.is_saving(key) || state.file_change_pending(key) { return true; }
        out.push(DraftCapture { key: key.clone(), revision: 0, encode: None });
        false
    });
    // 关闭标签的草稿仍在同一文档缓存中。与正式保存一样，主帧只冻结有界页的 Arc。
    for doc in &state.documents {
        if state.is_loading(&doc.path) || state.is_saving(&doc.path) || state.file_writes.blocks(&doc.disk.path) {
            continue; // 在途时既不覆盖也不清除上个完整副本。
        }
        let mut capture = DraftCapture { key: doc.path.clone(), revision: doc.revision, encode: None };
        if doc.dirty() {
            capture.revision = tracked.revision(doc);
            let pages = doc.pages.clone();
            let path = doc.disk.path.clone();
            let digest = doc.disk.digest;
            capture.encode = Some(Box::new(move || Ok(DraftPayload {
                bytes: pages.iter().map(AsRef::as_ref).collect::<String>().into_bytes(),
                sources: vec![(path, Some(digest_hex(&digest)))],
            })));
        } else { tracked.dirty.remove(&doc.path); }
        out.push(capture);
    }
    *world.resource_mut::<Tracked>() = tracked;
}

fn prepare(key: &str, payload: DraftPayload) -> Result<ApplyDraft, String> {
    let [(path, Some(digest))] = payload.sources.as_slice() else {
        return Err("文本草稿缺少唯一的原文件和载入摘要".into());
    };
    let (key, path, digest) = (key.to_owned(), path.clone(), digest.clone());
    let cinematic = feathrise_cinematic::is_cinematic_path(&path);
    let mut body = Some(decode_body(&payload.bytes, cinematic)?.0);
    Ok(Box::new(move |world, step| {
        let state = world.resource::<DocumentState>();
        let Some((index, doc)) = opened(state, &key) else { return Ok(DraftProgress::Busy); };
        if state.io.is_some() || state.is_loading(&key) || state.is_saving(&key) || state.external.ready.is_some()
            || state.file_change_pending(&key) || state.json.edits_path(&key) {
            return Ok(DraftProgress::Busy);
        }
        // 后台检查与实际打开之间可能有外改。只认原加载器给出的真实路径和包含 BOM 的字节摘要。
        if doc.disk.path != path || digest_hex(&doc.disk.digest) != digest || doc.external.observed.is_some() {
            return Err("文本原文件已变化，保留当前文件和恢复副本".into());
        }
        if doc.revision != 0 || doc.dirty() || state.has_pending_form(doc) {
            return Err("文本已在当前会话编辑，保留现有内容和恢复副本".into());
        }
        let binding = doc.source_key();
        let mut bound = false;
        for (source, input) in world.query::<(&DocumentSource, &EditableText)>().iter(world) {
            if source.key.as_ref() != Some(&binding) { continue; }
            if session::input_busy(input) { return Ok(DraftProgress::Busy); }
            bound = true;
        }
        if step == DraftStep::Probe { return Ok(DraftProgress::Ready); }
        let body = body.take().ok_or("文本草稿已采用")?;
        let revision = world.resource_scope(|world, mut state: Mut<DocumentState>| {
            let disk = state.documents[index].disk.clone();
            let doc = session::replace_loaded(&mut state, index, disk, body);
            doc.revision = 1; // 新会话保存点仍为 0，恢复正文是可继续编辑的起点，不产生撤销记录。
            if !cinematic { doc.mode = ViewMode::Edit; }
            doc.status = "已恢复文本草稿，尚未保存".into();
            // 首次采样前就可能输入、保存并关签。只把本次接回的正文登记为已持有。
            world.get_resource_or_init::<Tracked>().revision(doc)
        });
        if bound {
            // 恢复发生在 Last，常规绑定已经结束。立即沿原入口换代，避免下一帧首键写进旧正文后被丢弃。
            world.run_system_once(super::native::bind).expect("已挂载正文的原生输入资源");
        }
        Ok(DraftProgress::Adopted(revision))
    }))
}

#[cfg(all(test, feature = "test-support"))]
mod tests;
