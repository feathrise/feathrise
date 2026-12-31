//! 原文件版本及外链冻结状态。保存只借用原磁盘字节，结构草稿可另持尚未落盘的内容。

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

/// 仅记录磁盘事务的事实。能否采用回读文档由原会话核对，不能靠错误文案推断。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlbWrite {
    Failed,
    Conflict,
    Skipped,
    Unchanged,
    Published,
    RolledBack,
    Uncertain,
}

impl GlbWrite {
    /// 即使回滚成功，文件观察器也可能已看到中间版本。
    pub fn published(self) -> bool {
        matches!(self, Self::Published | Self::RolledBack | Self::Uncertain)
    }
}

pub struct DiskVersion<'a> {
    pub path: &'a Path,
    pub bytes: &'a [u8],
    pub external: &'a [FrozenExternal],
    /// 可完整比较的只读 glTF 与缺失外链的只读草稿有不同的换代条件。
    pub external_complete: bool,
    pub read_only: bool,
}

/// IO 池只读文件。摘要计算交给计算池，已读字节直接移入最终版本。
pub struct ExternalInput {
    pub(crate) uri: String,
    pub(crate) path: PathBuf,
    pub(crate) bytes: Arc<[u8]>,
}

#[derive(Clone, Debug)]
pub struct FrozenExternal {
    pub(crate) uri: String,
    pub(crate) path: PathBuf,
    pub(crate) digest: [u8; 32],
    pub(crate) bytes: Arc<[u8]>,
}

/// 只在后台打开或重新解析文档。重复 URI 共用同一份内存和磁盘身份。
pub struct ExternalCapture<'a> {
    pub(crate) source: &'a Path,
    pub(crate) inherited: Option<&'a [FrozenExternal]>,
    pub(crate) entries: Vec<FrozenExternal>,
}
