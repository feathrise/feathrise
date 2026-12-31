//! 搜索会话的输入、快照与结果；后台统一等旧任务真正结束再启动下一项。

use super::types::*;
use feathrise_editor_documents_model::project_search::SearchIntent;
use feathrise_editor_scene_model::external_files::{ExternalEditor, ExternalEditors};
use bevy::{prelude::*, tasks::Task};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Resource)]
pub struct AssetSearchState {
    pub open: bool,
    // 表单借给活动文件窗时，固定栏继续按原来的开合及按钮状态显示。
    sidebar_before_float: Option<(bool, bool)>,
    pub(super) query: String,
    pub(super) filter: String,
    pub current_folder: bool,
    pub(super) host_folder: Option<String>, // 浮窗服务使用其目录；左栏和后台搜索仍共享唯一结果槽。
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub preferred_editor: Option<ExternalEditor>, // 本进程保留用户选择；切查询不改变偏好，也不写项目设置。
    pub reference_target: Option<String>,
    pub missing_assets: bool,
    pub(super) reference_requested: bool, // 两类路径查询等鼠标释放、候选与粘贴确认后再冻结草稿。
    pub(super) diagnostic: bool, // 问题浮窗已受理的只读工作，不再读取鼠标手势。
    pub(super) diagnostic_context: Option<u64>, // 仅绑定问题面板等待输入确认的复查请求。
    pub(super) reference_root: Option<std::path::PathBuf>, // 排队期间换根不能将旧目标用于另一资产目录。
    pub ticket: u64,
    pub(super) pending: Option<SearchRequest>,
    pub(super) running: Option<SearchRequest>,
    pub(super) task: Option<Task<SearchResult>>,
    pub result: Option<Arc<SearchResult>>,
    pub(super) stale: bool,
    pub(super) jump: Option<PendingJump>,
    pub(super) reveal: Option<JumpReveal>,
    pub(super) wheel_owned: bool,
    pub(super) reset_scroll: bool,
    pub hint: String,
}

impl Default for AssetSearchState {
    fn default() -> Self {
        Self {
            open: false,
            sidebar_before_float: None,
            query: String::new(),
            filter: String::new(),
            current_folder: false,
            host_folder: None,
            case_sensitive: true,
            whole_word: false,
            preferred_editor: None,
            reference_target: None,
            missing_assets: false,
            reference_requested: false,
            diagnostic: false,
            diagnostic_context: None,
            reference_root: None,
            ticket: 0,
            pending: None,
            running: None,
            task: None,
            result: None,
            stale: false,
            jump: None,
            reveal: None,
            wheel_owned: false,
            reset_scroll: false,
            hint: String::new(), // 搜索教程由标题旁?展示，初始状态没有真实操作回执。
        }
    }
}

impl AssetSearchState {
    pub(crate) fn floating_hosted(&self) -> bool { self.sidebar_before_float.is_some() }

    pub(crate) fn set_floating_host(&mut self, hosted: bool) {
        if hosted && self.sidebar_before_float.is_none() {
            self.sidebar_before_float = Some((self.open, self.missing_assets));
            self.open = false;
        } else if !hosted && let Some((open, _)) = self.sidebar_before_float.take() {
            // 归还可见状态，保留唯一查询结果与票据供已打开的中央替换预览继续使用。
            self.open = open;
        }
    }

    pub(super) fn sidebar_display(&self) -> (bool, bool) {
        self.sidebar_before_float.unwrap_or((self.open, self.missing_assets))
    }
    pub fn selected_editor(&self, available: &ExternalEditors) -> Option<ExternalEditor> {
        // 先用用户选择；入口被卸载时回退到仍可用的IDE，不能让旧缓存绕过安装门。
        self.preferred_editor.filter(|editor| available.installed(*editor))
            .or_else(|| ExternalEditor::ALL.into_iter().find(|editor| available.installed(*editor)))
    }

    pub(crate) fn request_references(&mut self, path: String, root: std::path::PathBuf) -> &str {
        let valid = super::references::valid_target(&path);
        self.invalidate(if valid { "等待输入确认后查看直接引用…" }
            else { "该文件路径无法作为资产引用，请使用资产根目录下的相对文件路径，去掉子资源标签" });
        self.missing_assets = false;
        self.reference_target = Some(path);
        self.reference_requested = valid;
        self.reference_root = valid.then_some(root);
        self.open = true;
        if valid { "已打开资产引用" } else { &self.hint }
    }

    pub(crate) fn request_missing_assets(&mut self, root: std::path::PathBuf) {
        self.invalidate("等待输入确认后检查资产路径…");
        self.reference_target = None;
        self.missing_assets = true;
        self.reference_requested = true;
        self.reference_root = Some(root);
        self.open = true;
    }

    pub fn path_query(&self) -> bool {
        self.missing_assets || self.reference_target.is_some()
    }

    pub(super) fn text_search(&mut self) {
        if self.path_query() {
            self.invalidate("");
        }
        self.reference_target = None;
        self.missing_assets = false;
        self.open = true;
    }

    pub fn owns_wheel(&self) -> bool {
        self.wheel_owned
    }

    pub fn current(&self) -> Option<&SearchResult> {
        self.result
            .as_deref()
            .filter(|result| result.ticket == self.ticket && !result.cancelled
                && result.references == self.path_query() && result.missing_assets == self.missing_assets)
    }

    /// 文件栏和问题面板共用同一打开回执及正文身份复核，二进制场景不能进入文本定位。
    pub(super) fn open_hit(&mut self, intent: &mut SearchIntent, center: bool, file: usize, hit: usize) {
        let Some(result) = self.current() else { return; };
        let file = &result.files[file];
        if matches!(file.identity, ContentIdentity::SceneGlb | ContentIdentity::ProjectSource(_)) { return; }
        intent.open = Some((file.path.clone(), center));
        self.jump = Some(PendingJump {
            path: file.path.clone(),
            identity: file.identity.clone(),
            range: file.hits[hit].range.clone(),
        });
    }

    pub(super) fn mark_stale(&mut self, hint: &str) {
        self.invalidate(hint);
        self.stale = true;
    }

    pub(super) fn invalidate(&mut self, hint: &str) {
        self.stale = false;
        self.diagnostic = false;
        self.diagnostic_context = None;
        self.ticket = self.ticket.wrapping_add(1);
        if let Some(request) = &self.running {
            request.cancel.store(true, Ordering::Relaxed);
        }
        self.pending = None;
        self.reference_requested = false;
        self.reference_root = None;
        self.jump = None;
        self.reveal = None;
        self.reset_scroll = true;
        self.hint = hint.into();
        // 旧结果保留共享所有权；下一次后台任务再释放，UI帧不析构整份分组/片段。
    }

    pub(super) fn cancellation() -> Arc<AtomicBool> {
        Arc::new(AtomicBool::new(false))
    }
}
