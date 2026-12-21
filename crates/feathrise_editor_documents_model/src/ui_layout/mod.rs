//! 可视化界面文档的公共输入、控件与工作区调度契约。
mod components;
mod resources;
mod types;

pub use components::{Action, CanvasItem, Field, Panel};
pub use resources::{Job, LayoutEditor, LayoutHeader, LayoutInput, UiLayouts};
pub use types::{Edit, Edited, Identity, Prepared, Request, Values};
use bevy::{prelude::SystemSet, text::EditableText};

/// 输入和显示在独立编辑器原有文档系统的相同位置执行。
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LayoutSystems {
    Capture,
    Input,
    Dispatch,
    Adopt,
    Display,
}

/// 属性与正文的原生输入必须先收口，公共保存和历史不能越过粘贴、排队编辑或输入法预编辑。
pub fn input_pending(text: &EditableText) -> bool {
    text.is_composing() || text.pending_paste.is_some() || !text.pending_edits.is_empty()
}
