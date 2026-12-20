//! 布局编辑请求与结果。只有中央文档根据文件代次和修订接受完整草稿。
use super::components::Field;
use bevy::prelude::*;
use feathrise_ui_bsn::{UiLayout, WidgetKind};
use std::{collections::HashMap, sync::Arc};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub path: String,
    pub generation: u64,
    pub revision: u64,
}

impl Identity {
    pub fn matches(&self, doc: crate::visuals::Revision<'_>) -> bool {
        self.path == doc.path && self.generation == doc.generation && self.revision == doc.revision
    }
}

impl From<crate::visuals::Revision<'_>> for Identity {
    fn from(doc: crate::visuals::Revision<'_>) -> Self {
        Self { path: doc.path.to_owned(), generation: doc.generation, revision: doc.revision }
    }
}

pub type Values = HashMap<Field, String>;

pub enum Edit {
    Insert(WidgetKind),
    Remove,
    Shift(i32),
    Direction,
    Properties(Values),
    Position(String, Vec2),
}

/// 一次输入至多改一份布局。源码与冲突操作仍交给当前文档的原命令入口。
pub enum Request {
    KeepDraft,
    Reload,
    Source,
    Edit(Edit),
}

pub struct Prepared {
    pub layout: Arc<UiLayout>,
    pub document: Option<(Arc<str>, Vec<Arc<str>>, String)>,
}

/// Rust 宏替换与属性校验只在文档后台执行，未变化时返回 None。
pub type Edited = (Arc<UiLayout>, Arc<str>, String);
