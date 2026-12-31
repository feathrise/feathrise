//! 批量保存只保留最多八份轻量结果；文件IO句柄仍由文档原单槽持有。

use super::types::FileReport;
use bevy::prelude::*;

#[derive(Resource, Default)]
pub struct DocumentBatchSaveState {
    pub ticket: u64,
    /// 关闭只认自己派发的文本批次。随后单独保存或再次批量保存不能代签。
    pub project_ticket: Option<u64>,
    pub running: bool,
    pub scope: String,
    pub hint: String,
    pub files: Vec<FileReport>,
    pub shown: bool,
    pub reset_scroll: bool,
    pub wheel_owned: bool,
}

impl DocumentBatchSaveState {
    /// 工程关闭只观察原逐文件回执；部分成功不授权退出，失败正文仍留在原会话。
    pub fn project_close_result(&self) -> Result<bool, String> {
        if self.running { return Ok(false); }
        use super::types::FileOutcome;
        let failures = self.files.iter()
            .filter(|file| !matches!(file.outcome, FileOutcome::Saved | FileOutcome::Unmodified))
            .map(|file| format!("{}：{}", super::super::source::display_path(&file.path), file.detail))
            .collect::<Vec<_>>();
        if failures.is_empty() { Ok(true) }
        else { Err(format!("部分文档未完成保存或采用：{}", failures.join("；"))) }
    }

    pub fn exit_pending(&self) -> bool { self.running }

    pub fn owns_wheel(&self) -> bool {
        self.wheel_owned
    }
}
