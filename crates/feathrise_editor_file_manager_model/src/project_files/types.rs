//! 工程文件选择与后台目录快照的完整来源身份，禁止使用资产相对路径冒充工程路径。

use std::path::PathBuf;

use feathrise_editor_project_browser_model::{DirectoryFilters, DirectorySnapshot};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectFileIdentity {
    pub context: u64,
    pub project_root: PathBuf,
    pub relative_path: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectFileNavigation { Refresh, Up }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanRequest {
    pub context: u64,
    pub project_root: PathBuf,
    pub asset_root: Option<PathBuf>,
    pub revision: u64,
    pub folder: String,
    pub filters: DirectoryFilters,
}

pub struct ScanResult {
    pub request: ScanRequest,
    pub result: Result<DirectorySnapshot, String>,
}
