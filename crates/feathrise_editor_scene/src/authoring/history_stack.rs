//! 文件刷新和草稿关闭把淘汰的命令统一交给原后台退役队列。
use super::EditorCommand;
use std::sync::Arc;
pub type HistoryStack = feathrise_editor_scene_model::history::HistoryStack<EditorCommand>;

#[derive(Default)]
pub(crate) struct RetiredHistory {
    pub(super) redo: HistoryStack,
    pub(super) pruned: Vec<Arc<EditorCommand>>,
}

impl RetiredHistory {
    pub(crate) fn is_empty(&self) -> bool {
        self.redo.is_empty() && self.pruned.is_empty()
    }
}
