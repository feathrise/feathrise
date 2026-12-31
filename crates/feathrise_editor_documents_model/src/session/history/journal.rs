//! 移动共享快照实现撤销/重做；恢复内容不回退派生修订，保存点按内容身份判断。

use super::super::{io, types::Document};
use super::types::*;
use crate::history::constants::*;
use std::sync::Arc;

impl DocumentHistory {
    pub fn typing_in_progress(&self) -> bool { self.group.is_some() }

    pub fn break_group(&mut self) {
        self.group = None;
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// 单文件和批量保存都先确认回执归属。失败后仅在重新载入或成功保存时恢复标记。
    pub fn note_save_result(&mut self, success: bool) {
        self.save_unverified = !success;
    }

    /// 按作者看到的时间顺序读取位置。正文和原始分页仍只归输入历史持有。
    pub fn position(&self) -> (usize, usize) {
        (self.undo.len(), self.undo.len() + self.redo.len())
    }

    /// 对外仅给出这一笔前后正文的字节数，避免查阅历史时复制或比较全文。
    pub fn edit_sizes(&self, index: usize) -> Option<(usize, usize)> {
        let (cursor, len) = self.position();
        let entry = if index < cursor {
            self.undo.get(index)?
        } else {
            self.redo.get(len.checked_sub(index)?.checked_sub(1)?)?
        };
        Some((entry.before.source.len(), entry.after.source.len()))
    }

    pub(super) fn record(
        &mut self,
        before: Snapshot,
        after: Snapshot,
        context: EditContext,
        keep_latest: bool,
    ) {
        // 新编辑立即截断重做分支；快照只克隆Arc，原生输入与布局从不复制。
        for entry in self.redo.drain(..) {
            self.bytes -= entry.bytes();
        }
        let join = context.typing
            && context.before.anchor == context.before.focus
            && self.group.as_ref().is_some_and(|group| {
                context.at.saturating_duration_since(group.at) <= TYPING_WINDOW
                    && group.selection == context.before
            })
            && self
                .undo
                .back()
                .is_some_and(|entry| entry.after.content_revision == before.content_revision);
        if join {
            let entry = self.undo.back_mut().unwrap();
            self.bytes -= entry.after.bytes();
            self.bytes += after.bytes();
            entry.after = after;
        } else {
            let entry = Entry { before, after };
            self.bytes += entry.bytes();
            self.undo.push_back(entry);
        }
        self.group = context.typing.then_some(TypingGroup {
            at: context.at,
            selection: context.after,
        });
        // 大演出可以超过通用文本缓存。逐出旧记录后，最近一笔确认仍能完整撤销、重做。
        while self.undo.len() > MAX_ENTRIES
            || (self.bytes > MAX_SNAPSHOT_BYTES && (!keep_latest || self.undo.len() > 1))
        {
            let Some(entry) = self.undo.pop_front() else {
                break;
            };
            self.bytes -= entry.bytes();
        }
    }
}

impl Document {
    /// 历史面板用同一凭据检测外改和保存失败，无需逐帧搜索快照。
    pub fn history_saved_revision(&self) -> Option<u64> {
        (!self.history.save_unverified && self.external.observed.is_none()).then_some(self.saved_revision)
    }

    /// 保存可能在撤销后才收到回执。按实际内容定位，分支改写或预算裁剪后不猜测旧位置。
    pub fn history_save_point(&self) -> Option<usize> {
        let saved = self.history_saved_revision()?;
        let (cursor, _) = self.history.position();
        if !self.dirty() {
            return Some(cursor);
        }
        self.history.undo.iter().position(|entry| entry.before.content_revision == saved)
            .or_else(|| self.history.redo.iter().rev()
                .position(|entry| entry.after.content_revision == saved)
                .map(|offset| cursor + offset + 1))
    }

    pub fn content_revision(&self) -> u64 {
        self.history.content_revision.unwrap_or(self.revision)
    }

    fn snapshot(&self, selection: Selection) -> Snapshot {
        Snapshot {
            source: self.source.clone(),
            pages: self.pages.clone(),
            content_revision: self.content_revision(),
            selection,
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn edit(&mut self, value: &str) {
        self.edit_with(value, EditContext::default());
    }

    pub fn edit_with(&mut self, value: &str, context: EditContext) {
        if self.source_text() == value {
            return;
        }
        let pages = vec![io::edited_source(
            &self.pages,
            &self.source,
            value,
            self.disk.crlf,
        )];
        self.replace_content(Arc::from(value), pages, context);
    }

    /// 格式化在后台准备完整正文及保存字节；采用只移动Arc并登记同一历史，不再扫描全文。
    pub fn replace_content(&mut self, source: Arc<str>, pages: Vec<Arc<str>>, context: EditContext) {
        self.set_content(source, pages, context, None);
    }

    /// 表单取消时回到开始填写前的内容身份，已有保存点以及撤销记录仍然有效。
    pub fn restore_content(&mut self, source: Arc<str>, pages: Vec<Arc<str>>, revision: u64) {
        self.set_content(source, pages, EditContext::default(), Some(revision));
        self.status = if self.dirty() { "已恢复本次输入前的内容，文件仍有未保存修改" } else { "已恢复到保存内容" }.into();
    }

    fn set_content(&mut self, source: Arc<str>, pages: Vec<Arc<str>>, context: EditContext, content_revision: Option<u64>) {
        let before = self.snapshot(context.before);
        self.pages = pages;
        self.source = source;
        self.revision = self.revision.wrapping_add(1);
        self.history.content_revision = Some(content_revision.unwrap_or(self.revision));
        self.confirm_reload = false;
        self.status = "草稿未保存；切换资产或离开编辑后仍保留，退出程序前请保存".into();
        let after = self.snapshot(context.after);
        let keep_latest = super::super::cinematic::is_path(&self.path);
        self.history.record(before, after, context, keep_latest);
    }

    /// 选区与实际保存字节成对恢复；稳定业务身份继续增长，使旧分词/预览/小场景结果失效。
    pub fn travel(&mut self, redo: bool) -> Option<Selection> {
        self.history.break_group();
        let snapshot = if redo {
            let entry = self.history.redo.pop()?;
            let snapshot = entry.after.clone();
            self.history.undo.push_back(entry);
            snapshot
        } else {
            let entry = self.history.undo.pop_back()?;
            let snapshot = entry.before.clone();
            self.history.redo.push(entry);
            snapshot
        };
        self.source = snapshot.source;
        self.pages = snapshot.pages;
        self.history.content_revision = Some(snapshot.content_revision);
        self.revision = self.revision.wrapping_add(1);
        self.confirm_reload = false;
        self.status = if self.dirty() {
            "已恢复历史内容；草稿未保存"
        } else {
            "已恢复到保存内容"
        }
        .into();
        Some(snapshot.selection)
    }
}
