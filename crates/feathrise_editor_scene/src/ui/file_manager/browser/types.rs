//! 类型菜单、片段列表与共享服务挂载的短期意图，不把 GLB 片段当作磁盘文件。

use super::super::types::{FileWindow, ProjectFileFilter};
use bevy::prelude::*;
use feathrise_editor_project_browser_model::AssetTypeFilter;

pub(super) const POPUP_ROW_HEIGHT: f32 = 24.;
pub(super) const POPUP_ROW_GAP: f32 = 2.;
pub(super) const POPUP_PITCH: f32 = POPUP_ROW_HEIGHT + POPUP_ROW_GAP;
pub(super) const POPUP_ROWS: usize = 10;
pub(super) const POPUP_INSET: f32 = 5.;

pub(super) fn first_popup_option(offset: f32) -> usize { (offset / POPUP_PITCH).floor() as usize }

const ASSET_FILTERS: [BrowserFilter; 9] = [
    BrowserFilter::Asset(AssetTypeFilter::All),
    BrowserFilter::Asset(AssetTypeFilter::Asset),
    BrowserFilter::Asset(AssetTypeFilter::Glb),
    BrowserFilter::Asset(AssetTypeFilter::Model),
    BrowserFilter::Asset(AssetTypeFilter::Animation),
    BrowserFilter::Asset(AssetTypeFilter::Skeleton),
    BrowserFilter::Asset(AssetTypeFilter::Image),
    BrowserFilter::Asset(AssetTypeFilter::Audio),
    BrowserFilter::Asset(AssetTypeFilter::Video),
];

const PROJECT_FILTERS: [BrowserFilter; 3] = [
    BrowserFilter::Project(ProjectFileFilter::Feathrise),
    BrowserFilter::Project(ProjectFileFilter::Rust),
    BrowserFilter::Project(ProjectFileFilter::All),
];

/// 下拉菜单共用选项、命中和滚动，工程清单规则与资产分类各自保留原含义。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BrowserFilter {
    Asset(AssetTypeFilter),
    Project(ProjectFileFilter),
}

impl Default for BrowserFilter {
    fn default() -> Self { Self::Asset(AssetTypeFilter::All) }
}

impl BrowserFilter {
    pub(super) fn options(self) -> &'static [Self] {
        match self {
            Self::Asset(_) => &ASSET_FILTERS,
            Self::Project(_) => &PROJECT_FILTERS,
        }
    }

    pub(in crate::ui::file_manager) fn asset_type(self) -> AssetTypeFilter {
        match self {
            Self::Asset(filter) => filter,
            Self::Project(_) => AssetTypeFilter::All,
        }
    }

    pub(super) fn narrows_results(self) -> bool {
        !matches!(self, Self::Asset(AssetTypeFilter::All) | Self::Project(ProjectFileFilter::All))
    }

    pub(super) fn label(self, english: bool) -> &'static str {
        match (self, english) {
            (Self::Asset(filter), _) => type_label(filter, english),
            (Self::Project(ProjectFileFilter::Feathrise), false) => "工程",
            (Self::Project(ProjectFileFilter::Feathrise), true) => "Projects",
            (Self::Project(ProjectFileFilter::Rust), false) => "Rust 项目",
            (Self::Project(ProjectFileFilter::Rust), true) => "Rust Projects",
            (Self::Project(ProjectFileFilter::All), _) => type_label(AssetTypeFilter::All, english),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum BrowserAction {
    Filter,
    View,
    Search,
    Missing,
    Favorites,
    Recent,
    Dismiss,
}

impl BrowserAction {
    pub(super) fn available_in(self, window: &FileWindow) -> bool {
        !window.is_picker() || self == Self::View
            || self == Self::Filter && window.is_project_picker()
    }
}

#[derive(Clone)]
pub(super) enum PopupKind {
    Filters,
    Clips { path: String, revision: u64 },
}
#[derive(Clone)]
pub(super) struct BrowserPopup {
    pub window: u64,
    pub anchor: Entity,
    pub kind: PopupKind,
    pub first: Option<usize>,
}
pub(super) struct ServiceHost {
    pub window: u64,
    pub search: bool,
    pub recent: bool,
}

impl ServiceHost {
    /// 收藏与最近访问同用导航面板，但只有重按当前分区才收起它。
    pub(super) fn shows_shortcuts(&self, window: u64, recent: bool) -> bool {
        self.window == window && !self.search && self.recent == recent
    }
}

fn type_label(filter: AssetTypeFilter, english: bool) -> &'static str {
    match (filter, english) {
        (AssetTypeFilter::All, false) => "全部",
        (AssetTypeFilter::All, true) => "All",
        (AssetTypeFilter::Asset, false) => "资产",
        (AssetTypeFilter::Asset, true) => "Assets",
        (AssetTypeFilter::Glb, _) => "GLB",
        (AssetTypeFilter::Model, false) => "模型",
        (AssetTypeFilter::Model, true) => "Models",
        (AssetTypeFilter::Animation, false) => "动画",
        (AssetTypeFilter::Animation, true) => "Animation",
        (AssetTypeFilter::Skeleton, false) => "骨架",
        (AssetTypeFilter::Skeleton, true) => "Skeletons",
        (AssetTypeFilter::Image, false) => "图片",
        (AssetTypeFilter::Image, true) => "Images",
        (AssetTypeFilter::Audio, false) => "音频",
        (AssetTypeFilter::Audio, true) => "Audio",
        (AssetTypeFilter::Video, false) => "视频",
        (AssetTypeFilter::Video, true) => "Video",
    }
}
