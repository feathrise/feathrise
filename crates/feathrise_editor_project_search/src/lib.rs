//! 跨文件检索、引用与缺失诊断、中央跳转和草稿替换。保存由唯一文档会话负责。
mod control;
mod diagnostics;
mod host;
mod jump;
mod missing_assets;
mod presentation;
mod references;
mod replacement;
mod resources;
mod tasks;
mod types;
mod worker;
mod workspace;
#[cfg(test)]
mod tests;
#[cfg(feature = "test-support")]
pub mod testing;

use bevy::prelude::*;
use feathrise_editor_core::SceneEditorSystemSet;
use feathrise_editor_documents_model::{
    navigation::types::NavigationSystemSet,
    project_search::{CheckMissingAssets, LocateMissingAsset, MissingAssetReport, OpenAssetReferences,
        SceneGlbWritten, SearchAccess, SearchIntent, SearchPanel, SearchStage},
    search::{components, constants},
    session::DocumentStage,
};

pub struct ProjectSearchPlugin;

impl Plugin for ProjectSearchPlugin {
    fn build(&self, app: &mut App) {
        replacement::install(app);
        app.init_resource::<resources::AssetSearchState>()
            .init_resource::<workspace::ReferenceWorkspace>()
            .init_resource::<SearchAccess>()
            .init_resource::<SearchIntent>()
            .init_resource::<SearchPanel>()
            .init_resource::<MissingAssetReport>()
            .add_message::<OpenAssetReferences>()
            .add_message::<CheckMissingAssets>()
            .add_message::<LocateMissingAsset>()
            .add_message::<SceneGlbWritten>()
            .add_systems(Update, (workspace::input, host::refresh, diagnostics::requests, control::input, control::scroll, host::publish)
                .chain().after(DocumentStage::Entry).before(NavigationSystemSet::Input)
                .in_set(SearchStage::Input).in_set(SceneEditorSystemSet::Input))
            .add_systems(Update, host::opened.after(SearchStage::Open).before(SearchStage::Replace)
                .in_set(SceneEditorSystemSet::Input))
            .add_systems(Update, tasks::drive.after(DocumentStage::Drive).in_set(SceneEditorSystemSet::Tasks))
            // 本帧打开文件后若发现磁盘内容已换代，不能把仍可定位的旧票据交给下一帧的面板。
            .add_systems(Update, diagnostics::publish.after(tasks::drive).after(jump::prepare).after(jump::select)
                .in_set(SceneEditorSystemSet::Presentation))
            .add_systems(Update, jump::prepare.before(DocumentStage::Bind).in_set(SceneEditorSystemSet::Presentation))
            .add_systems(Update, jump::select.after(NavigationSystemSet::Navigate).in_set(SceneEditorSystemSet::Presentation))
            .add_systems(Update, (host::restore_form, host::publish, workspace::present, presentation::setup, presentation::sync)
                .chain().after(SearchStage::Mount).in_set(SceneEditorSystemSet::Presentation))
            .add_systems(PostUpdate, jump::reveal.after(NavigationSystemSet::Reveal)
                .before(bevy::ui_widgets::ImeSystems::UpdatePosition).in_set(bevy::ui::UiSystems::PostLayout));
        #[cfg(feature = "validation")]
        app.init_resource::<feathrise_editor_documents_model::project_search::ReferenceReport>()
            .add_systems(Update, host::report.after(tasks::drive).in_set(SceneEditorSystemSet::Tasks));
    }
}
