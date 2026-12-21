//! 文档内容历史与撤销快照，原生输入组件只记录选择与视区。
mod journal;
#[cfg(test)]
mod tests;
pub mod types;
pub use types::{DocumentHistory, EditContext, Selection, HistorySystemSet};

/// 只读验收原历史长度；普通构建不公开内部快照或增加写入入口。
#[cfg(any(feature = "validation", feature = "test-support"))]
pub fn validation_lengths(history: &DocumentHistory) -> (usize, usize) {
    (history.undo.len(), history.redo.len())
}

#[cfg(any(test, feature = "test-support"))]
mod fixture;
#[cfg(any(test, feature = "test-support"))]
pub use fixture::fixture_document;
