//! 原保存事务的只读文件事实。这里没有提交、重试或推进保存点的权限。
use std::{path::PathBuf, sync::Weak};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveKind {
    Text,
    Animation,
    Scene,
    Global,
    Settings,
    Preset(&'static str),
}

/// 只弱持有原作者会话。相同路径重开、同名场景重建均不能签收上一个会话的结果。
#[derive(Debug, Clone)]
pub enum SaveOwner {
    Project,
    Generation(u64),
    Session(Weak<()>),
}

impl PartialEq for SaveOwner {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Project, Self::Project) => true,
            (Self::Generation(a), Self::Generation(b)) => a == b,
            (Self::Session(a), Self::Session(b)) => a.ptr_eq(b),
            _ => false,
        }
    }
}
impl Eq for SaveOwner {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveDocument {
    pub kind: SaveKind,
    /// 文档原键（含工程虚拟路径或场景 ID），不是写入目标。
    pub key: PathBuf,
    pub owner: SaveOwner,
    pub revision: u64,
    pub ticket: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveOperation {
    Write,
    Delete,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveState {
    Planned,
    Running,
    Written,
    /// 磁盘已经发布，作者回读或运行时交接尚未确认。
    PendingAdoption,
    Unchanged,
    Conflict,
    Skipped,
    Failed,
    RolledBack,
    /// 回滚不完整时不能据队列失败推断磁盘仍是旧内容。
    Uncertain,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveFile {
    pub document: SaveDocument,
    pub path: PathBuf,
    pub operation: SaveOperation,
    pub reason: &'static str,
    pub state: SaveState,
    pub detail: Option<String>,
}

impl SaveFile {
    pub fn planned(document: SaveDocument, path: PathBuf, reason: &'static str) -> Self {
        Self {
            document,
            path,
            operation: SaveOperation::Write,
            reason,
            state: SaveState::Planned,
            detail: None,
        }
    }
}
