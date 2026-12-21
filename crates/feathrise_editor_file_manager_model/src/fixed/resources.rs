//! 工程目录的内部呈现来源；进入登记资产目录时借用原资产正文，不提供模式切换入口。

use super::types::ProjectBrowserView;
use crate::{catalog::EditorAssetCatalog, project_files::EditorProjectFileCatalog};
use feathrise_editor_project_browser_model::AssetTypeFilter;
use bevy::prelude::{Resource, Vec2};
use feathrise_editor_ui::localization::EditorLocale;

/// 可见窗口身份与完整目录分离；滚动/尺寸改变使旧按钮捕获失效，不复制文件表。
#[derive(Resource, Default)]
pub struct ProjectFileViewport {
    pub first: usize,
    pub capacity: usize,
    pub revision: u64,
    pub scroll: Vec2,
    pub catalog_revision: Option<(u64, u64)>,
}

#[derive(Resource, Default)]
pub struct ProjectBrowserState {
    pub view: ProjectBrowserView,
    /// 两种正文共用当前类型；目录导航只切内部来源，不重置类型选择。
    pub type_filter: AssetTypeFilter,
    /// 登记资产根相对工程根的真实前缀；绑定来源变化时计算，不改AssetServer资源URI。
    pub asset_prefix: Option<String>,
}

impl ProjectBrowserState {
    pub fn show_assets(&mut self) {
        self.view = ProjectBrowserView::Assets;
    }

    pub fn assets_visible(&self) -> bool {
        self.view == ProjectBrowserView::Assets
    }

    pub fn set_type_filter(
        &mut self, filter: AssetTypeFilter, files: &mut EditorProjectFileCatalog, assets: &mut EditorAssetCatalog,
    ) {
        if self.type_filter != filter {
            self.type_filter = filter;
            files.set_type_filter(filter);
            assets.set_type_filter(filter);
        }
    }

    pub fn asset_folder_label(&self, folder: &str, locale: EditorLocale) -> String {
        let root = self.asset_prefix.as_deref().map_or_else(
            || "assets".to_owned(),
            |prefix| format!("{}{prefix}", locale.text("label.project")),
        );
        if folder.is_empty() { format!("{root}/") } else { format!("{root}/{folder}/") }
    }
}

/// Input早于新布局时仍核对当前ScrollPosition，不能把滚动前的释放派给新条目。
pub fn current(window: &ProjectFileViewport, row: &super::components::ProjectFileRow, scroll: &bevy::prelude::ScrollPosition) -> bool {
    row.viewport_revision == window.revision && window.scroll == scroll.0
        && row.entry_index.is_some_and(|index| index >= window.first && index < window.first.saturating_add(window.capacity))
}
