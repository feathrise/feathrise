//! 文件、草稿和后台回执只按明确身份交接；批量与单文件共用一个 IO 槽。

use crate::types::DocumentFormat;
use std::{path::PathBuf, sync::Arc};

/// 每个路径拥有独立标签；数字只用于本进程激活/关闭，不作为磁盘身份。
pub struct ExpandedDocument {
    pub id: u64,
    pub path: String,
    pub return_tab: feathrise_editor_core::PresetWorkspaceTab,
}

impl feathrise_editor_core::workspace_tabs::FileTab for ExpandedDocument {
    const KIND: feathrise_editor_core::PresetWorkspaceTab = feathrise_editor_core::PresetWorkspaceTab::Document;
    fn id(&self) -> u64 { self.id }
    fn path(&self) -> &str { &self.path }
    fn return_tab(&mut self) -> &mut feathrise_editor_core::PresetWorkspaceTab { &mut self.return_tab }

    fn new(id: u64, path: String, return_tab: feathrise_editor_core::PresetWorkspaceTab) -> Self {
        Self {
            id,
            path,
            return_tab,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiskIdentity {
    pub path: PathBuf, // 保存前再次规范化并验证目标；禁止符号链接换成另一文件。
    pub digest: [u8; 32],
    pub project_rules: bool, // 后台按主资产根的实际文件确定，含大小写别名。
    pub bom: bool,
    pub crlf: bool,
}

pub use crate::visuals::syntax::ViewMode;
pub use crate::types::PreviewPage;
#[cfg(any(test, feature = "test-support"))]
pub use crate::types::BlockKind;
#[cfg(any(test, feature = "test-support"))]
pub use crate::types::{InlineStyle, ParsedPreview};

#[derive(Clone, Debug)]
pub struct Document {
    pub path: String,
    pub format: DocumentFormat, // 格式与路径一起固定；切到源码时不能沿用Markdown解析规则。
    pub generation: u64,
    pub disk: DiskIdentity,
    pub pages: Vec<Arc<str>>, // 后台源分块；最小替换保留未修改字节，保存快照只共享Arc。
    pub source: Arc<str>, // 后台加载时准备的完整LF输入值，滚动和光标移动不重新拼接全文。
    pub revision: u64, // 每次确认编辑/撤销/重做都增长，用于后台派生身份，不回退到历史修订。
    pub saved_revision: u64, // 已保存的内容身份；撤销回同一快照时可清除星号。
    pub history: super::history::DocumentHistory,
    pub preview: Arc<Vec<PreviewPage>>,
    pub preview_revision: Option<u64>,
    pub preview_clipped: bool,
    pub mode: ViewMode,
    pub preview_scroll: bevy::prelude::Vec2,
    pub confirm_reload: bool,
    pub external: super::external::ExternalDocument,
    pub status: String,
}

pub struct NativeDocumentInput {
    pub key: SourceKey,
    pub revision: u64, // 完整身份核验草稿，切标签不扫描全文比较内容。
    pub input: bevy::text::EditableText,
    pub scroll: bevy::prelude::Vec2,
}

pub use crate::types::SourceKey;

impl Document {
    /// 画面只借用当前代次和修订。只有后台任务和持久控件需要拥有路径。
    pub fn view_revision(&self) -> crate::visuals::Revision<'_> {
        crate::visuals::Revision {
            path: &self.path, generation: self.generation, revision: self.revision,
        }
    }
}

pub struct SourceContents {
    pub pages: Vec<Arc<str>>,
    pub text: Arc<str>,
}

#[derive(Clone, Debug)]
pub struct LoadRequest {
    pub path: String,
    pub ticket: u64,
    pub expected_document: Option<(SourceKey, u64)>, // 丢弃确认只授权替换这一代、这一修订；首次加载要求仍无会话。
}

/// 纯输入预检不接触原文件。只有进入磁盘核验后失败，历史才需撤下原保存点。
#[derive(Debug)]
pub struct SaveFailure {
    pub reached_disk_check: bool,
    pub message: String,
}

pub enum IoResult {
    Checked(super::external::CheckReply),
    Loaded(LoadRequest, Result<(DiskIdentity, SourceContents), String>),
    SavedBatch(super::batch_save::SaveReply),
    Saved {
        path: String,
        generation: u64,
        revision: u64,
        result: Result<DiskIdentity, SaveFailure>,
    },
}

pub struct PreviewResult {
    pub path: String,
    pub generation: u64,
    pub revision: u64,
    pub pages: Arc<Vec<PreviewPage>>,
    pub clipped: bool,
}

/// 写入请求提交即占槽并冻结正文、磁盘身份和根目录，不能让切换标签或继续输入改变本次保存。
/// 会话插件接管时直接把同一槽位换成后台任务，禁止排队第二次写入。
pub enum IoSlot {
    Running(bevy::tasks::Task<IoResult>),
    Save {
        roots: super::source::SourceRoots,
        request: SaveRequest,
    },
}

pub enum SaveRequest {
    One { path: String, generation: u64, revision: u64, disk: DiskIdentity, pages: Vec<Arc<str>> },
    Batch { ticket: u64, inputs: Vec<super::batch_save::types::SaveInput>, content: crate::DocumentContentOperations },
}

/// 表单、时间轴和后台任务共同使用完整版本。同路径重开和原地撤销都会使旧写入失效。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentVersion {
    pub path: String,
    pub generation: u64,
    pub revision: u64,
}

impl DocumentVersion {
    pub fn of(doc: &Document) -> Self {
        Self { path: doc.path.clone(), generation: doc.generation, revision: doc.revision }
    }

    pub fn matches(&self, doc: &Document) -> bool {
        self.generation == doc.generation && self.revision == doc.revision && self.path == doc.path
    }
}
