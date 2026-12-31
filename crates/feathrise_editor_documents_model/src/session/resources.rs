//! 多文件文档标签与唯一IO/解析槽；只有活动文件占用正文，草稿随F12关闭保留。

use super::types::*;
use bevy::{prelude::*, tasks::Task};
use feathrise_editor_core::save_report::{SaveFile, SaveState};
use std::path::PathBuf;

#[derive(Resource)]
pub struct DocumentState {
    pub root: PathBuf,
    pub project_root: Option<PathBuf>, // 显式工程来源终生固定；不能从assets父目录猜测。
    pub active: Option<String>,
    pub expanded: Option<ExpandedDocument>,
    pub parked: Vec<ExpandedDocument>, // 后台标签只固定身份，不能被会话缓存淘汰。
    pub next_tab: u64,
    pub center_activation: u64, // 显式打开同一文件也换激活票据，中央工具预览须让位给这次操作。
    pub central_active: bool,
    // 尚未落入正文的表单字段独占其文件代次。文件整理、缓存和外部改动复用此身份。
    pub rules_form_input: Option<SourceKey>,
    pub cinematic: Option<super::cinematic::SceneCinematic>,
    pub cinematic_forms: Vec<super::cinematic::Identity>,
    pub sidebar_rules: super::rules::SidebarDocument,
    pub documents: Vec<Document>,
    pub pending_load: Option<LoadRequest>,
    pub loading: Option<LoadRequest>, // 唯一IO槽中真实读取的目标；保存和外部核对不能误禁编辑。
    pub load_ticket: u64,
    pub io: Option<IoSlot>,
    pub saving: Option<String>,
    pub saving_batch: Vec<SourceKey>, // 保存期间撤销到干净状态也不能淘汰本批会话。
    /// 单文件与批量共用票据。只保留上一笔轻量清单，不持有正文、历史或后台任务。
    pub save_ticket: u64,
    pub save_files: Option<std::sync::Arc<[SaveFile]>>,
    pub last_save_batch: bool,
    pub parser: Option<Task<PreviewResult>>,
    pub json: super::json::JsonTools,
    pub visible: bool,
    pub wheel_owned: bool,
    pub error: String,
    pub external: super::external::ExternalCheckState,
    pub file_writes: feathrise_editor_file_access::FileWriteReservations,
}

impl Default for DocumentState {
    fn default() -> Self {
        Self {
            root: feathrise_editor_core::workspace_asset_root(), // 全文草稿、搜索和保存终生绑定当前工程。
            project_root: feathrise_editor_core::editor_project_paths().map(|paths| paths.project_root().to_path_buf()),
            active: None,
            expanded: None,
            parked: Vec::new(),
            next_tab: 0,
            center_activation: 0,
            central_active: false,
            rules_form_input: None,
            cinematic: None,
            cinematic_forms: Vec::new(),
            sidebar_rules: default(),
            documents: Vec::new(),
            pending_load: None,
            loading: None,
            load_ticket: 0,
            io: None,
            saving: None,
            saving_batch: Vec::new(),
            save_ticket: 0,
            save_files: None,
            last_save_batch: false,
            parser: None,
            json: default(),
            visible: false,
            wheel_owned: false,
            error: String::new(),
            external: default(),
            file_writes: default(),
        }
    }
}

impl DocumentState {
    pub(super) fn begin_save_files(&mut self, mut files: Vec<SaveFile>, batch: bool) -> u64 {
        self.save_ticket = self.save_ticket.wrapping_add(1).max(1);
        for file in &mut files {
            file.document.ticket = self.save_ticket;
            if file.state == SaveState::Planned {
                file.state = SaveState::Running;
            }
        }
        self.save_files = Some(files.into());
        self.last_save_batch = batch; // 单文件批次也应归入「保存全部草稿」。
        self.save_ticket
    }

    /// 只冻结仍可能采用的重载目标；切标签失效的旧票据不阻止其他会话继续编辑。
    pub fn is_loading(&self, path: &str) -> bool {
        self.pending_load.iter().chain(self.loading.iter())
            .any(|request| request.ticket == self.load_ticket && request.path == path)
            || self.sidebar_rules.pending.as_ref().is_some_and(|(pending, _)| pending == path)
            || (self.sidebar_rules.loading && self.loading.as_ref().is_some_and(|request| request.path == path))
    }

    /// 只等待显式写入和保存前校验，不把只读加载/语法诊断或未保存草稿当作保存。
    pub fn saved_play_pending(&self) -> bool {
        self.saving.is_some() || !self.saving_batch.is_empty() || self.json.saved_play_pending()
    }

    /// 关闭中央标签不会删除缓存的脏正文；退出必须检查全部原会话而非仅可见标签。
    pub fn exit_blocker(&self) -> Option<&'static str> {
        if self.io.is_some() || self.saving.is_some() || !self.saving_batch.is_empty() || self.json.exit_pending() {
            return Some("文件文档保存或格式化事务尚未完成");
        }
        if self.rules_form_input.is_some() {
            return Some("交互工具中有未保存的工程规则表单，请回到对应工具保存或取消");
        }
        if !self.cinematic_forms.is_empty() {
            return Some(super::cinematic::FORM_NOTICE);
        }
        self.documents.iter().any(|document| document.dirty())
            .then_some("存在未保存的文件文档（包括已关闭标签的草稿），请用原文档全部保存或丢弃操作收口")
    }
}

/// 非活动文档的原生编辑状态移出ECS暂存；切标签只移动所有权，不复制全文或新增输入节点。
#[derive(Resource, Default)]
pub struct DocumentInputs {
    pub sessions: Vec<NativeDocumentInput>,
}

pub use crate::visuals::preview::PreviewRenderState;
pub use crate::visuals::minimap::DocumentMinimapState;
