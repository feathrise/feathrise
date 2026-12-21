//! 文档资源内的唯一JSON任务槽和至多八份轻量校验缓存；不为每次输入新增任务。

use super::types::*;
use bevy::tasks::Task;

#[derive(Default)]
pub struct JsonTools {
    pub task: Option<Task<WorkResult>>,
    pub cache: Vec<Validation>,
    pub save: Option<JsonKey>, // 一个显式保存意图；校验期间改字则取消，不能隐式保存新草稿。
    pub format: Option<FormatRequest>,
    pub ready: Option<WorkResult>,
    pub locate: Option<JsonKey>,
    pub reveal: Option<Reveal>,
    pub ticket: u64,
}

impl JsonTools {
    pub fn edits_path(&self, path: &str) -> bool {
        self.save.as_ref().is_some_and(|key| key.document.path == path)
            || self.format.as_ref().is_some_and(|request| request.key.document.path == path)
    }

    pub fn saved_play_pending(&self) -> bool { self.save.is_some() }

    pub fn exit_pending(&self) -> bool {
        self.task.is_some() || self.save.is_some() || self.format.is_some() || self.ready.is_some()
    }

    pub fn checked(&self, doc: &super::super::types::Document) -> Option<&Validation> {
        self.cache.iter().find(|entry| entry.key.current(doc))
    }
}
