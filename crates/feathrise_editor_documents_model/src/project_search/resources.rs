//! 按输入、关闭和界面挂载需要公开最小状态，不把搜索结果或任务放进工作台。
use bevy::prelude::*;
use std::path::PathBuf;
use super::{LocateMissingAsset, MissingAssetIssue, MissingAssetStatus};

/// 票据与行属于最近一次采用的检查，检查中、失败和取消保留上次原始明细。
#[derive(Resource, Default, Clone)]
pub struct MissingAssetReport {
    pub root: PathBuf,
    pub context: Option<u64>,
    pub ticket: u64,
    pub status: MissingAssetStatus,
    pub checked_paths: usize,
    pub skipped: usize,
    pub limited: bool,
    pub error: String,
    pub rows: std::sync::Arc<[MissingAssetIssue]>,
    /// 同一物理路径及原因按首次出现分组。组内待复查行在末尾，只需查末行即可判断是否含旧问题。
    pub groups: std::sync::Arc<[Vec<usize>]>,
}

impl MissingAssetReport {
    /// 复查不完整时，未核过的旧行只能查看详情。面板和两个定位入口共用同一资格判定。
    pub fn locatable(&self, row: usize) -> bool {
        matches!(self.status, MissingAssetStatus::Complete | MissingAssetStatus::Incomplete)
            && self.rows.get(row).is_some_and(|item| !item.stale && item.scene.as_ref()
                .is_none_or(|scene| scene.scene_id.is_some() && scene.placement_id.is_some()))
    }

    /// 排除迟到的旧票和无效行，再由场景和文本入口处理同一个最后请求。
    pub fn latest_location<'a>(&self, requests: impl Iterator<Item = &'a LocateMissingAsset>) -> Option<&'a LocateMissingAsset> {
        requests.filter(|request| request.ticket == self.ticket && self.locatable(request.row)).last()
    }
}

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
