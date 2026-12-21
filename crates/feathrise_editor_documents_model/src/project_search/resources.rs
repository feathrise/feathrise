//! 按输入、关闭和界面挂载需要公开最小状态，不把搜索结果或任务放进工作台。
use bevy::prelude::*;
use std::path::PathBuf;

#[derive(Resource, Default, Clone, Copy, PartialEq, Eq)]
pub struct SearchAccess {
    pub blocked: bool,
}

/// 当帧由搜索提出，场景调用唯一文档打开入口，搜索收到回执后才获准定位选区。
#[derive(Resource, Default)]
pub struct SearchIntent {
    pub reset_scroll: bool,
    pub review_return: bool,
    pub open: Option<(String, bool)>,
    pub opened: Option<(bool, Result<(), String>)>,
    pub selected_asset: Option<String>,
}

#[derive(Resource, Default)]
pub struct SearchPanel {
    pub open: bool,
    pub missing_assets: bool,
    pub wheel_owned: bool,
    pub recheck: Option<PathBuf>,
    #[cfg(feature = "validation")]
    pub report: Option<SearchReport>,
}

impl SearchPanel {
    pub fn is_open(&self) -> bool { self.open }
    pub fn is_missing_assets(&self) -> bool { self.missing_assets }
    pub fn owns_wheel(&self) -> bool { self.wheel_owned }
    pub fn request_missing_assets(&mut self, root: PathBuf) { self.recheck = Some(root); }
    #[cfg(feature = "validation")]
    pub fn validation_result(&self) -> Option<(usize, Vec<String>)> {
        let report = self.report.as_ref()?;
        Some((report.hits, report.paths.clone()))
    }
    #[cfg(feature = "validation")]
    pub fn validation_relink(&self, path: &str) -> Option<(u64, usize)> {
        let report = self.report.as_ref()?;
        let (row, _) = report.missing.iter().find(|(_, missing)| missing == path)?;
        Some((report.ticket, *row))
    }
}

#[derive(Resource, Default, Clone, Copy, PartialEq, Eq)]
pub struct ReplacementPanel {
    pub visible: bool,
    pub wheel_owned: bool,
    pub pending: bool,
}

impl ReplacementPanel {
    pub fn preview_visible(&self) -> bool { self.visible }
    pub fn owns_wheel(&self) -> bool { self.wheel_owned }
    pub fn exit_pending(&self) -> bool { self.pending }
}

#[cfg(feature = "validation")]
pub struct SearchReport {
    pub ticket: u64,
    pub hits: usize,
    pub paths: Vec<String>,
    pub missing: Vec<(usize, String)>,
}

#[cfg(feature = "validation")]
#[derive(Resource, Default)]
pub struct ReferenceReport {
    pub target: Option<String>,
    pub report: Option<SearchReport>,
}

#[cfg(feature = "validation")]
impl ReferenceReport {
    pub fn validation_result(&self, target: &str) -> Option<(u64, usize, Vec<String>)> {
        if self.target.as_deref() != Some(target) { return None; }
        let report = self.report.as_ref()?;
        Some((report.ticket, report.hits, report.paths.clone()))
    }
}
