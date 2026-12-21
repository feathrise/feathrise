//! 唯一外部启动任务与一个合并后的待办，快速连点不会无限创建进程任务。

use feathrise_editor_scene_model::external_files::{OpenExternalFile, OpenExternalProjectFile};
use super::types::{DetectedEditors, ExternalTaskReply};
use bevy::{prelude::*, tasks::Task};
use std::path::PathBuf;

#[derive(Resource)]
pub(super) struct ExternalFileState {
    pub root: PathBuf,
    pub pending: Option<OpenExternalFile>,
    pub pending_project: Option<OpenExternalProjectFile>, // 与pending互斥，共用同一后台启动槽。
    pub detected: DetectedEditors, // 缓存真实启动路径，其他插件只需获知可用的菜单项。
    pub task: Option<Task<ExternalTaskReply>>,
    pub scan_requested: bool,
    pub was_open: bool,
}

impl Default for ExternalFileState {
    fn default() -> Self {
        Self {
            root: feathrise_editor_core::workspace_asset_root(), // IDE定位与文档作者会话共用当前工程来源。
            pending: None,
            pending_project: None,
            detected: default(),
            task: None,
            scan_requested: true,
            was_open: false,
        }
    }
}
