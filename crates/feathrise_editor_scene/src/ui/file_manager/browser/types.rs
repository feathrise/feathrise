//! 类型菜单、片段列表与共享服务挂载的短期意图，不把 GLB 片段当作磁盘文件。

use super::super::types::{FileWindow, ProjectFileFilter};
use bevy::prelude::*;
use feathrise_editor_project_browser_model::AssetTypeFilter;
use feathrise_editor_ui::localization::EditorLocale;

pub(super) const POPUP_ROW_HEIGHT: f32 = 24.;
pub(super) const POPUP_ROW_GAP: f32 = 2.;
pub(super) const POPUP_PITCH: f32 = POPUP_ROW_HEIGHT + POPUP_ROW_GAP;
pub(super) const POPUP_ROWS: usize = 10;
pub(super) const POPUP_INSET: f32 = 5.;

pub(super) fn first_popup_option(offset: f32) -> usize { (offset / POPUP_PITCH).floor() as usize }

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
    pub(super) fn option_count(self) -> usize {
        match self {
            Self::Asset(_) => AssetTypeFilter::ALL.len(),
            Self::Project(_) => PROJECT_FILTERS.len(),
        }
    }

    /// 菜单绘制和点击复核必须从同一顺序读取，不能靠旧行绑定反推分类。
    pub(super) fn option(self, index: usize) -> Option<Self> {
        match self {
            Self::Asset(_) => AssetTypeFilter::ALL.get(index).copied().map(Self::Asset),
            Self::Project(_) => PROJECT_FILTERS.get(index).copied(),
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

    pub(super) fn label(self, locale: EditorLocale) -> &'static str {
        match self {
            Self::Asset(filter) => locale.text(filter.label_key()),
            Self::Project(ProjectFileFilter::All) => locale.text(AssetTypeFilter::All.label_key()),
            Self::Project(ProjectFileFilter::Feathrise) => if locale == EditorLocale::English { "Projects" } else { "工程" },
            Self::Project(ProjectFileFilter::Rust) => if locale == EditorLocale::English { "Rust Projects" } else { "Rust 项目" },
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floating_filters_follow_the_sidebar_order_and_localization() {
        let menu = BrowserFilter::default();
        assert_eq!(menu.option_count(), AssetTypeFilter::ALL.len());
        for (index, filter) in AssetTypeFilter::ALL.into_iter().enumerate() {
            let option = menu.option(index).unwrap();
            assert_eq!(option.asset_type(), filter);
            for locale in [EditorLocale::Chinese, EditorLocale::English] {
                assert_eq!(option.label(locale), locale.text(filter.label_key()));
            }
        }
        assert!(menu.option(menu.option_count()).is_none());
    }
}
