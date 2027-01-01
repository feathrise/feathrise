//! 一个底栏会话保留最近回执及一条待处理诊断，不保存配置或维护操作日志。

use std::sync::Arc;

use bevy::prelude::*;
use feathrise_scene_content::SceneId;

use super::types::StatusPhase;
use super::file_receipts::FileReceiptView;
use feathrise_editor_core::{EditorStatusKind, EditorStatusOperation};
use feathrise_editor_scene_model::workbench::EditorStatusResult;

#[derive(Resource, Default)]
pub struct EditorStatusBarState {
    pub scene_id: Option<SceneId>,
    pub seen_results: [u64; EditorStatusOperation::COUNT],
    pub retained: Option<(EditorStatusKind, Arc<str>)>,
    pub notices: [Option<EditorStatusResult>; EditorStatusOperation::COUNT],
    pub retained_runtime: Option<(EditorStatusKind, Arc<str>)>,
    pub latest_result: Option<EditorStatusResult>,
    pub runtime_errors: [Option<Arc<str>>; 5],
    pub runtime_details: [Option<(super::types::RuntimePhase, Arc<str>)>; 5],
    pub phase: StatusPhase,
    pub summary: String,
    pub task: String,
    /// 长任务可单独提供单行摘要。详情和复制操作仍取完整任务文本。
    pub task_summary: Option<String>,
    pub file_notice: String,
    pub file_receipt: FileReceiptView,
    pub context: String,
    pub detail: String,
    pub scroll_revision: u64,
    pub detail_dirty: bool,
    pub observed_dirty: bool,
    pub observed_status: String,
    pub observed_summary: String,
    pub popup_open: bool,
    pub save_list: bool,
    pub popup_hovered: bool,
    pub captured_this_frame: bool,
    pub copy_result: String,
    pub copy_failed: bool,
    pub panel_status: std::collections::HashMap<Entity, (&'static str, Arc<str>)>, // 固定UI反馈源，不缓存场景/资产全量数据。
}

impl EditorStatusBarState {
    pub fn overlays_viewport(&self) -> bool { self.popup_open }
    pub fn owns_mouse(&self) -> bool {
        (self.popup_open && self.popup_hovered) || self.captured_this_frame
    }
}
