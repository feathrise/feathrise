//! 文件整理占用源路径时保留可读文档，成功回执把干净标签交接到实际磁盘地址。

use super::{resources::DocumentState, source::{is_project, project_key}, types::ViewMode};
use crate::document_format;
use feathrise_editor_file_access::receipt_relative_path;
use feathrise_editor_project_browser_model::file_operations::{FileOperationReceipt, FileSources, path_key};
use std::path::{Path, PathBuf};

pub const FILE_CHANGE_PENDING: &str = "正在整理此文件，收到文件任务回执后可编辑";

impl DocumentState {
    /// 回执采用前原磁盘基线仍在变化。保存全部的非首项同样占用各自路径。
    pub fn is_saving(&self, path: &str) -> bool {
        self.saving.as_deref() == Some(path) || self.saving_batch.iter().any(|key| key.path == path)
    }

    pub fn protects_file_changes(&self, sources: &FileSources) -> bool {
        self.protected_file_path(sources).is_some()
    }

    /// 保存前删除检查沿用文件服务的同一判断，直接返回被保护的磁盘路径。
    pub fn protected_file_path(&self, sources: &FileSources) -> Option<&Path> {
        self.documents.iter().find(|doc| {
            (doc.dirty() || self.has_pending_form(doc) || self.is_saving(&doc.path) || self.json.edits_path(&doc.path))
                && sources.overlaps(&doc.disk.path)
        }).map(|doc| doc.disk.path.as_path())
    }

    pub fn file_change_pending(&self, path: &str) -> bool {
        if self.file_writes.is_empty() { return false; }
        self.documents.iter().find(|doc| doc.path == path).map_or_else(
            || self.physical_path(path).is_some_and(|path| self.file_writes.blocks(&path)),
            |doc| self.file_writes.blocks(&doc.disk.path),
        )
    }

    pub(super) fn physical_path(&self, key: &str) -> Option<PathBuf> {
        if is_project(key) {
            self.project_source_path(key).map(|(root, relative)| root.join(relative))
        } else {
            Some(self.root.join(key))
        }
    }

    fn key_for_destination(&self, path: &Path) -> Option<String> {
        if let Some(relative) = receipt_relative_path(&self.root, path) {
            return document_format(&relative).map(|_| relative);
        }
        let root = self.project_root.as_ref()?;
        let relative = receipt_relative_path(root, path)?;
        project_key(&self.root, root, &relative).ok().filter(|key| document_format(super::source::display_path(key)).is_some())
    }

    pub fn apply_file_receipt(&mut self, receipt: &FileOperationReceipt, mut selected: Option<&mut Option<String>>) {
        let rules_path = path_key(&self.root.join(crate::project_rules::PATH));
        let mut keys: Vec<_> = self.documents.iter().map(|doc| doc.path.clone())
            .chain(self.tabs().map(|tab| tab.path.clone())).chain(self.active.iter().cloned())
            .chain(self.cinematic.iter().map(|film| film.path.clone()))
            .chain(self.sidebar_rules.path.iter().cloned()).collect();
        keys.sort_unstable();
        keys.dedup();
        for old in keys {
            let index = self.documents.iter().position(|doc| doc.path == old);
            if index.is_some_and(|index| self.documents[index].dirty() || self.has_pending_form(&self.documents[index])) { continue; }
            let path = index.map(|index| self.documents[index].disk.path.clone()).or_else(|| self.physical_path(&old));
            let Some((change, suffix)) = path.as_deref().and_then(|path| receipt.change_for(path)) else { continue; };
            if change.source_retained { continue; }
            let successor = change.destination.as_deref().and_then(|target| {
                let target = if suffix.as_os_str().is_empty() { target.to_owned() } else { target.join(&suffix) };
                let key = self.key_for_destination(&target)?;
                // 目标可能尚有来自外部修改的独立标签或草稿。它仍拥有该路径的会话。
                if key != old && (self.tabs().any(|tab| tab.path == key) || self.documents.iter().any(|doc| doc.path == key)) { return None; }
                let project_rules = path_key(&target) == rules_path;
                Some((key, target, project_rules))
            });
            if self.pending_load.as_ref().is_some_and(|request| request.path == old) { self.pending_load = None; }
            if let Some(film) = self.cinematic.as_mut().filter(|film| film.path == old) {
                // 同目录改名继续使用原场景。删除或移出目录时释放活动时间轴。
                if let Some((key, _, _)) = successor.as_ref().filter(|(key, _, _)| super::cinematic::is_path(key)
                    && Path::new(key).parent() == Path::new(&old).parent())
                {
                    film.path.clone_from(key);
                } else {
                    self.cinematic = None;
                }
            }
            if self.sidebar_rules.path.as_deref() == Some(&old) {
                if let Some((key, _, true)) = successor.as_ref() {
                    self.sidebar_rules.path = Some(key.clone());
                } else {
                    self.sidebar_rules.path = None;
                    self.sidebar_rules.error = "工程规则文件已移动或删除，重新点击当前工具可打开工程规则。".into();
                }
                self.sidebar_rules.pending = None;
            }
            if let Some(index) = index {
                if let Some((key, path, project_rules)) = &successor {
                    let doc = &mut self.documents[index];
                    doc.path.clone_from(key);
                    doc.disk.path.clone_from(path);
                    // 目标可能刚成为主规则文件，也可能已移成子目录里的普通 JSON。
                    doc.disk.project_rules = *project_rules;
                    doc.generation = doc.generation.wrapping_add(1).max(1);
                    doc.format = document_format(super::source::display_path(key)).expect("已核对新文档格式");
                    doc.preview_revision = None;
                    doc.confirm_reload = false;
                    doc.external = Default::default();
                } else {
                    let retired = self.documents.remove(index);
                    if let Some(pool) = bevy::tasks::AsyncComputeTaskPool::try_get() {
                        pool.spawn(async move { drop(retired); }).detach();
                    }
                }
            }
            if let Some((key, _, _)) = &successor {
                for tab in self.expanded.iter_mut().chain(&mut self.parked).filter(|tab| tab.path == old) {
                    tab.path.clone_from(key);
                }
            } else {
                self.parked.retain(|tab| tab.path != old);
                if self.expanded.as_ref().is_some_and(|tab| tab.path == old) {
                    self.expanded = self.parked.pop();
                }
            }
            let new_key = successor.map(|(key, _, _)| key);
            if let Some(selection) = selected.as_deref_mut().filter(|selection| selection.as_ref() == Some(&old)) {
                selection.clone_from(&new_key);
            }
            if self.active.as_ref() == Some(&old) {
                self.active = new_key;
                self.load_ticket = self.load_ticket.wrapping_add(1).max(1);
                if index.is_none() && let Some(path) = self.active.clone() { self.request_load(path); }
            }
        }
        // 引用文件可能随目录一起移动。先完成路径交接，再通过原异步核对采用新正文并保留冲突草稿。
        self.external.requested |= !receipt.repaired_paths.is_empty()
            && self.documents.iter().any(|doc| receipt.repaired_paths.contains(&doc.disk.path));
    }

    pub fn editing(&self) -> bool {
        self.current().is_some_and(|doc| doc.mode == ViewMode::Edit && !self.file_writes.blocks(&doc.disk.path))
    }
}
